import CloakHost
import Foundation
import os

@MainActor
final class AgentTasks {
    private typealias Events = AsyncThrowingStream<Runner.Event, any Error>
    private var running: [UUID: (pump: Task<Void, Never>, events: Events.Continuation)] = [:]
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "supervisor")
    nonisolated init() {}

    func run(_ request: Runner.Request, connect: @escaping @MainActor () async throws -> Int32) -> AsyncThrowingStream<Runner.Event, any Error> {
        let (events, continuation) = Events.makeStream(), id = UUID(), started = ContinuousClock.now
        let pump = Task {
            var end = "cancelled"
            do {
                let socket = try await connect()
                for try await event in Runner.run(socket, request) {
                    if case .exited(let t) = event { end = "\(t)" }
                    continuation.yield(event)
                }
                continuation.finish()
            } catch { end = "\(error)"; continuation.finish(throwing: error) }
            running[id] = nil
            logger.info("agent task ended (\(end, privacy: .public)) after \(started.duration(to: .now), privacy: .public)")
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
}
