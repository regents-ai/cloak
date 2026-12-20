import CloakHost
import Foundation
import Observation

@MainActor
@Observable
public final class Agent {
    public struct Parts {
        let run: @MainActor (Runner.Request) -> AsyncThrowingStream<Runner.Event, any Error>
        let pass: @MainActor (UUID, Payment) -> String?
        let reworded: @MainActor (UUID) -> String?

        public init(
            run: @escaping @MainActor (Runner.Request) -> AsyncThrowingStream<Runner.Event, any Error>,
            pass: @escaping @MainActor (UUID, Payment) -> String?, reworded: @escaping @MainActor (UUID) -> String?
        ) { self.run = run; self.pass = pass; self.reworded = reworded }
    }

    public struct Run {
        public internal(set) var turn: Turn
        public let started: Date
        let task: Task<Void, Never>
        let revoke: @MainActor () -> Void
    }

    public enum End: Error, Sendable, Equatable { case stopped, cloakStopped, unreachable, failed(String?) }

    public private(set) var runs: [UUID: Run] = [:]
    public private(set) var ends: [UUID: End] = [:]
    public private(set) var ran: Set<UUID> = []
    @ObservationIgnored private let parts: Parts

    public init(parts: Parts) { self.parts = parts }
    public func restarted() { ran = [] }

    public func run(
        _ task: String, in conversation: UUID, paying payment: Payment,
        model: @escaping @MainActor () async throws(End) -> String, keep: @escaping (Turn) -> Void
    ) {
        run(task, in: conversation, pass: { [parts] in parts.pass(conversation, payment) },
            revoke: {}, model: model, keep: keep)
    }

    package func run(
        _ task: String, in conversation: UUID, pass: @escaping @MainActor () -> String?,
        revoke: @escaping @MainActor () -> Void,
        model: @escaping @MainActor () async throws(End) -> String, keep: @escaping (Turn) -> Void
    ) {
        guard runs[conversation] == nil else {
            revoke()
            return
        }
        let turn = Turn(original: task, reworded: nil, steps: [])
        runs[conversation] = Run(turn: turn, started: .now, task: Task {
            await follow(task, in: conversation, pass: pass, model: model, keep: keep)
        }, revoke: revoke)
        keep(turn)
    }

    public func stop(_ conversation: UUID) {
        runs[conversation]?.revoke()
        runs[conversation]?.task.cancel()
    }

    private func follow(
        _ task: String, in conversation: UUID, pass: @MainActor () -> String?,
        model: () async throws(End) -> String, keep: (Turn) -> Void
    ) async {
        let ending: Result<String, End>
        do throws(End) {
            let model = try await model()
            guard !Task.isCancelled else { throw .stopped }
            guard let pass = pass() else { throw .unreachable }
            ending = await answer(parts.run(Runner.Request(task: task, session: conversation.uuidString, model: model, pass: pass)), in: conversation)
        } catch { ending = .failure(Task.isCancelled ? .stopped : error) }
        guard let run = runs.removeValue(forKey: conversation) else { return }
        run.revoke()
        var turn = run.turn
        switch ending { case .success(let ans): turn.answer = ans; case .failure(let end): ends[turn.id] = end }
        keep(turn)
    }

    private func answer(_ events: AsyncThrowingStream<Runner.Event, any Error>, in conversation: UUID) async -> Result<String, End> {
        var last: PiEvent?, stop: (any Error)?
        do {
            for try await event in events {
                guard case .output(let line) = event else { continue }
                ran.insert(conversation)
                switch PiEvent(line: line) {
                case .step(let step)?: last = nil; runs[conversation]?.turn.steps?.append(step); learnReworded(in: conversation)
                case .answer(let answer)?: last = .answer(answer); learnReworded(in: conversation)
                case .failure(let sentence)?: last = .failure(sentence)
                case nil: break
                }
            }
        } catch { stop = error }
        switch (last, stop as? Runner.Stop) {
        case (.answer(let answer)?, _) where !answer.allSatisfy(\.isWhitespace): return .success(answer)
        case _ where Task.isCancelled: return .failure(.stopped)
        case (_, .stopped?), (_, .notRunning?): return .failure(.cloakStopped)
        case (.failure(let sentence)?, _): return .failure(.failed(sentence))
        default: return .failure(.failed(nil))
        }
    }

    private func learnReworded(in conversation: UUID) {
        guard runs[conversation]?.turn.reworded == nil, let reworded = parts.reworded(conversation) else { return }
        runs[conversation]?.turn.reworded = reworded
    }
}

public enum Block: Sendable, Equatable {
    case notRunning, noWallet, noFunds, closed

    public init?(running: Bool, closed: Bool) {
        if !running { self = .notRunning } else if closed { self = .closed } else { return nil }
    }

    public init?(running: Bool, hasWallet: Bool, lacksFunds: Bool) {
        if !running { self = .notRunning } else if !hasWallet { self = .noWallet } else if lacksFunds { self = .noFunds } else { return nil }
    }
}
