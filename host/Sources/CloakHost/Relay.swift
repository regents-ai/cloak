import Foundation
import Synchronization

/// Host end of the guest rewrite channel (token + R/A frames, serialized, resting/waking & loss replacement).
public final class Relay: Sendable {
    public typealias AfterLoss = @Sendable () async -> WorkerChannel?

    public struct Resting: Sendable {
        let after: @Sendable () -> Duration?
        let start: @Sendable () async throws -> WorkerChannel
        let changed: @Sendable (Change) -> Void
        public init(after: @escaping @Sendable () -> Duration?, start: @escaping @Sendable () async throws -> WorkerChannel, changed: @escaping @Sendable (Change) -> Void) {
            self.after = after; self.start = start; self.changed = changed
        }
    }

    public enum Change: Sendable { case rested, woke(WorkerChannel), cannotWake(any Error), exited(Termination) }

    static let port: UInt32 = 8012
    static let maxRequest = 1 << 20
    static let requestTimeout = timeval(tv_sec: 10, tv_usec: 0)

    private enum Slot {
        case serving(WorkerChannel), resting(Task<Void, Never>), waking(Task<Void, Never>), replacing(Task<Void, Never>), none, finished
    }
    private struct State {
        var slot: Slot; var requests = 0; var idle: Task<Void, Never>?; var watched: WorkerChannel?
    }

    let token = randomBytes(32)
    private let afterLoss: AfterLoss
    private let resting: Resting?
    private let state: Mutex<State>
    private let yielding = Mutex<Call?>(nil)
    private let queue = DispatchQueue(label: "sh.regents.cloak.relay")
    private let watch = DispatchQueue(label: "sh.regents.cloak.relay.watch")

    public init(worker: WorkerChannel, afterLoss: @escaping AfterLoss) {
        state = Mutex(State(slot: .serving(worker))); self.afterLoss = afterLoss; resting = nil
    }

    public init(worker: WorkerChannel, resting: Resting) {
        state = Mutex(State(slot: .serving(worker), watched: worker)); afterLoss = { nil }; self.resting = resting
        watchExit(of: worker, resting)
        state.withLock { arm(&$0) }
    }

    public init(resting: Resting) {
        state = Mutex(State(slot: .resting(Task {}))); afterLoss = { nil }; self.resting = resting
    }

    func accept(_ socket: Int32) {
        arrived(); giveWay(to: nil)
        queue.async { [self] in
            let lost = serve(socket)
            close(socket)
            if let lost { replaceAfter(lost) }
            answered()
        }
    }

    public func answer(
        to request: Data, as kind: WorkerChannel.Kind = .request, yielding: Bool = false,
        onWaking: (@Sendable () -> Void)? = nil, onReady: (@Sendable () -> Void)? = nil, onPartial: (@Sendable (Data) -> Void)? = nil
    ) async -> Data? {
        let call = Call()
        arrived(); giveWay(to: yielding ? call : nil)
        return await withTaskCancellationHandler {
            await withCheckedContinuation { cont in
                queue.async { [self] in
                    let (ans, lost) = serve(request, kind, call, onWaking: onWaking, onReady: onReady, onPartial: onPartial)
                    cont.resume(returning: ans)
                    if let lost { replaceAfter(lost) }
                    answered()
                }
            }
        } onCancel: { call.cancel() }
    }

    private final class Call: Sendable {
        private enum State { case waiting, atWorker(WorkerChannel), cancelled, finished }
        private let state = Mutex(State.waiting)

        func send(_ request: Data, as kind: WorkerChannel.Kind, to worker: WorkerChannel) -> Bool? {
            state.withLock { s in
                guard case .waiting = s else { return nil }
                guard worker.send(request, as: kind) else { return false }
                s = .atWorker(worker); return true
            }
        }
        func cancel() {
            state.withLock { s in
                switch s {
                case .waiting: s = .cancelled
                case .atWorker(let w): w.cancel(); s = .cancelled
                case .cancelled, .finished: break
                }
            }
        }
        var isCancelled: Bool { state.withLock { if case .cancelled = $0 { true } else { false } } }
        func finish() { state.withLock { $0 = .finished } }
    }

