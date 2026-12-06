import CloakChat
import Darwin
import Foundation
import Testing

@Suite("Shielded Wallet Phase 1 — Tor Tunnel, Clipboard, EIP-55 & Transport Policy")
struct ShieldedWalletPhase1Tests {

    // MARK: - Transport Policy

    @Test("SecurityProfile transport matrix enforces offline Local only, Tor-locked Anon only, and Tor-default All modes")
    func securityProfileTransportPolicyTruthTable() {
        #expect(ShieldedWalletTransportPolicy.decide(profile: .localOnly, allowDirectWithoutTor: false) == .offline)
        #expect(ShieldedWalletTransportPolicy.decide(profile: .localOnly, allowDirectWithoutTor: true) == .offline)
        #expect(ShieldedWalletTransportPolicy.decide(profile: .anonCloud, allowDirectWithoutTor: false) == .torRequired)
        #expect(ShieldedWalletTransportPolicy.decide(profile: .anonCloud, allowDirectWithoutTor: true) == .torRequired)
        #expect(ShieldedWalletTransportPolicy.decide(profile: .privateCloud, allowDirectWithoutTor: false) == .torRequired)
        #expect(ShieldedWalletTransportPolicy.decide(profile: .privateCloud, allowDirectWithoutTor: true) == .directClearnetOptIn)
    }

    // MARK: - EIP-55 Strict Mixed-Case Checksum

    @Test("Pure-Swift Keccak-256 EIP-55 accepts official vectors and rejects single-char mixed-case typos")
    func eip55OfficialVectorsAndStrictMixedCaseRejection() {
        let validVectors = [
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
            "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359",
            "0xdbF03B407c01E7cD3CBea99509d93f8DDDC8C6FB",
            "0xD1220A0cf47c7B9Be7A2E6BA89F429762e7b9aDb",
            "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
        ]
        for addr in validVectors {
            #expect(ShieldedEIP55.validate(addr) == .valid(checksummed: addr))
            #expect(ShieldedEIP55.validate(addr.lowercased()) == .valid(checksummed: addr))
            #expect(ShieldedEIP55.validate("0x" + addr.dropFirst(2).uppercased()) == .valid(checksummed: addr))
        }

        // Flip one letter case in a mixed-case address -> must be rejected as invalidChecksum.
        let typo = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAEd"
        #expect(
            ShieldedEIP55.validate(typo)
                == .invalidChecksum(expected: "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed")
        )

