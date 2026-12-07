import CloakControl
import CloakHost
import Foundation

final class Verification: Sendable {
    static let cases = Data(#"{"name":"startup","body":{"model":"target","messages":[{"role":"user","content":"Hey, could you please tell me the three biggest rivers in Europe? Thanks!!"}]},"cancel_after_ms":0}"#.utf8 + [0x0a])
    static let limit: Duration = .seconds(300)

    private enum Event: Sendable { case output(Data), ended(Guest.End), timedOut }
    private struct CaseResult: Decodable { let name, outcome: String; let error: String?; let texts: [String]?; let seconds: Double }

    let console = Pipe()
    private let events: AsyncStream<Event>
    private let feed: AsyncStream<Event>.Continuation

    init() {
        (events, feed) = AsyncStream.makeStream(of: Event.self)
        console.fileHandleForReading.readabilityHandler = { [feed] h in
            let data = h.availableData
            if data.isEmpty { h.readabilityHandler = nil } else { feed.yield(.output(data)) }
        }
    }

    func ended(_ end: Guest.End) { feed.yield(.ended(end)) }

    func passed() async throws -> String {
        let timer = Task { [feed] in guard (try? await Task.sleep(for: Self.limit)) != nil else { return }; feed.yield(.timedOut) }
        defer { timer.cancel() }
        var pending = Data(), result: CaseResult?, detail: String?, lastNote = "nothing"
        for await event in events {
            switch event {
            case .output(let data):
                pending += data
                while let end = pending.firstIndex(of: 0x0a) {
                    let line = String(decoding: pending[..<end], as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                    pending.removeSubrange(...end)
                    if line.hasPrefix("{"), let found = try? JSONDecoder().decode(CaseResult.self, from: Data(line.utf8)) {
                        result = found
                    } else if let status = line.wholeMatch(of: /cloak-guest: check exited (\d+)/)?.1 {
                        guard status == "0", let result, result.outcome == "rewritten", !(result.texts ?? []).isEmpty else {
                            throw Failure(.checkFailed, "the check exited \(status) with \(result.map { "\($0.outcome) \($0.error ?? "")" } ?? "no result")")
                        }
                        detail = "the startup check's rewrite went through the guest, the daemon and the worker in \(String(format: "%.2f", result.seconds)) s"
                    } else if line == "cloak-guest: sender ready", let detail {
                        return detail
                    } else if line.hasPrefix("cloak-guest: ") {
                        lastNote = line
                    }
                }
            case .ended(.poweredOff): throw Failure(.checkFailed, "the guest powered off before its check passed and its sender was ready; its last note: \(lastNote)")
            case .ended(.failed(let error)): throw Failure(.guestFailed, "the guest stopped: \(error)")
            case .timedOut: throw Failure(.checkFailed, "the check did not finish within \(Self.limit.components.seconds) seconds")
            }
        }
        throw CancellationError()
    }

    func end() async -> Guest.End? {
        for await event in events { if case .ended(let e) = event { return e } }
        return nil
    }

    func close() {
        console.fileHandleForReading.readabilityHandler = nil; feed.finish()
        try? console.fileHandleForReading.close(); try? console.fileHandleForWriting.close()
    }
}