    private func giveWay(to next: Call?) { yielding.withLock { $0?.cancel(); $0 = next } }
    private func arrived() { state.withLock { $0.requests += 1; $0.idle?.cancel(); $0.idle = nil } }
    private func answered() { state.withLock { $0.requests -= 1; arm(&$0) } }

    private func arm(_ state: inout State) {
        guard let resting, state.requests == 0, case .serving = state.slot, let after = resting.after() else { return }
        state.idle = Task {
            guard (try? await Task.sleep(for: after)) != nil else { return }
            rest(resting)
        }
    }

    private func rest(_ resting: Resting) {
        state.withLock { s in
            guard !Task.isCancelled, s.requests == 0, case .serving(let w) = s.slot, s.watched === w else { return }
            s.idle = nil; s.watched = nil
            s.slot = .resting(Task { await w.finish(); resting.changed(.rested) })
        }
    }

    public func restNow() async {
        guard let resting else { return }
        let task: Task<Void, Never>? = state.withLock { s in
            if case .resting(let existing) = s.slot { return existing }
            guard s.requests == 0, case .serving(let w) = s.slot, s.watched === w else { return nil }
            s.idle?.cancel(); s.idle = nil; s.watched = nil
            let t = Task { await w.finish(); resting.changed(.rested) }
            s.slot = .resting(t); return t
        }
        await task?.value
    }

    private func worker(onWaking: (@Sendable () -> Void)? = nil) -> WorkerChannel? {
        let woken = DispatchSemaphore(value: 0)
        let waking = state.withLock { s -> Bool in
            guard case .resting(let rest) = s.slot, let resting = self.resting else { return false }
            s.slot = .waking(Task { await wake(after: rest, resting); woken.signal() })
            return true
        }
        if waking { onWaking?(); woken.wait() }
        guard case .serving(let w) = state.withLock({ $0.slot }) else { return nil }
        return w
    }

    private func wake(after rest: Task<Void, Never>, _ resting: Resting) async {
        await rest.value
        var next: WorkerChannel?
        do { try Task.checkCancellation(); next = try await resting.start() }
        catch is CancellationError {}
        catch { resting.changed(.cannotWake(error)) }
        state.withLock { $0.slot = next.map(Slot.serving) ?? .none; $0.watched = next }
        guard let next else { return }
        resting.changed(.woke(next))
        watchExit(of: next, resting)
    }

    private func watchExit(of worker: WorkerChannel, _ resting: Resting) {
        Task {
            let end = await worker.exited()
            if state.withLock({ s in guard s.watched === worker else { return false }; s.watched = nil; return true }) {
                resting.changed(.exited(end))
            }
        }
    }

    private func replaceAfter(_ lost: WorkerChannel) {
        _ = state.withLock { s in
            if case .finished = s.slot { return false }
            queue.suspend(); s.slot = .replacing(Task { await replace(lost) }); return true
        }
    }

    public func finish() async {
        while true {
            let next: Slot = state.withLock { s in
                let cur = s.slot
                switch cur {
                case .replacing, .waking: return cur
                case .serving, .resting, .none, .finished:
                    s.slot = .finished; s.idle?.cancel(); s.idle = nil; s.watched = nil; return cur
                }
            }
            switch next {
            case .replacing(let r): await r.value
            case .waking(let w): w.cancel(); await w.value
            case .serving(let w): await w.finish(); return
            case .resting(let r): await r.value; return
            case .none, .finished: return
            }
        }
    }

