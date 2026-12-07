import Foundation

/// Host end of the guest's SOCKS5 Tor port (port 9050 -> tor Unix socket, normalizing IPv6-zero replies to IPv4 for torsocks).
final class TorRelay: Sendable {
    static let port: UInt32 = 9050
    static let greetingTimeout = timeval(tv_sec: 10, tv_usec: 0)
    private let tor: Tor
    init(tor: Tor) { self.tor = tor }

    func accept(_ guest: Int32) { Thread { [self] in serve(guest); close(guest) }.start() }

    private func serve(_ guest: Int32) {
        var timeout = Self.greetingTimeout
        setsockopt(guest, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        guard let greeting = Self.greeting(guest) else {
            log("refused a Tor port connection that did not open with a SOCKS5 greeting"); return
        }
        var unlimited = timeval()
        setsockopt(guest, SOL_SOCKET, SO_RCVTIMEO, &unlimited, socklen_t(MemoryLayout<timeval>.size))
        guard let socks = tor.connect(guest) else { return }
        defer { tor.disconnect(guest); close(socks) }
        guard Relay.write(socks, greeting) else { return }
        let answered = DispatchSemaphore(value: 0)
        Thread {
            if Self.answer(from: socks, to: guest) { Self.copy(from: socks, to: guest) }
            Self.end(guest, socks); answered.signal()
        }.start()
        Self.copy(from: guest, to: socks); Self.end(guest, socks); answered.wait()
    }

    private static func greeting(_ socket: Int32) -> Data? {
        guard let head = Relay.read(socket, 2), head[0] == 5, head[1] > 0,
              let methods = Relay.read(socket, Int(head[1])), methods.allSatisfy({ $0 == 0 || $0 == 2 }) else { return nil }
        return head + methods
    }

    private static func answer(from tor: Int32, to guest: Int32) -> Bool {
        guard let method = Relay.read(tor, 2), Relay.write(guest, method) else { return false }
        if method[1] == 2 { guard let status = Relay.read(tor, 2), Relay.write(guest, status) else { return false } }
        guard let head = Relay.read(tor, 4) else { return false }
        guard head[3] == 4 else { return Relay.write(guest, head) }
        guard let address = Relay.read(tor, 18) else { return false }
        return Relay.write(guest, address.allSatisfy { $0 == 0 } ? head.prefix(3) + [1] + Data(count: 6) : head + address)
    }

    private static func copy(from src: Int32, to dst: Int32) {
        var buf = Data(count: 1 << 16)
        while true {
            let n = buf.withUnsafeMutableBytes { Darwin.read(src, $0.baseAddress!, $0.count) }
            if n < 0, errno == EINTR { continue }
            guard n > 0, Relay.write(dst, buf.prefix(n)) else { return }
        }
    }

    private static func end(_ a: Int32, _ b: Int32) { shutdown(a, SHUT_RDWR); shutdown(b, SHUT_RDWR) }
}
