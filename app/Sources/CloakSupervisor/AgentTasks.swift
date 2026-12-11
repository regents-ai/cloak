import CloakFFI
import CloakHost
import CryptoKit
import Foundation
import os

@MainActor
final class AgentTasks {
    private typealias Events = AsyncThrowingStream<Runner.Event, any Error>
    private var running: [UUID: (pump: Task<Void, Never>, events: Events.Continuation)] = [:]
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "supervisor")
    private static let lineFeed = Data([0x0A])
    nonisolated init() {}

    /// Runs one job in the guest. Once the guest says how the job ended, its record is sealed into
    /// `dataFolder`; `environment` is what the start check verified, by piece name.
    func run(_ request: Runner.Request, environment: [String: String], dataFolder: URL, connect: @escaping @MainActor () async throws -> Int32) -> AsyncThrowingStream<Runner.Event, any Error> {
        let (events, continuation) = Events.makeStream(), id = UUID(), started = ContinuousClock.now, startedAt = Date.now
        let pump = Task {
            var end = "cancelled", stdout = SHA256(), stderr = SHA256(), exit: (Termination, Date)?
            do {
                let socket = try await connect()
                for try await event in Runner.run(socket, request) {
                    switch event {
                    case .output(let line): stdout.update(data: line); stdout.update(data: Self.lineFeed)
                    case .error(let line): stderr.update(data: line); stderr.update(data: Self.lineFeed)
                    case .exited(let t): end = "\(t)"; exit = (t, .now)
                    }
                    continuation.yield(event)
                }
                continuation.finish()
            } catch { end = "\(error)"; continuation.finish(throwing: error) }
            running[id] = nil
            logger.info("agent task ended (\(end, privacy: .public)) after \(started.duration(to: .now), privacy: .public)")
            guard case let (termination, endedAt)? = exit else { return }
            let record = JobRecord(
                jobId: id, sessionId: request.session, model: request.model, taskSha256: Self.hex(SHA256.hash(data: Data(request.task.utf8))),
                outputSha256: Self.hex(stdout.finalize()), errorSha256: Self.hex(stderr.finalize()), exitStatus: termination.status,
                signalled: termination.signalled, startedAt: startedAt, endedAt: endedAt, environment: environment)
            do { try await Self.seal(record, into: dataFolder) }
            catch { logger.error("job record not sealed (\((error as? CloakFFIError)?.code ?? "\(type(of: error))", privacy: .public))") }
        }
        running[id] = (pump, continuation)
        continuation.onTermination = { _ in pump.cancel() }
        return events
    }

    func stop() {
        for (pump, events) in running.values { events.finish(throwing: Runner.Stop.stopped); pump.cancel() }
        running = [:]
    }

    static func refused(_ stop: Runner.Stop) -> AsyncThrowingStream<Runner.Event, any Error> {
        let (events, c) = Events.makeStream(); c.finish(throwing: stop); return events
    }

    /// The record Rust's `cloak_core::job_record::JobRecord` reads. Output and error are hashed as
    /// they arrived: each line, then a line feed.
    private struct JobRecord: Encodable, Sendable {
        let schemaVersion = "cloak.job-record.v1"
        let jobId: UUID
        let sessionId, model, taskSha256, outputSha256, errorSha256: String
        let exitStatus: Int32
        let signalled: Bool
        let startedAt, endedAt: Date
        let environment: [String: String]
    }

    private struct Seal: Encodable { let dataDir: String; let record: JobRecord }

    @concurrent
    nonisolated private static func seal(_ record: JobRecord, into dataFolder: URL) async throws {
        try CloakFFI.invokeVoid("job_record.seal", params: Seal(dataDir: dataFolder.path, record: record))
    }

    private static func hex(_ digest: SHA256.Digest) -> String { digest.map { String(format: "%02x", $0) }.joined() }
}
