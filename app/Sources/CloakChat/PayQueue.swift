import CloakHost
import Foundation
import Observation

@MainActor
@Observable
public final class PayQueue {
    public enum Rank: Sendable, Equatable { case owner, door }
    private struct Waiter { let id: UUID; let rank: Rank; let go: CheckedContinuation<Void, Never> }
    private enum Hold { case none, held, over }

    private var waiters: [Waiter] = []
    private var out: UUID?
    public private(set) var held = false
    @ObservationIgnored private let line: PayLine
    @ObservationIgnored private let hold: Duration

    public init(line: @escaping PayLine, hold: Duration = PayLimit.hold) { self.line = line; self.hold = hold }
    public var sending: Bool { out != nil }
    public var waiting: Int { waiters.count }

    public func complete(_ body: Data, identity: String, rank: Rank) async throws(PayStop) -> Data {
        let payload = try encode(PayFrame.Request(identity: identity, body: String(decoding: body, as: UTF8.self)), label: "request")
        let id = UUID()
        try await turn(id, rank)
        defer { finish(id) }
        guard !Task.isCancelled else { throw PayStop(.cancelled, "cancelled before sending") }
        let answer = try await exchange(.request, payload, limit: PayLimit.answer)
        guard answer.status == 200 else { throw PayStop(status: answer.status, body: answer.body) }
        return Data(answer.body.utf8)
    }

    private func turn(_ id: UUID, _ rank: Rank) async throws(PayStop) {
        await withTaskCancellationHandler {
            await withCheckedContinuation { go in
                waiters.append(Waiter(id: id, rank: rank, go: go)); advance()
            }
        } onCancel: { Task { @MainActor in self.leave(id) } }
        guard out == id else { throw PayStop(.cancelled, "cancelled while waiting for its turn") }
    }

    private func leave(_ id: UUID) {
        guard let index = waiters.firstIndex(where: { $0.id == id }) else { return }
        waiters.remove(at: index).go.resume()
    }

    private func advance() {
        guard out == nil, let index = waiters.firstIndex(where: { $0.rank == .owner }) ?? waiters.indices.first else { return }
        let next = waiters.remove(at: index)
        out = next.id; next.go.resume()
    }

    private func finish(_ id: UUID) {
        guard out == id else { return }
        out = nil; held = false; advance()
    }

    public func call(_ method: String, _ path: String, body: Data? = nil, limit: Duration = PayLimit.read) async throws(PayStop) -> Data {
        let payload = try encode(PayFrame.Call(method: method, path: path, body: body.map { String(decoding: $0, as: UTF8.self) } ?? ""), label: "call")
        let answer = try await exchange(.call, payload, limit: limit)
        guard (200..<300).contains(answer.status) else {
            let reason = Self.answerDetail(answer.body).map { ": \($0)" } ?? ""
            throw PayStop(.failed, "\(method) \(path) answered \(answer.status)\(reason)")
        }
        return Data(answer.body.utf8)
    }

    public func view(chain: Bool) async throws(PayStop) -> DepositView {
        let payload = try encode(PayFrame.View(chain: chain), label: "read")
        let answer = try await exchange(.view, payload, limit: PayLimit.read)
        guard answer.status == 200 else {
            let reason = Self.answerDetail(answer.body).map { ": \($0)" } ?? ""
            throw PayStop(.failed, "the read answered \(answer.status)\(reason)")
        }
        do { return try JSONDecoder.pay.decode(DepositView.self, from: Data(answer.body.utf8)) }
        catch { throw PayStop(.failed, "the read did not read: \(error)") }
    }

    private func encode<T: Encodable>(_ frame: T, label: String) throws(PayStop) -> Data {
        do { return try JSONEncoder().encode(frame) } catch { throw PayStop(.failed, "cannot build the \(label): \(error)") }
    }

    private static func answerDetail(_ body: String) -> String? {
        struct Flat: Decodable { let error: String }
        struct Nested: Decodable { struct Inner: Decodable { let message: String? }; let error: Inner }
        let data = Data(body.utf8)
        guard let raw = (try? JSONDecoder().decode(Flat.self, from: data))?.error
            ?? (try? JSONDecoder().decode(Nested.self, from: data))?.error.message else { return nil }
        let cleaned = raw.replacingOccurrences(of: "\r", with: " ").replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { return nil }
        return cleaned.count > 160 ? String(cleaned.prefix(160)) + "…" : cleaned
    }

    private func exchange(_ ask: Pay.Ask, _ payload: Data, limit: Duration) async throws(PayStop) -> PayFrame.Answer {
        guard !Task.isCancelled else { throw PayStop(.cancelled, "cancelled") }
        let events: AsyncThrowingStream<Pay.Event, any Error>
        do { events = try await line(ask, payload) } catch { throw PayStop(.unreachable, "\(error)") }
        let watch = Watch(), hold = self.hold
        let reader = Task { () throws -> Data in
            for try await event in events {
                switch event {
                case .held(let data):
                    guard let frame = try? JSONDecoder().decode(PayFrame.Held.self, from: data) else {
                        throw PayStop(.failed, "an H frame did not read")
                    }
                    if ask == .request { held = frame.held }
                    watch.arm(frame.held ? .held : .over, for: frame.held ? hold : limit)
                case .answer(let data): return data
                }
            }
            throw PayStop(.ended, "the payer closed before answering")
        }
        watch.reader = reader; watch.arm(.none, for: limit)
        let result = await withTaskCancellationHandler { await reader.result } onCancel: { reader.cancel() }
        watch.stop()
        switch result {
        case .success(let data):
            guard let answer = try? JSONDecoder().decode(PayFrame.Answer.self, from: data) else {
                throw PayStop(.failed, "the answer frame did not read")
            }
            return answer
        case .failure(let error):
            if let ran = watch.ranOut {
                throw ran == .held ? PayStop(.heldTooLong, "held past \(hold)") : PayStop(.timedOut, "no answer within the limit")
            }
            if Task.isCancelled { throw PayStop(.cancelled, "cancelled") }
            if let stop = error as? PayStop {
                if watch.hold == .held, stop.code == .ended { throw PayStop(.unreachable, "the payer went away during the hold") }
                throw stop
            }
            if watch.hold == .held { throw PayStop(.unreachable, "the payer went away during the hold") }
            throw PayStop(.ended, "\(error)")
        }
    }

    @MainActor
    private final class Watch {
        var reader: Task<Data, any Error>?
        private(set) var hold = Hold.none
        private(set) var ranOut: Hold?
        private var timer: Task<Void, Never>?

        func arm(_ hold: Hold, for duration: Duration) {
            timer?.cancel(); self.hold = hold
            timer = Task { [weak self] in
                guard (try? await Task.sleep(for: duration)) != nil, let self else { return }
                ranOut = hold; reader?.cancel()
            }
        }
        func stop() { timer?.cancel() }
    }
}
