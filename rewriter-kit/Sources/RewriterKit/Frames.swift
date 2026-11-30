import Foundation

/// Frames between the host supervisor and the worker, over the worker's
/// standard input and output: one kind byte, a 4-byte big-endian length, then
/// the payload.
///
/// In: `R` a request body (a rewrite or a draft's details), `L` a Local
/// Llama chat's conversation (`Conversation`), `C` cancel the request in
/// progress. Only the app sends `L`: the host's relay forwards a guest's
/// request as `R` and nothing else, so what a guest sends is never read as a
/// conversation, and a chat message is never read as a rewrite.
/// Out: `Y` ready (empty), `P` partial streamed Local Llama answer (UTF-8),
/// `A` an answer: 2-byte big-endian HTTP status, then the reply body.
public enum Frames {
    /// Rewrite frames (`R`) stay strictly bounded at 1 MiB (daemon contract).
    static let maxRewritePayload = 1 << 20
    /// Local chat frames (`L`) allow up to 8 MiB so bounded photo attachments travel to local VLM workers.
    static let maxConversationPayload = 8 << 20

    public struct Incoming: Sendable {
        public enum Kind: UInt8, Sendable { case request = 0x52, conversation = 0x4C, cancel = 0x43 }
        public let kind: Kind
        public let payload: Data
    }

    /// Frames go to a private copy of standard output, and standard output
    /// itself is pointed at standard error, so a library that prints cannot
    /// corrupt the channel.
    private static let output: FileHandle = {
        let channel = dup(STDOUT_FILENO)
        dup2(STDERR_FILENO, STDOUT_FILENO)
        return FileHandle(fileDescriptor: channel, closeOnDealloc: true)
    }()

    public static func claimOutput() { _ = output }

    @discardableResult
    public static func ready() -> Bool { write(kind: 0x59, payload: Data()) }

    @discardableResult
    public static func partial(_ text: Data) -> Bool {
        write(kind: 0x50, payload: text)
    }

    @discardableResult
    public static func answer(status: UInt16, body: Data) -> Bool {
        write(kind: 0x41, payload: Data([UInt8(status >> 8), UInt8(status & 0xff)]) + body)
    }

    private static func write(kind: UInt8, payload: Data) -> Bool {
        let length = UInt32(payload.count)
        let header = Data([kind, UInt8(length >> 24), UInt8(length >> 16 & 0xff), UInt8(length >> 8 & 0xff), UInt8(length & 0xff)])
        do {
            try output.write(contentsOf: header + payload)
            return true
        } catch {
            return false
        }
    }

    /// Reads frames on a thread of their own, so a cancel arrives while a
    /// request runs. The stream ends when the supervisor closes the channel,
    /// and fails with a `ProtocolFault` at a frame the worker cannot take; no
    /// frame is read after either.
    public static func incoming() -> AsyncThrowingStream<Incoming, any Error> {
        AsyncThrowingStream { continuation in
            Thread {
                do {
                    while let frame = try readFrame() { continuation.yield(frame) }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }.start()
        }
    }

    private static func readFrame() throws(ProtocolFault) -> Incoming? {
        guard let header = try readExactly(5) else { return nil }
        guard let kind = Incoming.Kind(rawValue: header[0]) else { throw ProtocolFault("unknown frame kind") }
        let length = header.dropFirst().reduce(0) { $0 << 8 | Int($1) }
        let limit = (kind == .conversation) ? maxConversationPayload : maxRewritePayload
        guard length <= limit else { throw ProtocolFault("frame too large") }
        guard let payload = try readExactly(length) else { throw ProtocolFault("channel closed inside a frame") }
        return Incoming(kind: kind, payload: payload)
    }

    /// nil only at a clean end of input before the first byte.
    private static func readExactly(_ count: Int) throws(ProtocolFault) -> Data? {
        var data = Data()
        while data.count < count {
            guard let block = try? FileHandle.standardInput.read(upToCount: count - data.count), !block.isEmpty else {
                if data.isEmpty { return nil }
                throw ProtocolFault("channel closed inside a frame")
            }
            data += block
        }
        return data
    }
}

/// The supervisor broke the frame protocol. The worker stops for it, once
/// the request in progress has stopped.
public struct ProtocolFault: Error, CustomStringConvertible {
    public let description: String
    public init(_ description: String) { self.description = description }
}
