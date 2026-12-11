import Foundation

/// Host end of the guest's sender (`guest/sender`) for Token Inference & Venice streaming over Tor.
public enum Sender {
    public static let port: UInt32 = 8020
    static let maxFrame = 16 << 20
    static let turn = UInt8(ascii: "Y"), auth = UInt8(ascii: "H"), request = UInt8(ascii: "R"), keep = UInt8(ascii: "S"), kept = UInt8(ascii: "K")
    static let answer = UInt8(ascii: "A"), head = UInt8(ascii: "L"), piece = UInt8(ascii: "P")

    public struct Failure: Error, CustomStringConvertible {
        public let description: String
        public init(description: String) { self.description = description }
    }

    public enum Piece: Sendable, Equatable {
        case head(status: Int, headers: [String: String]), body(Data), end(Data)
    }

    private struct Head: Decodable { let status: Int; let headers: [String: String] }

    public static func exchange(
        _ socket: Int32, authToken: String? = nil, request: @escaping @Sendable () throws -> Data, keep: @escaping @Sendable (Data) throws -> Void
    ) async throws -> Data {
        try await onThread {
            defer { close(socket) }
            try begin(socket, authToken: authToken, payload: try request())
            while let (kind, payload) = Relay.readFrame(socket, maxLength: maxFrame) {
                switch kind {
                case Self.keep:
                    try keep(payload)
                    guard Relay.write(socket, WorkerChannel.frame(kept, Data())) else { throw Failure(description: "the sender closed after a deposit change") }
                case answer: return payload
                default: throw Failure(description: "the sender sent an unknown frame")
                }
            }
            throw Failure(description: "the sender closed before answering")
        }
    }

    public static func stream(_ socket: Int32, authToken: String? = nil, request: Data) -> AsyncThrowingStream<Piece, any Error> {
        Connection.stream(socket) { emit in
            try begin(socket, authToken: authToken, payload: request)
            var headed = false
            while let (kind, payload) = Relay.readFrame(socket, maxLength: maxFrame) {
                switch kind {
                case head where !headed:
                    guard let h = try? JSONDecoder().decode(Head.self, from: payload) else { throw Failure(description: "the sender's head did not read") }
                    headed = true; emit(.head(status: h.status, headers: h.headers))
                case Self.piece where headed: emit(.body(payload))
                case answer: emit(.end(payload)); return
                default: throw Failure(description: "the sender sent an unknown frame")
                }
            }
            throw Failure(description: "the sender closed before answering")
        }
    }

    private static func begin(_ socket: Int32, authToken: String?, payload: Data) throws(Failure) {
        guard Relay.noSigPipe(socket) else { throw Failure(description: "the sender closed before its turn") }
        guard let (kind, _) = Relay.readFrame(socket, maxLength: maxFrame), kind == turn else { throw Failure(description: "the sender gave no turn") }
        if let authToken {
            guard Relay.write(socket, WorkerChannel.frame(Self.auth, Data(authToken.utf8))) else {
                throw Failure(description: "the sender closed during authentication")
            }
        }
        guard Relay.write(socket, WorkerChannel.frame(Self.request, payload)) else { throw Failure(description: "the sender closed before the request") }
    }
}
