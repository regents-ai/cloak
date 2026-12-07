#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import AppKit
import Darwin
import Foundation
import Network
import Security

/// A problem Cloak finds itself, said as plainly as the engine's own messages.
public struct ShieldedWalletProblem: Error, Equatable, Sendable {
    public let message: String

    public init(message: String) {
        self.message = message
    }

    public static let stopped = Self(message: "The wallet stopped unexpectedly. Try again.")
    public static let unreadable = Self(message: "The wallet sent an answer Cloak couldn’t read.")
    public static let cannotStart = Self(message: "The wallet couldn’t start.")
    public static let tunnel = Self(message: "Cloak couldn’t open a connection for the wallet. Try again.")
    public static let keychain = Self(message: "Cloak couldn’t access this Mac’s Keychain. Unlock it and try again.")
    public static let walletSaved = Self(message: "A wallet is already saved on this Mac.")
    public static let noWallet = Self(message: "No wallet is saved on this Mac.")
    public static let folder = Self(message: "Cloak couldn’t open the wallet’s folder.")
    public static let cleanup = Self(message: "Cloak couldn’t delete the wallet’s saved balances. Try again.")
    public static let noPhrase = Self(message: "This wallet was added with a viewing key, so it has no recovery phrase.")
    public static let noTestChain = Self(message: "Start the test chain first.")
    public static let testChainUnreadable = Self(message: "Cloak couldn’t read the test chain’s details.")
    public static let testChainStart = Self(message: "The test chain couldn’t start.")
    public static let testChainStopped = Self(message: "The test chain stopped.")
    public static let offline = Self(message: "Local only blocks all network access. Saved balances stay available offline.")
    public static let torUnavailable = Self(message: "Cloak’s bundled Tor binary couldn’t be started. Refusing clearnet fallback.")
    public static let torBootstrapFailed = Self(message: "Tor couldn’t bootstrap a circuit in time. Refusing clearnet fallback.")
    public static let directDisallowed = Self(message: "Anon only requires Tor for every Shielded Wallet connection.")
    public static let authenticationCancelled = Self(message: "Touch ID or password confirmation was cancelled.")
    public static let invalidChecksum = Self(message: "That Ethereum address has an invalid EIP-55 checksum. Check the capitalization.")
}

// MARK: - Transport Policy

/// Pure transport policy for Shielded Wallet across Cloak's security profiles.
public enum ShieldedWalletTransportDecision: Equatable, Sendable {
    /// `Local only`: all network access is blocked; saved balances stay readable offline.
    case offline
    /// Default on `All modes` and mandatory/locked on `Anon only`: Tor SOCKS5 with
    /// remote DNS and per-operation `IsolateSOCKSAuth`. Never falls back to clearnet.
    case torRequired
    /// Explicit degraded opt-in on `All modes` only.
    case directClearnetOptIn
}

public enum ShieldedWalletTransportPolicy {
    public static func decide(
        profile: SecurityProfile,
        allowDirectWithoutTor: Bool
    ) -> ShieldedWalletTransportDecision {
        switch profile {
        case .localOnly:
            .offline
        case .anonCloud:
            // Anon only locks Tor ON regardless of any stored clearnet toggle.
            .torRequired
        case .privateCloud:
            allowDirectWithoutTor ? .directClearnetOptIn : .torRequired
        }
    }
}

// MARK: - Strict EIP-55 Checksum Validator (Pure-Swift Keccak-256)

/// Strict EIP-55 Ethereum address validator using pure-Swift Keccak-256
/// (original Ethereum `0x01` domain padding, not NIST SHA3-256).
public enum ShieldedEIP55 {
    public enum Validation: Equatable, Sendable {
        case valid(checksummed: String)
        case invalidChecksum(expected: String)
        case invalidFormat
    }

    public static func validate(_ raw: String) -> Validation {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("0x") || trimmed.hasPrefix("0X") else { return .invalidFormat }
        let body = String(trimmed.dropFirst(2))
        guard body.count == 40, body.utf8.allSatisfy(isASCIIHex) else { return .invalidFormat }
        let expected = checksummed(hexBody: body.lowercased())
        let hasLower = body.contains { ("a"..."f").contains($0) }
        let hasUpper = body.contains { ("A"..."F").contains($0) }
        // All-lowercase and all-uppercase carry no checksum; mixed-case must match EIP-55 strictly.
        if hasLower && hasUpper && trimmed != expected {
            return .invalidChecksum(expected: expected)
        }
        return .valid(checksummed: expected)
    }

