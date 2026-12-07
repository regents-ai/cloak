import Foundation
import Synchronization

/// Host end of the guest's Pi sandbox runner (`guest/runner`).
public enum Runner {
    public static let port: UInt32 = 8030
    static let maxFrame = 16 << 20
    static let task = UInt8(ascii: "T"), output = UInt8(ascii: "O"), error = UInt8(ascii: "E"), exit = UInt8(ascii: "X"), refused = UInt8(ascii: "N")

    public struct Request: Sendable, Codable {
        public let task: String; public let session: String; public let model: String; public let pass: String
        public init(task: String, session: String, model: String, pass: String) {
            self.task = task; self.session = session; self.model = model; self.pass = pass
        }
    }

    public enum Event: Sendable, Equatable { case output(Data), error(Data), exited(Termination) }
    public enum Stop: Error, Sendable, Equatable { case notRunning, stopped, busy, invalid, ended }
    private struct Exit: Decodable { let status: Int32; let signalled: Bool }

    public static func run(_ socket: Int32, _ request: Request) -> AsyncThrowingStream<Event, any Error> {
        Connection.stream(socket) { emit in
            guard Relay.noSigPipe(socket), let payload = try? JSONEncoder().encode(request),
                  Relay.write(socket, WorkerChannel.frame(task, payload)) else { throw Stop.ended }
            while let (kind, payload) = Relay.readFrame(socket, maxLength: maxFrame) {
                switch kind {
                case output: emit(.output(payload))
                case error: emit(.error(payload))
                case exit:
                    guard let e = try? JSONDecoder().decode(Exit.self, from: payload) else { throw Stop.ended }
                    emit(.exited(Termination(status: e.status, signalled: e.signalled))); return
                case refused:
                    throw payload == Data("busy".utf8) ? Stop.busy : (payload == Data("invalid".utf8) ? Stop.invalid : Stop.ended)
                default: throw Stop.ended
                }
            }
            throw Stop.ended
        }
    }
}

/// Thread-safe guest socket wrapper ensuring shutdown never races fd reuse.
final class Connection: Sendable {
    private let socket: Int32
    private let open = Mutex(true)
    init(_ socket: Int32) { self.socket = socket }
    func shut() { open.withLock { if $0 { shutdown(socket, SHUT_RDWR) } } }
    func close() { open.withLock { $0 = false; Darwin.close(socket) } }

    static func stream<E: Sendable>(_ socket: Int32, _ body: @escaping @Sendable ((E) -> Void) throws -> Void) -> AsyncThrowingStream<E, any Error> {
        let (events, cont) = AsyncThrowingStream.makeStream(of: E.self, throwing: (any Error).self)
        let conn = Connection(socket)
        cont.onTermination = { _ in conn.shut() }
        Thread {
            defer { conn.close() }
            do { try body { cont.yield($0) }; cont.finish() }
            catch { cont.finish(throwing: error) }
        }.start()
        return events
    }
}