    private func serve(_ socket: Int32) -> WorkerChannel? {
        var timeout = Self.requestTimeout
        setsockopt(socket, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        guard let presented = Self.read(socket, 32), Self.same(presented, token) else {
            log("refused a connection without the channel token"); return nil
        }
        guard let (kind, request) = Self.readFrame(socket, maxLength: Self.maxRequest), kind == 0x52 else { return nil }
        guard let worker = worker() else { log("no worker; closing the guest connection without an answer"); return nil }
        guard worker.send(request, as: .request), let answer = cancellingOnClose(socket, worker) else {
            log("worker lost; closing the guest connection without an answer"); return worker
        }
        Self.write(socket, WorkerChannel.frame(0x41, answer))
        return nil
    }

    private func serve(
        _ request: Data, _ kind: WorkerChannel.Kind, _ call: Call,
        onWaking: (@Sendable () -> Void)? = nil, onReady: (@Sendable () -> Void)? = nil, onPartial: (@Sendable (Data) -> Void)?
    ) -> (Data?, WorkerChannel?) {
        defer { call.finish() }
        guard !call.isCancelled else { return (nil, nil) }
        guard let worker = worker(onWaking: onWaking) else { log("no worker; the app's request has no answer"); return (nil, nil) }
        onReady?()
        guard let sent = call.send(request, as: kind, to: worker) else { return (nil, nil) }
        guard sent, let answer = worker.answer(onPartial: onPartial) else { log("worker lost; the app's request has no answer"); return (nil, worker) }
        return (answer, nil)
    }

    private func replace(_ lost: WorkerChannel) async {
        await lost.end()
        let next = await afterLoss()
        state.withLock { $0.slot = next.map(Slot.serving) ?? .none }
        queue.resume()
    }

    private func cancellingOnClose(_ socket: Int32, _ worker: WorkerChannel) -> Data? {
        let closed = DispatchSource.makeReadSource(fileDescriptor: socket, queue: watch)
        let released = DispatchSemaphore(value: 0)
        closed.setEventHandler { [unowned closed] in worker.cancel(); closed.cancel() }
        closed.setCancelHandler { released.signal() }
        closed.resume()
        defer { closed.cancel(); released.wait() }
        return worker.answer()
    }

    static func read(_ socket: Int32, _ count: Int) -> Data? {
        var data = Data(count: count), done = 0
        while done < count {
            let n = data.withUnsafeMutableBytes { Darwin.read(socket, $0.baseAddress! + done, count - done) }
            if n < 0, errno == EINTR { continue }
            guard n > 0 else { return nil }
            done += n
        }
        return data
    }

    static func readFrame(_ socket: Int32, maxLength: Int) -> (UInt8, Data)? {
        guard let head = read(socket, 5) else { return nil }
        let length = head.dropFirst().reduce(0) { $0 << 8 | Int($1) }
        guard length <= maxLength, let payload = length == 0 ? Data() : read(socket, length) else { return nil }
        return (head[head.startIndex], payload)
    }

    static func noSigPipe(_ socket: Int32) -> Bool {
        var on: Int32 = 1
        return setsockopt(socket, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size)) == 0
    }

    @discardableResult
    static func write(_ socket: Int32, _ data: Data) -> Bool {
        var done = 0
        while done < data.count {
            let n = data.withUnsafeBytes { Darwin.write(socket, $0.baseAddress! + done, data.count - done) }
            if n < 0, errno == EINTR { continue }
            guard n > 0 else { return false }
            done += n
        }
        return true
    }

    private static func same(_ a: Data, _ b: Data) -> Bool { a.count == b.count && zip(a, b).reduce(0) { $0 | ($1.0 ^ $1.1) } == 0 }
}

public func log(_ message: String) { FileHandle.standardError.write(Data("cloak-host: \(message)\n".utf8)) }

func randomBytes(_ count: Int) -> Data {
    var gen = SystemRandomNumberGenerator()
    return Data((0..<count).map { _ in UInt8.random(in: .min ... .max, using: &gen) })
}
