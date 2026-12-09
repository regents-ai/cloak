import AppKit
import Darwin
import Foundation
import Network
import Security
public struct ShieldedWalletProblem: Error, Equatable, Sendable {
    public let message: String
    public init(message: String) { self.message = message }
    public static let stopped = Self(message: "The wallet stopped unexpectedly. Try again."), unreadable = Self(message: "The wallet sent an answer Cloak couldn’t read."), cannotStart = Self(message: "The wallet couldn’t start.")
    public static let tunnel = Self(message: "Cloak couldn’t open a connection for the wallet. Try again."), keychain = Self(message: "Cloak couldn’t access this Mac’s Keychain. Unlock it and try again.")
    public static let walletSaved = Self(message: "A wallet is already saved on this Mac."), noWallet = Self(message: "No wallet is saved on this Mac."), folder = Self(message: "Cloak couldn’t open the wallet’s folder.")
    public static let cleanup = Self(message: "Cloak couldn’t delete the wallet’s saved balances. Try again."), noPhrase = Self(message: "This wallet was added with a viewing key, so it has no recovery phrase.")
    public static let noTestChain = Self(message: "Start the test chain first."), testChainUnreadable = Self(message: "Cloak couldn’t read the test chain’s details."), testChainStart = Self(message: "The test chain couldn’t start."), testChainStopped = Self(message: "The test chain stopped.")
    public static let offline = Self(message: "Local only blocks all network access. Saved balances stay available offline."), torUnavailable = Self(message: "Cloak’s bundled Tor binary couldn’t be started. Refusing clearnet fallback.")
    public static let torBootstrapFailed = Self(message: "Tor couldn’t bootstrap a circuit in time. Refusing clearnet fallback."), directDisallowed = Self(message: "Anon only requires Tor for every Shielded Wallet connection.")
    public static let authenticationCancelled = Self(message: "Touch ID or password confirmation was cancelled."), invalidChecksum = Self(message: "That Ethereum address has an invalid EIP-55 checksum. Check the capitalization.")
}
public enum ShieldedWalletTransportDecision: Equatable, Sendable { case offline, torRequired, directClearnetOptIn }
public enum ShieldedWalletTransportPolicy {
    public static func decide(profile: SecurityProfile, allowDirectWithoutTor: Bool) -> ShieldedWalletTransportDecision {
        switch profile { case .localOnly: .offline; case .anonCloud: .torRequired; case .privateCloud: allowDirectWithoutTor ? .directClearnetOptIn : .torRequired }
    }
}
public enum ShieldedWalletSessionGate {
    public enum PhaseKind: Equatable, Sendable { case closed, noWallet, needsTestChain, opening, locked, ready, failed }
    public static func allowsReopen(isShowing: Bool, phase: PhaseKind) -> Bool {
        isShowing && phase != .locked
    }
    public static func phaseAfterEndSession(_ current: PhaseKind) -> PhaseKind {
        current == .locked ? .locked : .closed
    }
}
public enum ShieldedEIP55 {
    public enum Validation: Equatable, Sendable { case valid(checksummed: String), invalidChecksum(expected: String), invalidFormat }
    public static func validate(_ raw: String) -> Validation {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard trimmed.hasPrefix("0x") || trimmed.hasPrefix("0X") else { return .invalidFormat }
        let body = String(trimmed.dropFirst(2)); guard body.count == 40, body.utf8.allSatisfy(isASCIIHex) else { return .invalidFormat }
        let expected = checksummed(hexBody: body.lowercased()), hasLower = body.contains { ("a"..."f").contains($0) }, hasUpper = body.contains { ("A"..."F").contains($0) }
        return (hasLower && hasUpper && trimmed != expected) ? .invalidChecksum(expected: expected) : .valid(checksummed: expected)
    }
    public static func checksummed(hexBody lowerHex: String) -> String {
        let digest = keccak256(Data(lowerHex.utf8)); var out = "0x"; out.reserveCapacity(42)
        for (i, s) in lowerHex.utf8.enumerated() {
            let nibble = (digest[i / 2] >> (i.isMultiple(of: 2) ? 4 : 0)) & 0x0F
            out.append(Character(UnicodeScalar(s >= 97 && s <= 102 && nibble >= 8 ? s - 32 : s)))
        }
        return out
    }
    static func isASCIIHex(_ b: UInt8) -> Bool { (48...57).contains(b) || (65...70).contains(b) || (97...102).contains(b) }
    public static func keccak256(_ input: Data) -> [UInt8] {
        let rate = 136; var st = [UInt64](repeating: 0, count: 25), bytes = [UInt8](input)
        bytes.append(0x01); while bytes.count % rate != 0 { bytes.append(0x00) }; bytes[bytes.count - 1] |= 0x80
        for offset in stride(from: 0, to: bytes.count, by: rate) {
            for lane in 0..<(rate / 8) { let base = offset + lane * 8; var word: UInt64 = 0; for b in 0..<8 { word |= UInt64(bytes[base + b]) << UInt64(b * 8) }; st[lane] ^= word }
            keccakF1600(&st)
        }
        var out = [UInt8](repeating: 0, count: 32); for lane in 0..<4 { let w = st[lane]; for b in 0..<8 { out[lane * 8 + b] = UInt8(truncatingIfNeeded: w >> UInt64(b * 8)) } }; return out
    }
    private static func keccakF1600(_ st: inout [UInt64]) {
        let rc: [UInt64] = [0x0000000000000001, 0x0000000000008082, 0x800000000000808A, 0x8000000080008000, 0x000000000000808B, 0x0000000080000001, 0x8000000080008081, 0x8000000000008009, 0x000000000000008A, 0x0000000000000088, 0x0000000080008009, 0x000000008000000A, 0x000000008000808B, 0x800000000000008B, 0x8000000000008089, 0x8000000000008003, 0x8000000000008002, 0x8000000000000080, 0x000000000000800A, 0x800000008000000A, 0x8000000080008081, 0x8000000000008080, 0x0000000080000001, 0x8000000080008008]
        let rotc: [UInt64] = [1, 3, 6, 10, 15, 21, 28, 36, 45, 55, 2, 14, 27, 41, 56, 8, 25, 43, 62, 18, 39, 61, 20, 44]
        let piln = [10, 7, 11, 17, 18, 3, 5, 16, 8, 21, 24, 4, 15, 23, 19, 13, 12, 2, 20, 14, 22, 9, 6, 1]
        var bc = [UInt64](repeating: 0, count: 5)
        for round in 0..<24 {
            for i in 0..<5 { bc[i] = st[i] ^ st[i + 5] ^ st[i + 10] ^ st[i + 15] ^ st[i + 20] }
            for i in 0..<5 { let t = bc[(i + 4) % 5] ^ rotl(bc[(i + 1) % 5], by: 1); for j in stride(from: 0, to: 25, by: 5) { st[j + i] ^= t } }
            var t = st[1]; for i in 0..<24 { let j = piln[i]; bc[0] = st[j]; st[j] = rotl(t, by: rotc[i]); t = bc[0] }
            for j in stride(from: 0, to: 25, by: 5) { for i in 0..<5 { bc[i] = st[j + i] }; for i in 0..<5 { st[j + i] ^= (~bc[(i + 1) % 5]) & bc[(i + 2) % 5] } }
            st[0] ^= rc[round]
        }
    }
    @inline(__always) private static func rotl(_ x: UInt64, by n: UInt64) -> UInt64 { (x << n) | (x >> (64 - n)) }
}
public enum ShieldedWalletTransport: Sendable, Equatable { case tor(socketPath: String), directClearnet }
public struct ShieldedWalletEndpoint: Hashable, Sendable {
    public let host: String; public let port: UInt16
    public init(host: String, port: UInt16 = 443) { self.host = host.lowercased(); self.port = port }
    public static func validatedTLSPort(_ port: UInt16) -> Bool { port == 443 || port == 9067 || port >= 1024 }
}
public final class ShieldedWalletTunnel: Sendable {
    public let port: UInt16; public let transport: ShieldedWalletTransport; private let listener: NWListener
    private let tracker: ConnectionTracker
    private static let queue = DispatchQueue(label: "sh.regents.cloak.shielded-wallet.tunnel"), headLimit = 8192