    public static func checksummed(hexBody lowerHex: String) -> String {
        let digest = keccak256(Data(lowerHex.utf8))
        var out = "0x"
        out.reserveCapacity(42)
        for (index, scalar) in lowerHex.utf8.enumerated() {
            let nibble = (digest[index / 2] >> (index.isMultiple(of: 2) ? 4 : 0)) & 0x0F
            if scalar >= 97 && scalar <= 102 && nibble >= 8 {
                out.append(Character(UnicodeScalar(scalar - 32)))
            } else {
                out.append(Character(UnicodeScalar(scalar)))
            }
        }
        return out
    }

    private static func isASCIIHex(_ byte: UInt8) -> Bool {
        (48...57).contains(byte) || (65...70).contains(byte) || (97...102).contains(byte)
    }

    /// Standard Ethereum Keccak-256 (rate = 136 bytes, 24 rounds, padding 0x01..0x80).
    public static func keccak256(_ input: Data) -> [UInt8] {
        let rate = 136
        var state = [UInt64](repeating: 0, count: 25)
        var bytes = [UInt8](input)
        bytes.append(0x01)
        while bytes.count % rate != 0 {
            bytes.append(0x00)
        }
        bytes[bytes.count - 1] |= 0x80

        var offset = 0
        while offset < bytes.count {
            for lane in 0..<(rate / 8) {
                var word: UInt64 = 0
                let base = offset + lane * 8
                for b in 0..<8 {
                    word |= UInt64(bytes[base + b]) << UInt64(b * 8)
                }
                state[lane] ^= word
            }
            keccakF1600(&state)
            offset += rate
        }

        var output = [UInt8](repeating: 0, count: 32)
        for lane in 0..<4 {
            let word = state[lane]
            for b in 0..<8 {
                output[lane * 8 + b] = UInt8(truncatingIfNeeded: word >> UInt64(b * 8))
            }
        }
        return output
    }

    private static func keccakF1600(_ st: inout [UInt64]) {
        let rc: [UInt64] = [
            0x0000000000000001, 0x0000000000008082, 0x800000000000808A, 0x8000000080008000,
            0x000000000000808B, 0x0000000080000001, 0x8000000080008081, 0x8000000000008009,
            0x000000000000008A, 0x0000000000000088, 0x0000000080008009, 0x000000008000000A,
            0x000000008000808B, 0x800000000000008B, 0x8000000000008089, 0x8000000000008003,
            0x8000000000008002, 0x8000000000000080, 0x000000000000800A, 0x800000008000000A,
            0x8000000080008081, 0x8000000000008080, 0x0000000080000001, 0x8000000080008008,
        ]
        let rotc: [UInt64] = [
            1, 3, 6, 10, 15, 21, 28, 36, 45, 55, 2, 14,
            27, 41, 56, 8, 25, 43, 62, 18, 39, 61, 20, 44,
        ]
        let piln: [Int] = [
            10, 7, 11, 17, 18, 3, 5, 16, 8, 21, 24, 4,
            15, 23, 19, 13, 12, 2, 20, 14, 22, 9, 6, 1,
        ]

        var bc = [UInt64](repeating: 0, count: 5)
        for round in 0..<24 {
            for i in 0..<5 {
                bc[i] = st[i] ^ st[i + 5] ^ st[i + 10] ^ st[i + 15] ^ st[i + 20]
            }
            for i in 0..<5 {
                let t = bc[(i + 4) % 5] ^ rotl(bc[(i + 1) % 5], by: 1)
                for j in stride(from: 0, to: 25, by: 5) {
                    st[j + i] ^= t
                }
            }
            var t = st[1]
            for i in 0..<24 {
                let j = piln[i]
                bc[0] = st[j]
                st[j] = rotl(t, by: rotc[i])
                t = bc[0]
            }
            for j in stride(from: 0, to: 25, by: 5) {
                for i in 0..<5 { bc[i] = st[j + i] }
                for i in 0..<5 {
                    st[j + i] ^= (~bc[(i + 1) % 5]) & bc[(i + 2) % 5]
                }
            }
            st[0] ^= rc[round]
        }
    }

