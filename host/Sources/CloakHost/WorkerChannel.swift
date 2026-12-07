import Foundation
import Synchronization

/// Framed stdin/stdout child process channel for the native rewriter/local inference worker.
public final class WorkerChannel: Sendable {
    static let maxAnswer = 16 << 20
    static let startLimit = Duration.seconds(120)

    public enum Kind: UInt8, Sendable { case request = 0x52, conversation = 0x4C }
    private enum State { case idle, running, cancelling, lost }

    public struct NotReady: Error, CustomStringConvertible {
        public let ended: Termination
        public var description: String { "it did not become ready (\(ended))" }
    }

    private let child: Child
    private let input: FileHandle
    private let output: FileHandle
    private let state = Mutex(State.idle)

    private init(executable: URL, arguments: [String]) throws {
        let toWorker = Pipe(), fromWorker = Pipe(), process = Process()
        process.executableURL = executable; process.arguments = arguments
        process.standardInput = toWorker; process.standardOutput = fromWorker
        child = try Child(process) { _ in }
        input = toWorker.fileHandleForWriting; output = fromWorker.fileHandleForReading
    }

    public static func start(executable: URL, arguments: [String]) async throws -> WorkerChannel {
        let channel = try WorkerChannel(executable: executable, arguments: arguments)
        let stopWithKill: @Sendable () -> Void = {
            channel.child.process.terminate()
            Task { await channel.child.stopped("the worker") }
        }
        let watchdog = Task {
            guard (try? await Task.sleep(for: startLimit)) != nil else { return }
            stopWithKill()
        }
        defer { watchdog.cancel() }
        let ready = try await withTaskCancellationHandler {
            try await onThread { () -> Bool in
                guard let (kind, payload) = channel.readFrame() else { return false }
                return kind == 0x59 && payload.isEmpty
            }
        } onCancel: { stopWithKill() }
        watchdog.cancel()
        guard ready, !Task.isCancelled else {
            channel.child.process.terminate()
            await channel.child.stopped("the worker")
            try Task.checkCancellation()
            throw NotReady(ended: await channel.child.exited())
        }
        return channel
    }

    public var processIdentifier: Int32 { child.process.processIdentifier }
    public var command: [String] { child.command }
    public func exited() async -> Termination { await child.exited() }

    func send(_ request: Data, as kind: Kind) -> Bool {
        state.withLock { s in
            switch s {
            case .lost: return false
            case .running, .cancelling: preconditionFailure("a request while the worker has one")
            case .idle:
                do { try input.write(contentsOf: Self.frame(kind.rawValue, request)) }
                catch { lose(&s); return false }
                s = .running; return true
            }
        }
    }

    func cancel() {
        state.withLock { s in
            guard case .running = s else { return }
            s = .cancelling
            try? input.write(contentsOf: Self.frame(0x43, Data()))
        }
    }

    func answer(onPartial: (@Sendable (Data) -> Void)? = nil) -> Data? {
        while true {
            let frame = readFrame()
            if let (kind, payload) = frame, kind == 0x50 { onPartial?(payload); continue }
            return state.withLock { s in
                switch s {
                case .idle: preconditionFailure("an answer awaited with no request at the worker")
                case .lost: return nil
                case .running, .cancelling:
                    guard let (kind, payload) = frame, kind == 0x41, payload.count >= 2 else { lose(&s); return nil }
                    s = .idle; return payload
                }
            }
        }
    }

    public func finish() async {
        state.withLock { $0 = .lost; try? input.close() }
        await child.stopped("the worker")
    }

    func end() async { child.process.terminate(); await child.stopped("the lost worker") }
    private func lose(_ state: inout State) { state = .lost; child.process.terminate() }

    private func readFrame() -> (UInt8, Data)? {
        guard let head = readExactly(5) else { return nil }
        let length = head.dropFirst().reduce(0) { $0 << 8 | Int($1) }
        guard length <= Self.maxAnswer, let payload = readExactly(length) else { return nil }
        return (head[head.startIndex], payload)
    }

    private func readExactly(_ count: Int) -> Data? {
        var data = Data()
        while data.count < count {
            guard let block = try? output.read(upToCount: count - data.count), !block.isEmpty else { return nil }
            data += block
        }
        return data
    }

    static func frame(_ kind: UInt8, _ payload: Data) -> Data {
        let n = UInt32(payload.count)
        return Data([kind, UInt8(n >> 24), UInt8(n >> 16 & 0xff), UInt8(n >> 8 & 0xff), UInt8(n & 0xff)]) + payload
    }
}