        #expect(ShieldedEIP55.validate("0x12345") == .invalidFormat)
        #expect(ShieldedEIP55.validate("5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed") == .invalidFormat)
        #expect(ShieldedEIP55.validate("0xzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz") == .invalidFormat)
    }

    // MARK: - CONNECT Parser

    @Test("CONNECT parser enforces port 443 and extracts Proxy-Authorization circuit tags")
    func connectHeaderParserRejectsNon443AndExtractsCircuitTag() {
        let auth = Data("broadcast:7".utf8).base64EncodedString()
        let okHead = Data("CONNECT ethereum-rpc.publicnode.com:443 HTTP/1.1\r\nHost: ethereum-rpc.publicnode.com:443\r\nProxy-Authorization: Basic \(auth)\r\n".utf8)
        let parsed = ShieldedWalletTunnel.parseConnect(in: okHead)
        #expect(parsed?.host == "ethereum-rpc.publicnode.com")
        #expect(parsed?.port == 443)
        #expect(parsed?.circuitTag == "broadcast:7")

        let port80 = Data("CONNECT ethereum-rpc.publicnode.com:80 HTTP/1.1\r\n".utf8)
        #expect(ShieldedWalletTunnel.parseConnect(in: port80) == nil)

        let getReq = Data("GET / HTTP/1.1\r\n".utf8)
        #expect(ShieldedWalletTunnel.parseConnect(in: getReq) == nil)
    }

    // MARK: - Tor SOCKS5 Tunnel (ATYP=0x03, IsolateSOCKSAuth, Allowlist 403, Fail-Closed 502)

    @Test("Tor tunnel sends RFC 1928+1929 IsolateSOCKSAuth with unique per-op creds, ATYP=0x03 remote DNS, and relays bytes")
    func torTunnelPerformsSocks5IsolateAuthRemoteDNSAndRelaysBytes() async throws {
        let mock = try MockUnixSocks5Server(rejectAuth: false)
        defer { mock.stop() }

        let tunnel = try await ShieldedWalletTunnel.start(
            allowing: ["ethereum-rpc.publicnode.com"],
            transport: .tor(socketPath: mock.socketPath))
        defer { tunnel.stop() }

        let auth1 = Data("sync:1".utf8).base64EncodedString()
        let resp1 = try sendConnectAndPayload(
            port: tunnel.port,
            request: "CONNECT ethereum-rpc.publicnode.com:443 HTTP/1.1\r\nProxy-Authorization: Basic \(auth1)\r\n\r\n",
            payload: "ping-1")
        #expect(resp1.header.contains("200 Connection established"))
        #expect(resp1.body == "echo:ping-1")

        let auth2 = Data("broadcast:2".utf8).base64EncodedString()
        let resp2 = try sendConnectAndPayload(
            port: tunnel.port,
            request: "CONNECT ethereum-rpc.publicnode.com:443 HTTP/1.1\r\nProxy-Authorization: Basic \(auth2)\r\n\r\n",
            payload: "ping-2")
        #expect(resp2.header.contains("200 Connection established"))
        #expect(resp2.body == "echo:ping-2")

        let records = mock.snapshotRecords()
        #expect(records.count == 2)
        for rec in records {
            #expect(rec.greeting == [0x05, 0x01, 0x02])
            #expect(rec.atyp == 0x03) // DOMAINNAME -> remote Tor DNS
            #expect(rec.host == "ethereum-rpc.publicnode.com")
            #expect(rec.port == 443)
        }
        #expect(records[0].username.contains("sync:1"))
        #expect(records[1].username.contains("broadcast:2"))
        #expect(records[0].username != records[1].username)
        #expect(records[0].password != records[1].password)
    }

    @Test("Tor tunnel rejects non-allowlisted host with 403 Forbidden without dialing Tor")
    func torTunnelBlocksNonAllowlistedHostWith403WithoutTouchingTor() async throws {
        let mock = try MockUnixSocks5Server(rejectAuth: false)
        defer { mock.stop() }

        let tunnel = try await ShieldedWalletTunnel.start(
            allowing: ["ethereum-rpc.publicnode.com"],
            transport: .tor(socketPath: mock.socketPath))
        defer { tunnel.stop() }

        let resp = try sendConnectOnly(
            port: tunnel.port,
            request: "CONNECT evil.example.com:443 HTTP/1.1\r\n\r\n")
        #expect(resp.contains("403 Forbidden"))
        #expect(mock.snapshotRecords().isEmpty)
    }

    @Test("Tor tunnel fails closed with 502 Bad Gateway when Tor socket is missing or rejects auth — zero clearnet fallback")
    func torTunnelFailsClosedWith502WhenTorUnavailable() async throws {
        let missingPath = "/tmp/cloak-sw-missing-tor-\(UUID().uuidString).sock"
        let tunnelMissing = try await ShieldedWalletTunnel.start(
            allowing: ["ethereum-rpc.publicnode.com"],
            transport: .tor(socketPath: missingPath))
        defer { tunnelMissing.stop() }

        let respMissing = try sendConnectOnly(
            port: tunnelMissing.port,
            request: "CONNECT ethereum-rpc.publicnode.com:443 HTTP/1.1\r\n\r\n")
        #expect(respMissing.contains("502 Bad Gateway"))

        let brokenTor = try MockUnixSocks5Server(rejectAuth: true)
        defer { brokenTor.stop() }
        let tunnelBroken = try await ShieldedWalletTunnel.start(
            allowing: ["ethereum-rpc.publicnode.com"],
            transport: .tor(socketPath: brokenTor.socketPath))
        defer { tunnelBroken.stop() }

        let respBroken = try sendConnectOnly(
            port: tunnelBroken.port,
            request: "CONNECT ethereum-rpc.publicnode.com:443 HTTP/1.1\r\n\r\n")
        #expect(respBroken.contains("502 Bad Gateway"))
    }

    // MARK: - 30s Auto-Clearing Shielded Clipboard

    @Test("Clipboard auto-clears secrets after delay, preserves unrelated user copies, and wipes immediately on lock")
    @MainActor
    func clipboardAutoClearAndChangeCountSafety() async throws {
        let backing = MockPasteboardBacking()
        let clipboard = ShieldedWalletClipboard(
            backing: backing,
            clearDelay: .milliseconds(80),
            observeSleep: false)

        // 1. Secret auto-clears after delay when changeCount is unchanged.
        clipboard.copy("abandon ability able about above absent absorb abstract absurd abuse access accident", sensitive: true)
        #expect(backing.lastConcealed == true)
        #expect(backing.currentText != nil)
        let deadline = ContinuousClock.now + .seconds(2)
        while backing.currentText != nil, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        #expect(backing.currentText == nil)
        #expect(backing.clearCalls == 1)

        // 2. Unrelated user copy bumps changeCount -> timer must NOT wipe user's copy.
        clipboard.copy("0zk1qtestaddress", sensitive: false)
        #expect(backing.lastConcealed == false)
        backing.simulateExternalUserCopy("user-unrelated-clipboard")
        try await Task.sleep(for: .milliseconds(250))
        #expect(backing.currentText == "user-unrelated-clipboard")
        #expect(backing.clearCalls == 1)

        // 3. Immediate wipe on close/lock/sleep clears Cloak-owned clipboard immediately.
        clipboard.copy("secret-phrase", sensitive: true)
        #expect(backing.currentText == "secret-phrase")
        clipboard.clearNowIfOwned()
        #expect(backing.currentText == nil)
        #expect(backing.clearCalls == 2)
    }
}