    @inline(__always)
    private static func rotl(_ x: UInt64, by n: UInt64) -> UInt64 {
        (x << n) | (x >> (64 - n))
    }
}

// MARK: - Tor-Routed Allowlisted CONNECT Tunnel

/// How `ShieldedWalletTunnel` routes allowlisted HTTPS connections from the
/// sandboxed `cloak-wallet` engine.
public enum ShieldedWalletTransport: Sendable, Equatable {
    /// Default & required under `Anon only`: routes every `CONNECT host:443`
    /// through Tor's Unix-domain SOCKS5 socket with `ATYP = 0x03` (remote Tor
    /// DNS resolution — zero local DNS leak) and fresh random `IsolateSOCKSAuth`
    /// credentials per connection/operation. Fails closed with `502 Bad Gateway`
    /// if Tor is unreachable; never falls back to clearnet.
    case tor(socketPath: String)
    /// Explicit degraded opt-in under `All modes` only: direct TCP clearnet.
    case directClearnet
}

/// The engine's one way out. Its sandbox denies every network but this
/// loopback port (plus the local test chain when selected), so each HTTPS
/// connection asks the tunnel with `CONNECT host:443`, and only allowlisted
/// hosts get through. Bytes pass untouched: TLS runs end-to-end between the
/// engine (with TLS session resumption disabled) and the destination host.
public final class ShieldedWalletTunnel: Sendable {
    public let port: UInt16
    public let transport: ShieldedWalletTransport
    private let listener: NWListener

    private static let queue = DispatchQueue(label: "sh.regents.cloak.shielded-wallet.tunnel")
    private static let headLimit = 8192

    private init(port: UInt16, transport: ShieldedWalletTransport, listener: NWListener) {
        self.port = port
        self.transport = transport
        self.listener = listener
    }

    public static func start(
        allowing hosts: Set<String>,
        transport: ShieldedWalletTransport
    ) async throws -> ShieldedWalletTunnel {
        let normalizedHosts = Set(hosts.map { $0.lowercased() })
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        let listener: NWListener
        do { listener = try NWListener(using: parameters) } catch { throw ShieldedWalletProblem.tunnel }
        listener.newConnectionHandler = { client in
            client.start(queue: queue)
            readHead(of: client, buffered: Data(), allowing: normalizedHosts, transport: transport)
        }
        let port = try await withCheckedThrowingContinuation { (ready: CheckedContinuation<UInt16, any Error>) in
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    listener.stateUpdateHandler = nil
                    guard let port = listener.port?.rawValue else {
                        listener.cancel()
                        ready.resume(throwing: ShieldedWalletProblem.tunnel)
                        return
                    }
                    ready.resume(returning: port)
                case .failed, .waiting, .cancelled:
                    listener.stateUpdateHandler = nil
                    listener.cancel()
                    ready.resume(throwing: ShieldedWalletProblem.tunnel)
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }
        return ShieldedWalletTunnel(port: port, transport: transport, listener: listener)
    }

    public func stop() {
        listener.cancel()
    }

    public struct ConnectRequest: Equatable, Sendable {
        public let host: String
        public let port: UInt16
        public let circuitTag: String?
    }

    public static func parseConnect(in head: Data) -> ConnectRequest? {
        guard let text = String(data: head, encoding: .utf8) else { return nil }
        let lines = text.components(separatedBy: "\r\n")
        guard let first = lines.first else { return nil }
        let parts = first.components(separatedBy: " ")
        guard parts.count == 3, parts[0] == "CONNECT", parts[2] == "HTTP/1.1", parts[1].hasSuffix(":443") else {
            return nil
        }
        let host = parts[1].dropLast(4).lowercased()
        guard !host.isEmpty, host.utf8.count <= 255, !host.contains(where: { $0.isWhitespace }) else { return nil }

        var circuitTag: String?
        for line in lines.dropFirst() {
            let lower = line.lowercased()
            if lower.hasPrefix("proxy-authorization: basic ") {
                let encoded = String(line.dropFirst("proxy-authorization: basic ".count))
                    .trimmingCharacters(in: .whitespaces)
                if let raw = Data(base64Encoded: encoded),
                   let decoded = String(data: raw, encoding: .utf8),
                   !decoded.isEmpty
                {
                    circuitTag = String(decoded.prefix(96))
                }
                break
            }
        }
        return ConnectRequest(host: host, port: 443, circuitTag: circuitTag)
    }