    private final class ConnectionTracker: @unchecked Sendable {
        private let lock = NSLock()
        private var stopped = false
        private var active: [ObjectIdentifier: NWConnection] = [:]
        func track(_ conn: NWConnection) -> Bool {
            lock.lock(); defer { lock.unlock() }
            guard !stopped else { return false }
            active[ObjectIdentifier(conn)] = conn
            return true
        }
        func untrack(_ conn: NWConnection) {
            lock.lock(); active.removeValue(forKey: ObjectIdentifier(conn)); lock.unlock()
        }
        func stopAll() {
            lock.lock(); stopped = true; let conns = Array(active.values); active.removeAll(); lock.unlock()
            for c in conns { c.stateUpdateHandler = nil; c.cancel() }
        }
    }

    private init(port: UInt16, transport: ShieldedWalletTransport, listener: NWListener, tracker: ConnectionTracker) {
        self.port = port; self.transport = transport; self.listener = listener; self.tracker = tracker
    }
    public static func start(allowing hosts: Set<String>, transport: ShieldedWalletTransport) async throws -> ShieldedWalletTunnel { try await start(allowingEndpoints: Set(hosts.map { ShieldedWalletEndpoint(host: $0, port: 443) }), transport: transport) }
    public static func start(allowingEndpoints endpoints: Set<ShieldedWalletEndpoint>, transport: ShieldedWalletTransport) async throws -> ShieldedWalletTunnel {
        let normalized = Set(endpoints.compactMap { ep -> ShieldedWalletEndpoint? in
            let h = ep.host.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard !h.isEmpty, h.utf8.count <= 255, !h.contains(where: \.isWhitespace), ShieldedWalletEndpoint.validatedTLSPort(ep.port) else { return nil }
            return ShieldedWalletEndpoint(host: h, port: ep.port)
        })
        let allowedPorts = Set(normalized.map(\.port)), params = NWParameters.tcp; params.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        let listener: NWListener; do { listener = try NWListener(using: params) } catch { throw ShieldedWalletProblem.tunnel }
        let tracker = ConnectionTracker()
        listener.newConnectionHandler = { client in
            guard tracker.track(client) else { client.cancel(); return }
            client.start(queue: queue)
            readHead(of: client, buffered: Data(), allowing: normalized, allowedPorts: allowedPorts, transport: transport, tracker: tracker)
        }
        let port = try await withCheckedThrowingContinuation { (ready: CheckedContinuation<UInt16, any Error>) in
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready: listener.stateUpdateHandler = nil; guard let p = listener.port?.rawValue else { listener.cancel(); ready.resume(throwing: ShieldedWalletProblem.tunnel); return }; ready.resume(returning: p)
                case .failed, .waiting, .cancelled: listener.stateUpdateHandler = nil; listener.cancel(); ready.resume(throwing: ShieldedWalletProblem.tunnel)
                default: break
                }
            }
            listener.start(queue: queue)
        }
        return ShieldedWalletTunnel(port: port, transport: transport, listener: listener, tracker: tracker)
    }
    public func stop() { listener.cancel(); tracker.stopAll() }
    public struct ConnectRequest: Equatable, Sendable { public let host: String; public let port: UInt16; public let circuitTag: String? }
    public static func parseConnect(in head: Data, allowedPorts: Set<UInt16> = [443]) -> ConnectRequest? {
        guard let text = String(data: head, encoding: .utf8) else { return nil }
        let lines = text.components(separatedBy: "\r\n"), parts = (lines.first ?? "").components(separatedBy: " ")
        guard parts.count == 3, parts[0] == "CONNECT", parts[2] == "HTTP/1.1", let colon = parts[1].lastIndex(of: ":") else { return nil }
        let host = parts[1][..<colon].lowercased()
        guard let port = UInt16(parts[1][parts[1].index(after: colon)...]), port != 0, allowedPorts.contains(port), !host.isEmpty, host.utf8.count <= 255, !host.contains(where: \.isWhitespace), !host.contains(":") else { return nil }
        let prefix = "proxy-authorization: basic "; var tag: String?
        for line in lines.dropFirst() where line.lowercased().hasPrefix(prefix) {
            if let raw = Data(base64Encoded: String(line.dropFirst(prefix.count)).trimmingCharacters(in: .whitespaces)), let dec = String(data: raw, encoding: .utf8), !dec.isEmpty { tag = String(dec.prefix(96)) }; break
        }
        return ConnectRequest(host: host, port: port, circuitTag: tag)
    }
    public static func isolationCredentials(tag: String?) -> (username: Data, password: Data) {
        var bytes = [UInt8](repeating: 0, count: 16); _ = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        let nonce = bytes.map { String(format: "%02x", $0) }.joined()
        return (Data("sw-\((tag ?? "cloak").prefix(40))-\(nonce.prefix(16))".utf8.prefix(250)), Data(nonce.suffix(16).utf8))
    }
    private static func readHead(of client: NWConnection, buffered: Data, allowing endpoints: Set<ShieldedWalletEndpoint>, allowedPorts: Set<UInt16>, transport: ShieldedWalletTransport, tracker: ConnectionTracker) {
        client.receive(minimumIncompleteLength: 1, maximumLength: headLimit - buffered.count) { content, _, isComplete, error in
            var buf = buffered; if let content { buf.append(content) }
            if let end = buf.range(of: Data("\r\n\r\n".utf8)) {
                guard let parsed = parseConnect(in: Data(buf[..<end.lowerBound]), allowedPorts: allowedPorts), endpoints.contains(ShieldedWalletEndpoint(host: parsed.host, port: parsed.port)) else { replyAndClose(client, status: "403 Forbidden", tracker: tracker); return }
                let early = Data(buf[end.upperBound...])
                switch transport {
                case .tor(let sock): connectViaTorSocks5(client, socketPath: sock, host: parsed.host, port: parsed.port, circuitTag: parsed.circuitTag, early: early, tracker: tracker)
                case .directClearnet: connectDirect(client, to: parsed.host, port: parsed.port, early: early, tracker: tracker)
                }
            } else if error != nil || isComplete || buf.count >= headLimit { replyAndClose(client, status: "403 Forbidden", tracker: tracker) }
            else { readHead(of: client, buffered: buf, allowing: endpoints, allowedPorts: allowedPorts, transport: transport, tracker: tracker) }
        }
    }
    private static func replyAndClose(_ client: NWConnection, status: String, tracker: ConnectionTracker) {
        client.send(content: Data("HTTP/1.1 \(status)\r\nConnection: close\r\n\r\n".utf8), completion: .contentProcessed { _ in tracker.untrack(client); client.cancel() })
    }
    private static func establishAndPump(client: NWConnection, upstream: NWConnection, early: Data, tracker: ConnectionTracker) {
        client.send(content: Data("HTTP/1.1 200 Connection established\r\n\r\n".utf8), isComplete: false, completion: .contentProcessed { err in
            guard err == nil else { close(client, upstream, tracker: tracker); return }
            if !early.isEmpty { upstream.send(content: early, isComplete: false, completion: .contentProcessed { _ in }) }
            pump(from: client, to: upstream, tracker: tracker); pump(from: upstream, to: client, tracker: tracker)
        })
    }
    private static func connectViaTorSocks5(_ client: NWConnection, socketPath: String, host: String, port: UInt16, circuitTag: String?, early: Data, tracker: ConnectionTracker) {
        guard FileManager.default.fileExists(atPath: socketPath) else { replyAndClose(client, status: "502 Bad Gateway", tracker: tracker); return }
        let upstream = NWConnection(to: .unix(path: socketPath), using: .tcp)
        guard tracker.track(upstream) else { failTor(client, upstream, tracker: tracker); return }
        upstream.stateUpdateHandler = { state in switch state { case .ready: upstream.stateUpdateHandler = nil; performSocks5Handshake(client: client, upstream: upstream, host: host, port: port, circuitTag: circuitTag, early: early, tracker: tracker); case .failed, .waiting, .cancelled: failTor(client, upstream, tracker: tracker); default: break } }
        upstream.start(queue: queue)
    }
    private static func performSocks5Handshake(client: NWConnection, upstream: NWConnection, host: String, port: UInt16, circuitTag: String?, early: Data, tracker: ConnectionTracker) {
        upstream.send(content: Data([0x05, 0x01, 0x02]), completion: .contentProcessed { err in
            guard err == nil else { failTor(client, upstream, tracker: tracker); return }
            receiveExact(from: upstream, count: 2) { reply in
                guard reply == Data([0x05, 0x02]) else { failTor(client, upstream, tracker: tracker); return }
                let (user, pass) = isolationCredentials(tag: circuitTag); var auth = Data([0x01, UInt8(user.count)]); auth.append(user); auth.append(UInt8(pass.count)); auth.append(pass)
                upstream.send(content: auth, completion: .contentProcessed { err in
                    guard err == nil else { failTor(client, upstream, tracker: tracker); return }
                    receiveExact(from: upstream, count: 2) { authReply in
                        let hostBytes = Data(host.utf8); guard authReply == Data([0x01, 0x00]), hostBytes.count <= 255 else { failTor(client, upstream, tracker: tracker); return }
                        var req = Data([0x05, 0x01, 0x00, 0x03, UInt8(hostBytes.count)]); req.append(hostBytes); req.append(UInt8((port >> 8) & 0xFF)); req.append(UInt8(port & 0xFF))
                        upstream.send(content: req, completion: .contentProcessed { err in guard err == nil else { failTor(client, upstream, tracker: tracker); return }; readSocks5ConnectReply(client: client, upstream: upstream, early: early, tracker: tracker) })
                    }
                })
            }
        })
    }
    private static func readSocks5ConnectReply(client: NWConnection, upstream: NWConnection, early: Data, tracker: ConnectionTracker) {
        receiveExact(from: upstream, count: 4) { hdr in
            guard let hdr, hdr.count == 4, hdr[0] == 0x05, hdr[1] == 0x00 else { failTor(client, upstream, tracker: tracker); return }
            let drain: @Sendable (Int) -> Void = { n in receiveExact(from: upstream, count: n) { tail in guard tail != nil else { failTor(client, upstream, tracker: tracker); return }; establishAndPump(client: client, upstream: upstream, early: early, tracker: tracker) } }
            switch hdr[3] { case 0x01: drain(6); case 0x04: drain(18); case 0x03: receiveExact(from: upstream, count: 1) { len in guard let b = len?.first else { failTor(client, upstream, tracker: tracker); return }; drain(Int(b) + 2) }; default: failTor(client, upstream, tracker: tracker) }
        }
    }
    private static func failTor(_ client: NWConnection, _ upstream: NWConnection, tracker: ConnectionTracker) { upstream.stateUpdateHandler = nil; tracker.untrack(upstream); upstream.cancel(); replyAndClose(client, status: "502 Bad Gateway", tracker: tracker) }
    private static func receiveExact(from conn: NWConnection, count: Int, accumulated: Data = Data(), completion: @escaping @Sendable (Data?) -> Void) {
        let rem = count - accumulated.count; guard rem > 0 else { completion(accumulated); return }
        conn.receive(minimumIncompleteLength: 1, maximumLength: rem) { data, _, isComplete, error in
            guard error == nil else { completion(nil); return }; var next = accumulated; if let data { next.append(data) }
            if next.count == count { completion(next) } else if isComplete { completion(nil) } else { receiveExact(from: conn, count: count, accumulated: next, completion: completion) }
        }
    }
    private static func connectDirect(_ client: NWConnection, to host: String, port: UInt16, early: Data, tracker: ConnectionTracker) {
        guard let nwPort = NWEndpoint.Port(rawValue: port) else { replyAndClose(client, status: "400 Bad Request", tracker: tracker); return }
        let upstream = NWConnection(host: NWEndpoint.Host(host), port: nwPort, using: .tcp)
        guard tracker.track(upstream) else { failTor(client, upstream, tracker: tracker); return }
        upstream.stateUpdateHandler = { state in switch state { case .ready: upstream.stateUpdateHandler = nil; establishAndPump(client: client, upstream: upstream, early: early, tracker: tracker); case .failed, .waiting, .cancelled: failTor(client, upstream, tracker: tracker); default: break } }
        upstream.start(queue: queue)
    }
    private static func pump(from src: NWConnection, to dst: NWConnection, tracker: ConnectionTracker) {
        src.receive(minimumIncompleteLength: 1, maximumLength: 65536) { content, _, isComplete, error in
            guard error == nil, content != nil || isComplete else { close(src, dst, tracker: tracker); return }
            dst.send(content: content, contentContext: isComplete ? .finalMessage : .defaultMessage, isComplete: isComplete, completion: .contentProcessed { err in if err != nil || isComplete { close(src, dst, tracker: tracker) } else { pump(from: src, to: dst, tracker: tracker) } })
        }
    }
    private static func close(_ first: NWConnection, _ second: NWConnection, tracker: ConnectionTracker) { for c in [first, second] { c.stateUpdateHandler = nil; tracker.untrack(c); c.cancel() } }
}
@MainActor public protocol ShieldedPasteboardBacking: AnyObject { var changeCount: Int { get }; func write(_ text: String, concealed: Bool) -> Int; func clear() }
@MainActor public final class SystemShieldedPasteboard: ShieldedPasteboardBacking {
    private static let transientType = NSPasteboard.PasteboardType("org.nspasteboard.TransientType"), concealedType = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")
    public init() {}; public var changeCount: Int { NSPasteboard.general.changeCount }
    public func write(_ text: String, concealed: Bool) -> Int {
        let pb = NSPasteboard.general; pb.prepareForNewContents(with: .currentHostOnly)
        let item = NSPasteboardItem(); item.setString(text, forType: .string); item.setData(Data(), forType: Self.transientType)
        if concealed { item.setData(Data(), forType: Self.concealedType) }; pb.writeObjects([item]); return pb.changeCount
    }
    public func clear() { NSPasteboard.general.clearContents() }
}
@MainActor public final class ShieldedWalletClipboard {
    public static let shared = ShieldedWalletClipboard()
    private let backing: any ShieldedPasteboardBacking; private let clearDelay: Duration; private var trackedChangeCount: Int?; private var clearTask: Task<Void, Never>?; private var sleepObservers: [any NSObjectProtocol] = []
    public init(backing: any ShieldedPasteboardBacking = SystemShieldedPasteboard(), clearDelay: Duration = .seconds(30), observeSleep: Bool = true) {
        self.backing = backing; self.clearDelay = clearDelay
        if observeSleep {
            for name in [NSWorkspace.willSleepNotification, NSWorkspace.screensDidSleepNotification] {
                sleepObservers.append(NSWorkspace.shared.notificationCenter.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in MainActor.assumeIsolated { self?.clearNowIfOwned() } })
            }
        }
    }
    public func copy(_ text: String, sensitive: Bool = true) {
        clearTask?.cancel(); clearTask = nil
        let count = backing.write(text, concealed: sensitive)
        guard sensitive else { trackedChangeCount = nil; return }
        trackedChangeCount = count; let delay = clearDelay
        clearTask = Task { [weak self] in do { try await Task.sleep(for: delay) } catch { return }; self?.clearNowIfOwned() }
    }
    public func clearNowIfOwned() { clearTask?.cancel(); clearTask = nil; guard let expected = trackedChangeCount else { return }; trackedChangeCount = nil; if backing.changeCount == expected { backing.clear() } }
}