// MARK: - Test Doubles

@MainActor
private final class MockPasteboardBacking: ShieldedPasteboardBacking {
    private(set) var changeCount: Int = 0
    private(set) var currentText: String?
    private(set) var lastConcealed: Bool = false
    private(set) var clearCalls: Int = 0

    func write(_ text: String, concealed: Bool) -> Int {
        changeCount += 1
        currentText = text
        lastConcealed = concealed
        return changeCount
    }

    func simulateExternalUserCopy(_ text: String) {
        changeCount += 1
        currentText = text
    }

    func clear() {
        changeCount += 1
        currentText = nil
        clearCalls += 1
    }
}

private struct Socks5Record: Sendable {
    let greeting: [UInt8]
    let username: String
    let password: String
    let atyp: UInt8
    let host: String
    let port: UInt16
}

/// Minimal POSIX AF_UNIX SOCKS5 server validating RFC 1928 + RFC 1929 handshakes
/// and echoing application payloads back to prove end-to-end tunnel relay.
private final class MockUnixSocks5Server: @unchecked Sendable {
    let socketPath: String
    private let listenFD: Int32
    private let rejectAuth: Bool
    private let lock = NSLock()
    private var records: [Socks5Record] = []
    private var stopped = false

    init(rejectAuth: Bool) throws {
        self.rejectAuth = rejectAuth
        self.socketPath = "/tmp/csw-\(UUID().uuidString.prefix(12)).sock"
        _ = unlink(socketPath)

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.EIO) }
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketPath.utf8)
        withUnsafeMutableBytes(of: &addr.sun_path) { raw in
            for (i, b) in pathBytes.enumerated() where i < raw.count - 1 {
                raw[i] = b
            }
        }
        let bindRes = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bindRes == 0, Darwin.listen(fd, 16) == 0 else {
            Darwin.close(fd)
            throw POSIXError(.EADDRINUSE)
        }
        self.listenFD = fd

        Thread { [weak self] in
            self?.acceptLoop()
        }.start()
    }

    func snapshotRecords() -> [Socks5Record] {
        lock.lock()
        defer { lock.unlock() }
        return records
    }

    func stop() {
        lock.lock()
        stopped = true
        lock.unlock()
        Darwin.shutdown(listenFD, SHUT_RDWR)
        Darwin.close(listenFD)
        _ = unlink(socketPath)
    }

    private func acceptLoop() {
        while true {
            let clientFD = Darwin.accept(listenFD, nil, nil)
            if clientFD < 0 { break }
            handleClient(clientFD)
            Darwin.close(clientFD)
        }
    }

    private func handleClient(_ fd: Int32) {
        guard let greeting = readExact(fd, count: 3) else { return }
        writeAll(fd, [0x05, 0x02])

        guard let authHead = readExact(fd, count: 2), authHead[0] == 0x01 else { return }
        guard let userBytes = readExact(fd, count: Int(authHead[1])) else { return }
        guard let passLen = readExact(fd, count: 1) else { return }
        guard let passBytes = readExact(fd, count: Int(passLen[0])) else { return }

        if rejectAuth {
            writeAll(fd, [0x01, 0xFF])
            return
        }
        writeAll(fd, [0x01, 0x00])

        guard let reqHead = readExact(fd, count: 4) else { return }
        let atyp = reqHead[3]
        guard atyp == 0x03, let hostLen = readExact(fd, count: 1) else { return }
        guard let hostBytes = readExact(fd, count: Int(hostLen[0])),
              let portBytes = readExact(fd, count: 2)
        else { return }
        let port = (UInt16(portBytes[0]) << 8) | UInt16(portBytes[1])

        let rec = Socks5Record(
            greeting: greeting,
            username: String(decoding: userBytes, as: UTF8.self),
            password: String(decoding: passBytes, as: UTF8.self),
            atyp: atyp,
            host: String(decoding: hostBytes, as: UTF8.self),
            port: port)
        lock.lock()
        records.append(rec)
        lock.unlock()

        // Reply success with bound 0.0.0.0:0.
        writeAll(fd, [0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])

        // Echo one chunk to verify bidirectional relay.
        var buf = [UInt8](repeating: 0, count: 1024)
        let n = Darwin.read(fd, &buf, buf.count)
        if n > 0 {
            let reply = Array("echo:".utf8) + buf[0..<n]
            writeAll(fd, reply)
        }
    }

    private func readExact(_ fd: Int32, count: Int) -> [UInt8]? {
        var out = [UInt8](repeating: 0, count: count)
        var offset = 0
        while offset < count {
            let n = out.withUnsafeMutableBytes { ptr in
                Darwin.read(fd, ptr.baseAddress!.advanced(by: offset), count - offset)
            }
            if n <= 0 { return nil }
            offset += n
        }
        return out
    }

    private func writeAll(_ fd: Int32, _ bytes: [UInt8]) {
        var offset = 0
        while offset < bytes.count {
            let n = bytes.withUnsafeBytes { ptr in
                Darwin.write(fd, ptr.baseAddress!.advanced(by: offset), bytes.count - offset)
            }
            if n <= 0 { break }
            offset += n
        }
    }
}