    public static func isolationCredentials(tag: String?) -> (username: Data, password: Data) {
        var bytes = [UInt8](repeating: 0, count: 16)
        _ = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        let nonce = bytes.map { String(format: "%02x", $0) }.joined()
        let prefix = (tag ?? "cloak").prefix(40)
        let user = Data("sw-\(prefix)-\(nonce.prefix(16))".utf8.prefix(250))
        let pass = Data(nonce.suffix(16).utf8)
        return (user, pass)
    }

    private static func readHead(
        of client: NWConnection,
        buffered: Data,
        allowing hosts: Set<String>,
        transport: ShieldedWalletTransport
    ) {
        client.receive(minimumIncompleteLength: 1, maximumLength: headLimit - buffered.count) { content, _, isComplete, error in
            var buffered = buffered
            if let content { buffered.append(content) }
            if let end = buffered.range(of: Data("\r\n\r\n".utf8)) {
                let head = Data(buffered[..<end.lowerBound])
                guard let parsed = parseConnect(in: head), hosts.contains(parsed.host) else {
                    replyAndClose(client, status: "403 Forbidden")
                    return
                }
                let early = Data(buffered[end.upperBound...])
                switch transport {
                case .tor(let socketPath):
                    connectViaTorSocks5(
                        client,
                        socketPath: socketPath,
                        host: parsed.host,
                        port: parsed.port,
                        circuitTag: parsed.circuitTag,
                        early: early)
                case .directClearnet:
                    connectDirect(client, to: parsed.host, port: parsed.port, early: early)
                }
            } else if error != nil || isComplete || buffered.count >= headLimit {
                replyAndClose(client, status: "403 Forbidden")
            } else {
                readHead(of: client, buffered: buffered, allowing: hosts, transport: transport)
            }
        }
    }

    private static func replyAndClose(_ client: NWConnection, status: String) {
        let response = Data("HTTP/1.1 \(status)\r\nConnection: close\r\n\r\n".utf8)
        client.send(content: response, completion: .contentProcessed { _ in client.cancel() })
    }

    private static func connectViaTorSocks5(
        _ client: NWConnection,
        socketPath: String,
        host: String,
        port: UInt16,
        circuitTag: String?,
        early: Data
    ) {
        guard FileManager.default.fileExists(atPath: socketPath) else {
            replyAndClose(client, status: "502 Bad Gateway")
            return
        }
        let upstream = NWConnection(to: .unix(path: socketPath), using: .tcp)
        upstream.stateUpdateHandler = { state in
            switch state {
            case .ready:
                upstream.stateUpdateHandler = nil
                performSocks5Handshake(
                    client: client,
                    upstream: upstream,
                    host: host,
                    port: port,
                    circuitTag: circuitTag,
                    early: early)
            case .failed, .waiting, .cancelled:
                upstream.stateUpdateHandler = nil
                upstream.cancel()
                replyAndClose(client, status: "502 Bad Gateway")
            default:
                break
            }
        }
        upstream.start(queue: queue)
    }

    private static func performSocks5Handshake(
        client: NWConnection,
        upstream: NWConnection,
        host: String,
        port: UInt16,
        circuitTag: String?,
        early: Data
    ) {
        let greeting = Data([0x05, 0x01, 0x02])
        upstream.send(content: greeting, completion: .contentProcessed { error in
            guard error == nil else {
                failTor(client, upstream)
                return
            }
            receiveExact(from: upstream, count: 2) { reply in
                guard let reply, reply.count == 2, reply[0] == 0x05, reply[1] == 0x02 else {
                    failTor(client, upstream)
                    return
                }
                let (username, password) = isolationCredentials(tag: circuitTag)
                var auth = Data([0x01, UInt8(username.count)])
                auth.append(username)
                auth.append(UInt8(password.count))
                auth.append(password)
                upstream.send(content: auth, completion: .contentProcessed { error in
                    guard error == nil else {
                        failTor(client, upstream)
                        return
                    }
                    receiveExact(from: upstream, count: 2) { authReply in
                        guard let authReply, authReply.count == 2, authReply[0] == 0x01, authReply[1] == 0x00 else {
                            failTor(client, upstream)
                            return
                        }
                        let hostBytes = Data(host.utf8)
                        guard hostBytes.count <= 255 else {
                            failTor(client, upstream)
                            return
                        }
                        var connectReq = Data([0x05, 0x01, 0x00, 0x03, UInt8(hostBytes.count)])
                        connectReq.append(hostBytes)
                        connectReq.append(UInt8((port >> 8) & 0xFF))
                        connectReq.append(UInt8(port & 0xFF))
                        upstream.send(content: connectReq, completion: .contentProcessed { error in
                            guard error == nil else {
                                failTor(client, upstream)
                                return
                            }
                            readSocks5ConnectReply(client: client, upstream: upstream, early: early)
                        })
                    }
                })
            }
        })
    }

