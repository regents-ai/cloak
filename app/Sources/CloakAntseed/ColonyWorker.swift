import Foundation
import Observation

@MainActor @Observable
public final class ColonyWorker {
    public enum Phase: Equatable {
        case idle, starting, connecting, waiting, sharing, retrying, stopping, stopUnconfirmed, stopped, failed
    }
    public struct Event: Identifiable {
        public let id = UUID(), date = Date()
        public let text: String
    }
    public struct Session {
        public let plan: ColonyPlan, model: AntseedLocalModel
        public fileprivate(set) var address: String?, share: String?
        public fileprivate(set) var checks = 0, free = 0, metered = 0
        public fileprivate(set) var events: [Event] = []
    }

    private static let savedPlan = "antseed.colony.plan", savedProcess = "antseed.colony.process"
    private let parts: AntseedMode.Parts
    private let defaults: UserDefaults?
    private var tool: Antseed.Tool?
    private var process: AntseedProcess?
    private var identityFile: WorkerIdentityFile?
    private var launch: Task<Void, Never>?
    private var inquiry: Task<Void, Never>?
    private var stopping: Task<Void, Never>?

    public var plan: ColonyPlan
    public private(set) var installation: AntseedFailure?
    public private(set) var checking = false
    public private(set) var phase = Phase.idle
    public private(set) var message: String?
    public private(set) var session: Session?
    public private(set) var estimate: ColonyEstimate?
    public private(set) var estimateProblem: String?
    public var reading: Bool { inquiry != nil }
    public private(set) var cancellingReport = false
    public var active: Bool { launch != nil || process != nil || stopping != nil }
    public var installed: Bool { tool != nil }

    init(parts: AntseedMode.Parts, defaults: UserDefaults?) {
        self.parts = parts
        self.defaults = defaults
        plan = defaults?.data(forKey: Self.savedPlan).flatMap { try? JSONDecoder().decode(ColonyPlan.self, from: $0) } ?? ColonyPlan()
        if let data = defaults?.data(forKey: Self.savedProcess),
           let saved = try? JSONDecoder().decode(AntseedProcess.self, from: data), parts.isAlive(saved) {
            // We lost the output stream. Stop this exact child instead of guessing its pool state.
            process = saved
            phase = .stopUnconfirmed
            Task { await stop(reason: "Cloak reopened. Review your setup to share again.") }
        } else {
            defaults?.removeObject(forKey: Self.savedProcess)
        }
    }

    public static func needsRecovery(in defaults: UserDefaults) -> Bool { defaults.data(forKey: savedProcess) != nil }

    public func checkInstallation() async {
        guard !checking else { return }
        checking = true
        defer { checking = false }
        do {
            let found = try await Antseed.colonyTool(in: parts.colonyDirectories)
            if !Task.isCancelled { tool = found; installation = nil }
        } catch {
            if !Task.isCancelled { tool = nil; installation = error }
        }
    }

    public func readiness(model: AntseedLocalModel?) -> String? {
        if !parts.allowsCloud() || !parts.allowsServing() { return "Choose All modes in Settings to share." }
        if checking { return "Checking the worker…" }
        if !installed { return "Install the pool worker and check again." }
        return plan.problem(model: model)
    }

    public func start(model: AntseedLocalModel) {
        guard !active, readiness(model: model) == nil else { return }
        cancelEstimate()
        let selection = plan
        phase = .starting; message = nil
        launch = Task {
            defer { launch = nil }
            await inquiry?.value
            guard !Task.isCancelled else { return }
            await checkInstallation()
            guard !Task.isCancelled else { return }
            guard let tool else { fail("Check the worker installation and try again."); return }
            let models = await parts.localModels()
            guard !Task.isCancelled else { return }
            guard parts.allowsCloud(), parts.allowsServing(), selection == plan,
                  models.contains(model) else { fail("Setup changed. Refresh your models and check your privacy mode."); return }
            let (lines, sink) = AsyncStream.makeStream(of: String.self)
            do {
                let child = try parts.startNode(tool, selection.arguments(model), [:],
                                                { sink.yield($0) }, { _ in sink.finish() })
                process = child
                defaults?.set(try? JSONEncoder().encode(child), forKey: Self.savedProcess)
                defaults?.set(try? JSONEncoder().encode(selection), forKey: Self.savedPlan)
                identityFile = nil
                session = Session(plan: selection, model: model)
                estimate = nil; estimateProblem = nil
                phase = .connecting
                record("Worker launched. Waiting for the pool.")
                Task {
                    for await line in lines {
                        guard process == child else { return }
                        if phase != .stopping && phase != .stopUnconfirmed { await receive(line) }
                    }
                    if process == child { reap() }
                }
            } catch { fail("The worker could not start. Check its installation and model server.") }
        }
    }

    public func reap() {
        guard let process, !parts.isAlive(process) else { return }
        self.process = nil
        defaults?.removeObject(forKey: Self.savedProcess)
        if phase == .stopping || phase == .stopUnconfirmed {
            if phase == .stopUnconfirmed { message = nil }
            phase = .stopped; record("Worker stopped.")
        } else {
            fail("The worker exited. Check the pool address, service and model server, then retry.")
        }
    }

    public func stop(reason: String? = nil) async {
        let pending = inquiry
        cancelEstimate()
        if active && stopping == nil {
            phase = .stopping; message = reason
            launch?.cancel()
            stopping = Task {
                defer { stopping = nil }
                await finishStop()
            }
        }
        await stopping?.value
        await pending?.value
    }

