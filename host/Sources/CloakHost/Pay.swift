import Foundation

/// Host end of the guest's payer (`guest/pay`) over framed vsock port 8021.
public enum Pay {
    public static let port: UInt32 = 8021
    static let maxFrame = 16 << 20
    static let held = UInt8(ascii: "H"), answer = UInt8(ascii: "A")

    public enum Ask: UInt8, Sendable { case request = 0x52, call = 0x43, view = 0x56 }
    public enum Event: Sendable, Equatable { case held(Data), answer(Data) }

    public struct Failure: Error, CustomStringConvertible {
        public let description: String
        public init(description: String) { self.description = description }
    }

    public static func exchange(_ socket: Int32, _ ask: Ask, _ payload: Data) -> AsyncThrowingStream<Event, any Error> {
        Connection.stream(socket) { emit in
            guard Relay.noSigPipe(socket) else { throw Failure(description: "the payer closed before the request") }
            guard payload.count <= maxFrame else { throw Failure(description: "the request is larger than a frame") }
            guard Relay.write(socket, WorkerChannel.frame(ask.rawValue, payload)) else { throw Failure(description: "the payer closed before the request") }
            while let (kind, payload) = Relay.readFrame(socket, maxLength: maxFrame) {
                switch kind {
                case held where ask == .request: emit(.held(payload))
                case answer: emit(.answer(payload)); return
                default: throw Failure(description: "the payer sent an unknown frame")
                }
            }
            throw Failure(description: "the payer closed before answering")
        }
    }
}