    private static func readSocks5ConnectReply(
        client: NWConnection,
        upstream: NWConnection,
        early: Data
    ) {
        receiveExact(from: upstream, count: 4) { header in
            guard let header, header.count == 4, header[0] == 0x05, header[1] == 0x00 else {
                failTor(client, upstream)
                return
            }
            let atyp = header[3]
            let finishConnect: @Sendable () -> Void = {
                let established = Data("HTTP/1.1 200 Connection established\r\n\r\n".utf8)
                client.send(content: established, isComplete: false, completion: .contentProcessed { error in
                    guard error == nil else {
                        close(client, upstream)
                        return
                    }
                    if !early.isEmpty {
                        upstream.send(content: early, isComplete: false, completion: .contentProcessed { _ in })
                    }
                    pump(from: client, to: upstream)
                    pump(from: upstream, to: client)
                })
            }
            switch atyp {
            case 0x01:
                receiveExact(from: upstream, count: 6) { tail in
                    guard tail != nil else { failTor(client, upstream); return }
                    finishConnect()
                }
            case 0x04:
                receiveExact(from: upstream, count: 18) { tail in
                    guard tail != nil else { failTor(client, upstream); return }
                    finishConnect()
                }
            case 0x03:
                receiveExact(from: upstream, count: 1) { lenData in
                    guard let lenByte = lenData?.first else { failTor(client, upstream); return }
                    receiveExact(from: upstream, count: Int(lenByte) + 2) { tail in
                        guard tail != nil else { failTor(client, upstream); return }
                        finishConnect()
                    }
                }
            default:
                failTor(client, upstream)
            }
        }
    }

    private static func failTor(_ client: NWConnection, _ upstream: NWConnection) {
        upstream.stateUpdateHandler = nil
        upstream.cancel()
        replyAndClose(client, status: "502 Bad Gateway")
    }

    private static func receiveExact(
        from connection: NWConnection,
        count: Int,
        accumulated: Data = Data(),
        completion: @escaping @Sendable (Data?) -> Void
    ) {
        let remaining = count - accumulated.count
        guard remaining > 0 else {
            completion(accumulated)
            return
        }
        connection.receive(minimumIncompleteLength: 1, maximumLength: remaining) { data, _, isComplete, error in
            guard error == nil else {
                completion(nil)
                return
            }
            var next = accumulated
            if let data { next.append(data) }
            if next.count == count {
                completion(next)
            } else if isComplete {
                completion(nil)
            } else {
                receiveExact(from: connection, count: count, accumulated: next, completion: completion)
            }
        }
    }

    private static func connectDirect(
        _ client: NWConnection,
        to host: String,
        port: UInt16,
        early: Data
    ) {
        guard let nwPort = NWEndpoint.Port(rawValue: port) else {
            replyAndClose(client, status: "400 Bad Request")
            return
        }
        let upstream = NWConnection(host: NWEndpoint.Host(host), port: nwPort, using: .tcp)
        upstream.stateUpdateHandler = { state in
            switch state {
            case .ready:
                upstream.stateUpdateHandler = nil
                let established = Data("HTTP/1.1 200 Connection established\r\n\r\n".utf8)
                client.send(content: established, isComplete: false, completion: .contentProcessed { error in
                    guard error == nil else {
                        close(client, upstream)
                        return
                    }
                    if !early.isEmpty {
                        upstream.send(content: early, isComplete: false, completion: .contentProcessed { _ in })
                    }
                    pump(from: client, to: upstream)
                    pump(from: upstream, to: client)
                })
            case .failed, .waiting, .cancelled:
                failTor(client, upstream)
            default:
                break
            }
        }
        upstream.start(queue: queue)
    }