    private func finishStop() async {
        await launch?.value
        if let child = process {
            await parts.stop(child, .seconds(3))
            guard process == child else { return }
            reap()
            if process != nil {
                phase = .stopUnconfirmed
                message = "The worker is still running. Retry Stop before leaving Cloak."
            }
        } else {
            phase = .stopped
        }
    }

    private func fail(_ detail: String) {
        if phase != .starting { record(detail) }
        phase = .failed; message = detail
    }

    private func record(_ text: String) {
        session?.events.insert(Event(text: text), at: 0)
        if let count = session?.events.count, count > 20 { session?.events.removeLast(count - 20) }
    }

    // Interpret only known worker messages. Never retain buyer IDs, prompts or raw tool output.
    private func receive(_ line: String) async {
        guard let session else { return }
        if let match = line.wholeMatch(of: /worker address: (0x[0-9a-fA-F]{40}) \(earnings go here until you link a payout wallet with --link-payout\)/),
           session.address == nil {
            self.session?.address = String(match.1)
            identityFile = WorkerIdentityFile()
        } else if line == "[worker] connected to " + session.plan.pool {
            phase = .waiting; message = nil
            record("Socket open. Waiting for service acceptance.")
        } else if line.hasPrefix("[worker] joined pool as ") {
            guard phase == .waiting, let address = session.address,
                  let join = line.wholeMatch(of: /\[worker\] joined pool as (0x[0-9a-fA-F]{40}): serving (.+), ([0-9]+(?:\.[0-9]+)?)% share/),
                  join.1.lowercased() == address.lowercased() else {
                await stop(reason: "Worker identity or response changed. Check the worker installation and pool.")
                return
            }
            guard join.2 == session.plan.service, let percent = Double(join.3), (0...100).contains(percent) else {
                await stop(reason: "Pool declined this service. Check the service, revision and free request limit with the operator.")
                return
            }
            self.session?.share = String(join.3)
            phase = .sharing
            record("Pool accepted \(session.plan.service).")
        } else if line.hasPrefix("[worker] disconnected (") || line.hasPrefix("[worker] connection error:") ||
                    line.hasPrefix("[worker] the pool sent nothing for ") {
            phase = .retrying; self.session?.share = nil
            record("Connection lost. The worker will retry.")
        } else if line.hasPrefix("[worker] pool error:") {
            await stop(reason: "Pool error. Confirm the address and service with the operator before retrying.")
        } else if line.hasPrefix("[worker] unverified pool:") || line.hasPrefix("[worker] could not read the pool contract") ||
                    line.hasPrefix("[worker] pool ") && line.contains("has no pool contract") {
            message = "Worker could not verify a pool contract. Payment is uncertain."
            record("Pool contract unverified.")
        } else if line.hasPrefix("[worker] could not save the payment ledger:") {
            await stop(reason: "Worker could not save its ledger. Check disk space and worker folder permissions.")
        } else if phase == .sharing {
            let service = session.plan.service
            if line == "[worker] serving a pool check for " + service {
                self.session?.checks += 1; record("Pool check started.")
            } else if line.hasPrefix("[worker] serving \(service) free for buyer ") {
                self.session?.free += 1; record("Free request started.")
            } else if line.hasPrefix("[worker] serving \(service) for buyer "), line.contains(" on channel ") {
                self.session?.metered += 1; record("Channel request started.")
            } else if line.contains("not owed") {
                record("Worker reported an answer ineligible for payment.")
            }
        }
    }

    public var canRequestEstimate: Bool {
        installed && !checking && parts.allowsCloud() && parts.allowsServing() && phase != .starting && phase != .stopping && phase != .stopUnconfirmed
    }

    public func refreshEstimate() {
        guard let address = session?.address, let pool = session?.plan.pool,
              canRequestEstimate, !reading else { return }
        estimateProblem = nil
        inquiry = Task {
            defer { inquiry = nil; cancellingReport = false }
            await checkInstallation()
            guard !Task.isCancelled, let tool, canRequestEstimate else { return }
            guard let identityFile, WorkerIdentityFile() == identityFile else {
                estimateProblem = "Worker identity file missing or changed. Restore the original worker setup before requesting a report."
                return
            }
            let output = try? await parts.run(tool, ["--pool", pool, "--stats"], .seconds(15))
            guard !Task.isCancelled, parts.allowsCloud(), parts.allowsServing() else { return }
            if let output, let report = ColonyEstimate(output, address: address) {
                estimate = report
            } else {
                estimateProblem = "No matching worker report. Check the pool and retry."
            }
        }
    }

    public func cancelEstimate() {
        cancellingReport = inquiry != nil
        inquiry?.cancel()
    }
}

// The worker creates a new key even for --stats if its default file is gone.
// Compare only filesystem metadata in the same home passed to the worker.
private struct WorkerIdentityFile: Equatable {
    let inode: UInt64
    let modified: Date

    init?() {
        guard let home = ProcessInfo.processInfo.environment["HOME"],
              let attributes = try? FileManager.default.attributesOfItem(atPath: home + "/.antseed-worker/key"),
              let inode = attributes[.systemFileNumber] as? UInt64,
              let modified = attributes[.modificationDate] as? Date else { return nil }
        self.inode = inode
        self.modified = modified
    }
}