private func connectLoopback(port: UInt16) throws -> Int32 {
    let fd = socket(AF_INET, SOCK_STREAM, 0)
    guard fd >= 0 else { throw POSIXError(.EIO) }
    var tv = timeval(tv_sec: 5, tv_usec: 0)
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
    var addr = sockaddr_in()
    addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    addr.sin_family = sa_family_t(AF_INET)
    addr.sin_port = port.bigEndian
    addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
    let rc = withUnsafePointer(to: &addr) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
            Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
        }
    }
    guard rc == 0 else {
        Darwin.close(fd)
        throw POSIXError(.ECONNREFUSED)
    }
    return fd
}

private func sendConnectOnly(port: UInt16, request: String) throws -> String {
    let fd = try connectLoopback(port: port)
    defer { Darwin.close(fd) }
    let reqBytes = Array(request.utf8)
    _ = reqBytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!, reqBytes.count) }
    var buf = [UInt8](repeating: 0, count: 1024)
    let n = Darwin.read(fd, &buf, buf.count)
    guard n > 0 else { return "" }
    return String(decoding: buf[0..<n], as: UTF8.self)
}

private func sendConnectAndPayload(
    port: UInt16,
    request: String,
    payload: String
) throws -> (header: String, body: String) {
    let fd = try connectLoopback(port: port)
    defer { Darwin.close(fd) }
    let reqBytes = Array(request.utf8)
    _ = reqBytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!, reqBytes.count) }
    var headBuf = Data()
    var byte = [UInt8](repeating: 0, count: 1)
    let sep = Data("\r\n\r\n".utf8)
    while headBuf.range(of: sep) == nil {
        let n = Darwin.read(fd, &byte, 1)
        if n <= 0 { break }
        headBuf.append(byte[0])
    }
    let header = String(decoding: headBuf, as: UTF8.self)
    let payloadBytes = Array(payload.utf8)
    _ = payloadBytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!, payloadBytes.count) }
    var bodyBuf = [UInt8](repeating: 0, count: 1024)
    let n = Darwin.read(fd, &bodyBuf, bodyBuf.count)
    let body = n > 0 ? String(decoding: bodyBuf[0..<n], as: UTF8.self) : ""
    return (header, body)
}