    private static func pump(from source: NWConnection, to destination: NWConnection) {
        source.receive(minimumIncompleteLength: 1, maximumLength: 65536) { content, _, isComplete, error in
            guard error == nil, content != nil || isComplete else {
                close(source, destination)
                return
            }
            destination.send(
                content: content, contentContext: isComplete ? .finalMessage : .defaultMessage, isComplete: isComplete,
                completion: .contentProcessed { error in
                    if error != nil || isComplete {
                        close(source, destination)
                    } else {
                        pump(from: source, to: destination)
                    }
                })
        }
    }

    private static func close(_ first: NWConnection, _ second: NWConnection) {
        for connection in [first, second] {
            connection.stateUpdateHandler = nil
            connection.cancel()
        }
    }
}

// MARK: - 30s Auto-Clearing Shielded Clipboard

@MainActor
public protocol ShieldedPasteboardBacking: AnyObject {
    var changeCount: Int { get }
    func write(_ text: String, concealed: Bool) -> Int
    func clear()
}

@MainActor
public final class SystemShieldedPasteboard: ShieldedPasteboardBacking {
    private static let transientType = NSPasteboard.PasteboardType("org.nspasteboard.TransientType")
    private static let concealedType = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")

    public init() {}

    public var changeCount: Int { NSPasteboard.general.changeCount }

    public func write(_ text: String, concealed: Bool) -> Int {
        let pasteboard = NSPasteboard.general
        // Restrict clipboard contents to this Mac only (blocks Universal Clipboard iCloud/BLE sync).
        pasteboard.prepareForNewContents(with: .currentHostOnly)
        let item = NSPasteboardItem()
        item.setString(text, forType: .string)
        // Always mark shielded copies transient so clipboard history managers do not persist
        // 0zk addresses, ephemeral addresses, tx hashes, or recovery phrases.
        item.setData(Data(), forType: Self.transientType)
        if concealed {
            item.setData(Data(), forType: Self.concealedType)
        }
        pasteboard.writeObjects([item])
        return pasteboard.changeCount
    }

    public func clear() {
        NSPasteboard.general.clearContents()
    }
}

/// Copies shielded-wallet secrets and addresses with a 30-second auto-clear
/// guarded by `NSPasteboard.changeCount` (never wiping an unrelated copy the
/// user made afterwards), plus immediate clearing on wallet close, lock, or
/// macOS sleep (`NSWorkspace.willSleepNotification` / `screensDidSleepNotification`).
@MainActor
public final class ShieldedWalletClipboard {
    public static let shared = ShieldedWalletClipboard()

    private let backing: any ShieldedPasteboardBacking
    private let clearDelay: Duration
    private var trackedChangeCount: Int?
    private var clearTask: Task<Void, Never>?
    private var sleepObservers: [any NSObjectProtocol] = []

    public init(
        backing: any ShieldedPasteboardBacking = SystemShieldedPasteboard(),
        clearDelay: Duration = .seconds(30),
        observeSleep: Bool = true
    ) {
        self.backing = backing
        self.clearDelay = clearDelay
        if observeSleep {
            let center = NSWorkspace.shared.notificationCenter
            for name in [NSWorkspace.willSleepNotification, NSWorkspace.screensDidSleepNotification] {
                let token = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.clearNowIfOwned() }
                }
                sleepObservers.append(token)
            }
        }
    }

    public func copy(_ text: String, sensitive: Bool = true) {
        clearTask?.cancel()
        let count = backing.write(text, concealed: sensitive)
        trackedChangeCount = count
        let delay = clearDelay
        clearTask = Task { [weak self] in
            do {
                try await Task.sleep(for: delay)
            } catch {
                return
            }
            self?.clearNowIfOwned()
        }
    }

    public func clearNowIfOwned() {
        clearTask?.cancel()
        clearTask = nil
        guard let expected = trackedChangeCount else { return }
        trackedChangeCount = nil
        if backing.changeCount == expected {
            backing.clear()
        }
    }
}
#endif
