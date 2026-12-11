import CloakChat
import CloakControl
@testable import CloakSupervisor
import CryptoKit
import Darwin
import Foundation
import os
import Testing
@Suite("Zcash Private Funds — Tunnel :9067, Vault Isolation, Mock IPC & Tor RuntimePack", .serialized)
struct ZcashWalletTests {
    @Test("ShieldedWalletTunnel allows explicit :443 and :9067 endpoints and blocks unlisted ports/hosts with 403")
    func tunnelAllows443And9067AndBlocksUnlisted() async throws {
        #expect(ShieldedWalletTunnel.parseConnect(in: Data("CONNECT lwd.testnet.example:9067 HTTP/1.1\r\n".utf8), allowedPorts: [443, 9067])?.port == 9067)
        #expect(ShieldedWalletTunnel.parseConnect(in: Data("CONNECT lwd.testnet.example:80 HTTP/1.1\r\n".utf8), allowedPorts: [443, 9067]) == nil)
        #expect(ShieldedWalletEndpoint.validatedTLSPort(443) && ShieldedWalletEndpoint.validatedTLSPort(9067) && ShieldedWalletEndpoint.validatedTLSPort(8443))
        #expect(!ShieldedWalletEndpoint.validatedTLSPort(80) && !ShieldedWalletEndpoint.validatedTLSPort(22) && !ShieldedWalletEndpoint.validatedTLSPort(0))
        let mock = try MockUnixSocks5(); defer { mock.stop() }
        let tunnel = try await ShieldedWalletTunnel.start(allowingEndpoints: [ShieldedWalletEndpoint(host: "testnet.zec.rocks", port: 443), ShieldedWalletEndpoint(host: "lwd.testnet.example", port: 9067)], transport: .tor(socketPath: mock.socketPath)); defer { tunnel.stop() }
        for bad in ["CONNECT testnet.zec.rocks:9067 HTTP/1.1\r\n\r\n", "CONNECT lwd.testnet.example:443 HTTP/1.1\r\n\r\n", "CONNECT evil.example:9067 HTTP/1.1\r\n\r\n", "CONNECT testnet.zec.rocks:80 HTTP/1.1\r\n\r\n"] {
            #expect(try sendConnect(port: tunnel.port, req: bad).contains("403 Forbidden"))
        }
        #expect(mock.ports.isEmpty)
        #expect(try sendConnect(port: tunnel.port, req: "CONNECT testnet.zec.rocks:443 HTTP/1.1\r\n\r\n").contains("200 Connection established"))
        #expect(try sendConnect(port: tunnel.port, req: "CONNECT lwd.testnet.example:9067 HTTP/1.1\r\n\r\n").contains("200 Connection established"))
        #expect(mock.ports == [443, 9067])
    }
    @Test("ZcashWalletVault isolates Keychain namespace from EVM, enforces 24-word seed, separate 32-byte DB key, and Mainnet gate")
    func vaultIsolationAndConstraints() throws {
        let backing = InMemoryZcashKeychain(), vault = ZcashWalletVault(supportDirectory: URL(filePath: "/tmp/cloak-zcash-test-profile"), backing: backing)
        let testSvc = vault.serviceName(for: .testnet)
        #expect(testSvc.contains("sh.regents.cloak.zcash-wallet.testnet") && !testSvc.contains("sh.regents.cloak.shielded-wallet"))
        let twelve = "abandon ability able about above absent absorb abstract absurd abuse access accident"
        let twentyFour = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art"
        let meta = ZcashRecoveryMetadata(network: .testnet, useQsk: true, birthdayHeight: 2_800_000)
        #expect(throws: ZcashWalletError.requires24WordSeed) { _ = try ZcashSeedRecord.normalized(phrase: twelve, metadata: meta) }
        #expect(throws: ZcashWalletError.unsupportedPassphrase) { _ = try ZcashSeedRecord.normalized(phrase: twentyFour, metadata: meta, passphrase: "secret") }
        let record = try ZcashSeedRecord.normalized(phrase: twentyFour, metadata: meta)
        let mainRec = try ZcashSeedRecord.normalized(phrase: twentyFour, metadata: ZcashRecoveryMetadata(network: .mainnet, useQsk: true, birthdayHeight: 2_800_000))
        #expect(!ZcashNetwork.isMainnetEnabled)
        #expect(throws: ZcashWalletError.mainnetDisabled) { try vault.saveNewWallet(record: mainRec, network: .mainnet) }
        #expect(try !vault.exists(network: .testnet))
        try vault.saveNewWallet(record: record, network: .testnet)
        #expect(try vault.exists(network: .testnet))
        #expect(throws: ZcashWalletError.alreadySaved) { try vault.saveNewWallet(record: record, network: .testnet) }
        #expect(try vault.readSeed(network: .testnet) == record && vault.readDBKeyHex(network: .testnet)?.count == 64 && backing.itemCount(forService: testSvc) == 2)
        try vault.delete(network: .testnet)
        #expect(try !vault.exists(network: .testnet) && vault.readDBKeyHex(network: .testnet) == nil)
    }
    @Test("ZcashZatoshis parses and formats exact integer zatoshis without floating-point drift")
    func integerZatoshiArithmetic() {
        #expect(ZcashZatoshis.parse("1") == 100_000_000 && ZcashZatoshis.parse("0.00000001") == 1 && ZcashZatoshis.parse("12.34567890") == 1_234_567_890)
        #expect(ZcashZatoshis.parse("0.000000001") == nil && ZcashZatoshis.parse("-1.0") == nil)
        #expect(ZcashZatoshis.format(100_000_001) == "1.00000001 ZEC" && ZcashZatoshis.format(50_000_000) == "0.50 ZEC")
        #expect(ZcashZatoshis.format(2_099_999_999_999_999).hasSuffix("99999999 ZEC") && ZcashZatoshis.format(2_099_999_999_999_999).count > 22)
        #expect(ZcashZatoshis.exactTotal(amount: 100, fee: 10_000) == 10_100 && ZcashZatoshis.exactTotal(amount: UInt64.max, fee: 1) == nil)
    }
    @Test("ZcashWalletEngine speaks canonical JSON-RPC, invokes beforeProving hook, and verifies SHA-256 pins")
    func engineMockIPCAndPinVerification() async throws {
        let provingHookCalled = OSAllocatedUnfairLock(initialState: false)
        let mockTransport = MockZcashTransport { reqObj in
            let op = reqObj["op"] as? String ?? "", opId = reqObj["opId"] as? String ?? ""
            #expect(reqObj["schemaVersion"] as? Int == 1 && reqObj["network"] as? String == "testnet")
            let result: Any = switch op {
            case "WalletCapabilities": ["workerVersion": "0.1.0", "protocolVersion": 1, "networks": ["testnet"], "supportsSaplingSpends": false, "sqlcipherEnforced": true]
            case "GetBalances": ["totalZatoshis": 250_000_000, "availableZatoshis": 200_000_000, "pendingZatoshis": 50_000_000, "lockedZatoshis": 0, "syncedHeight": 2_900_000, "chainTipHeight": 2_900_000]
            case "SignAndPersist": ["reviewId": "rev-1", "transactionIds": ["tx-abc"], "durablyPersisted": true]
            default: ["ok": true]
            }
            return try JSONSerialization.data(withJSONObject: ["schemaVersion": 1, "opId": opId, "ok": true, "result": result])
        }
        let engine = ZcashWalletEngine(transport: mockTransport, network: .testnet, walletId: "w-1", sessionGeneration: 3) { provingHookCalled.withLock { $0 = true } }
        let caps = try await engine.capabilities(); #expect(caps.sqlcipherEnforced && caps.networks == ["testnet"])
        let bal = try await engine.getBalances(); #expect(bal.availableZatoshis == 200_000_000 && bal.pendingZatoshis == 50_000_000 && !provingHookCalled.withLock { $0 })
        let signed = try await engine.signAndPersist(reviewId: "rev-1"); #expect(signed.durablyPersisted && signed.transactionIds == ["tx-abc"] && provingHookCalled.withLock { $0 })
        #expect(SandboxedZcashTransport.sandboxPolicy(tunnelPort: nil).contains("(deny network*)") && !SandboxedZcashTransport.sandboxPolicy(tunnelPort: nil).contains("network-outbound") && SandboxedZcashTransport.sandboxPolicy(tunnelPort: 44123).contains("localhost:44123"))
        let tmpBin = FileManager.default.temporaryDirectory.appending(path: "zcash-pin-\(UUID().uuidString)"); defer { try? FileManager.default.removeItem(at: tmpBin) }
        let payload = Data("cloak-zcash-wallet-binary".utf8); try payload.write(to: tmpBin)
        let goodPin = SHA256.hash(data: payload).map { String(format: "%02x", $0) }.joined()
        try SandboxedZcashTransport.verifyBinaryPin(at: tmpBin, expectedSHA256: goodPin)
        #expect(throws: ZcashWalletError.self) { try SandboxedZcashTransport.verifyBinaryPin(at: tmpBin, expectedSHA256: String(repeating: "0", count: 64)) }
    }
    @Test("RuntimePackManager enforces Tor/offline policy for anon_funds_zcash and verifies SHA-256 before install")
    @MainActor func runtimePackManagerTorPolicyForZcash() async throws {
        let socksDict = RuntimePackManager.proxyDictionary(for: .torSocks5(host: "127.0.0.1", port: 9050))
        #expect(socksDict?["SOCKSEnable"] as? Int == 1 && socksDict?["SOCKSPort"] as? Int == 9050 && socksDict?["HTTPEnable"] as? Int == 0)
        #expect(throws: Failure.self) { _ = try RuntimePackManager.makeSession(for: .offline) }
        #expect(throws: Failure.self) { _ = try RuntimePackManager.makeSession(for: .torRequiredUnavailable("Tor not running")) }
        #expect(throws: Failure.self) { _ = try RuntimePackManager.makeSession(for: .torUnixSocket(path: "/tmp/does-not-exist-\(UUID().uuidString).sock")) }
        let root = FileManager.default.temporaryDirectory.appending(path: "zcash-pack-\(UUID().uuidString)"); defer { try? FileManager.default.removeItem(at: root) }
        let bundleDir = root.appending(path: "bundle"), supportDir = root.appending(path: "support"), stage = root.appending(path: "stage")
        for d in [bundleDir, supportDir, stage.appending(path: "anon_funds_zcash")] { try FileManager.default.createDirectory(at: d, withIntermediateDirectories: true) }
        let binBytes = Data("#!/bin/sh\necho zcash\n".utf8); try binBytes.write(to: stage.appending(path: "anon_funds_zcash/cloak-zcash-wallet"))
        let archiveURL = root.appending(path: "zcash.tar.gz"), tar = Process()
        tar.executableURL = URL(filePath: "/usr/bin/tar"); tar.arguments = ["-czf", archiveURL.path, "-C", stage.path, "anon_funds_zcash"]
        try tar.run(); tar.waitUntilExit(); #expect(tar.terminationStatus == 0)
        let archiveData = try Data(contentsOf: archiveURL), sha = { (d: Data) in SHA256.hash(data: d).map { String(format: "%02x", $0) }.joined() }
        let pin = Manifest.Pin(part: .zcashWallet, path: "anon_funds_zcash/cloak-zcash-wallet", sha256: sha(binBytes))
        let pack = Manifest.RuntimePack(id: .zcash, title: "Zcash", summary: "Zcash worker", archiveURL: URL(string: "https://example.invalid/zcash.tar.gz")!, archiveSize: archiveData.count, archiveSHA256: sha(archiveData), parts: [.zcashWallet])
        let manifest = Manifest(release: "0.9.6", build: "test", cloakMemory: 12 << 30, model: "qwen35-9b", answerModels: [Manifest.Model(name: "qwen35-9b", label: "Qwen", engine: .llama, memory: 8 << 30, files: [])], pins: [pin], runtimePacks: [pack])
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let offlineMgr = RuntimePackManager(manifest: manifest, layout: layout, fundsTransportProvider: { _ in .offline })
        do { try await offlineMgr.ensureInstalled(.zcash); Issue.record("Expected offline refusal") } catch { #expect(error.reason == .partMissing) }
        #expect(!FileManager.default.fileExists(atPath: layout.installedRuntimeURL(pin).path))
        ZcashStubProtocol.payload = archiveData
        let stubCfg = URLSessionConfiguration.ephemeral; stubCfg.protocolClasses = [ZcashStubProtocol.self]
        let torMgr = RuntimePackManager(manifest: manifest, layout: layout, session: URLSession(configuration: stubCfg), fundsTransportProvider: { _ in .torSocks5(host: "127.0.0.1", port: 9050) })
        try await torMgr.ensureInstalled(.zcash)
        let installedBytes = try Data(contentsOf: layout.installedRuntimeURL(pin))
        #expect(torMgr.state(for: .zcash).isReady && installedBytes == binBytes)
        #expect((try FileManager.default.attributesOfItem(atPath: layout.installedRuntimeURL(pin).path)[.posixPermissions] as? NSNumber)?.intValue == 0o755)
        try Data("#!/bin/sh\necho tampered\n".utf8).write(to: layout.installedRuntimeURL(pin))
        await torMgr.refreshVerified()
        #expect(!torMgr.state(for: .zcash).isReady)
        if case .stalePin = torMgr.state(for: .zcash) {} else { Issue.record("Expected stalePin for mismatched Zcash binary") }
    }
    @Test("Live macOS sandbox-exec (deny network*) testnet QA against real pinned cloak-zcash-wallet binary")
    func liveSandboxedRealBinaryTestnetQA() async throws {
        let env = ProcessInfo.processInfo.environment
        let staged = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().appending(path: "build/staging/anon_funds_zcash/cloak-zcash-wallet")
        let binURL: URL? = env["CLOAK_ZCASH_WALLET_BIN"].map { URL(filePath: $0) } ?? (FileManager.default.isExecutableFile(atPath: staged.path) ? staged : nil)
        guard let binURL, FileManager.default.isExecutableFile(atPath: binURL.path) else {
            #expect(env["CLOAK_ZCASH_WALLET_BIN"] == nil, "CLOAK_ZCASH_WALLET_BIN was set but binary is missing/unexecutable"); return
        }
        let expectedPin = env["CLOAK_ZCASH_WALLET_SHA256"] ?? "0a83c4651006007f9f94971114389406776bcaebdb5442e2243ac608343fbd07"
        try SandboxedZcashTransport.verifyBinaryPin(at: binURL, expectedSHA256: expectedPin)
        #expect(throws: ZcashWalletError.self) { try SandboxedZcashTransport.verifyBinaryPin(at: binURL, expectedSHA256: String(repeating: "0", count: 64)) }
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-zcash-live-qa-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: dir) }
        let sym = dir.appending(path: "symlink-worker"); try FileManager.default.createSymbolicLink(at: sym, withDestinationURL: binURL)
        #expect(throws: ZcashWalletError.self) { try SandboxedZcashTransport.verifyBinaryPin(at: sym, expectedSHA256: expectedPin) }
        let mockTor = try MockUnixSocks5(); defer { mockTor.stop() }
        let tunnel = try await ShieldedWalletTunnel.start(allowingEndpoints: [ShieldedWalletEndpoint(host: "testnet.zec.rocks", port: 443)], transport: .tor(socketPath: mockTor.socketPath))
        let transport = try SandboxedZcashTransport(binaryURL: binURL, expectedSHA256: expectedPin, tunnel: tunnel, dataDirectory: dir)
        let engine = ZcashWalletEngine(transport: transport, network: .testnet, sessionGeneration: 1)
        let dbKeyHex = String(repeating: "a5", count: 32), wrongKeyHex = String(repeating: "5a", count: 32)
        let caps = try await engine.capabilities()
        #expect(caps.sqlcipherEnforced && !caps.supportsSaplingSpends && caps.networks == ["testnet"])
        let created = try await engine.createWallet(dbKeyHex: dbKeyHex, endpoint: nil)
        #expect(created.mnemonic24.split(separator: " ").count == 24 && created.unifiedAddress.hasPrefix("utest1") && created.useQsk)
        let bal = try await engine.getBalances(); #expect(bal.totalZatoshis == 0 && bal.availableZatoshis == 0)
        let recv = try await engine.newReceiveAddress(); #expect(recv.unifiedAddress.hasPrefix("utest1") && recv.shieldedOnly)
        let validUA = try await engine.validatePaymentRequest(created.unifiedAddress); #expect(validUA.valid)
        await #expect(throws: ZcashWalletError.self) { _ = try await engine.validatePaymentRequest("zcash:tmBsTi2xWTjUdEXnuTceL7fecEQKeWaPDJd?amount=0.1&memo=aGVsbG8") }
        let exp = try await engine.exportRecovery(passphrase: "correct-horse-battery-staple-2026")
        #expect(exp.format == "regents-cloak-zcash-recovery" && exp.version == 1 && !exp.envelopeBase64.isEmpty)
        _ = try await engine.lockWallet(); _ = try await engine.disconnect(); await engine.stop()
        let sqliteFiles = (try FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)).filter { $0.pathExtension == "sqlite" }
        #expect(!sqliteFiles.isEmpty)
        for dbURL in sqliteFiles {
            let raw = try Data(contentsOf: dbURL)
            #expect(raw.range(of: Data("SQLite format 3".utf8)) == nil && raw.range(of: Data(created.unifiedAddress.utf8)) == nil && raw.range(of: Data(recv.unifiedAddress.utf8)) == nil && raw.range(of: Data(created.mnemonic24.utf8)) == nil)
        }
        let transport2 = try SandboxedZcashTransport(binaryURL: binURL, expectedSHA256: expectedPin, tunnel: nil, dataDirectory: dir)
        let engine2 = ZcashWalletEngine(transport: transport2, network: .testnet, sessionGeneration: 2)
        await #expect(throws: ZcashWalletError.self) { _ = try await engine2.openWallet(dbKeyHex: wrongKeyHex, endpoint: nil) }
        let reopened = try await engine2.openWallet(dbKeyHex: dbKeyHex, endpoint: nil)
        #expect(reopened.unifiedAddress == created.unifiedAddress && reopened.useQsk == true)
        _ = try await engine2.disconnect(); await engine2.stop()
    }
}
private final class InMemoryZcashKeychain: ZcashKeychainBacking, @unchecked Sendable {
    private let lock = NSLock(); private var items: [String: Data] = [:]
    private func k(_ s: String, _ a: String) -> String { "\(s)|\(a)" }
    func itemCount(forService service: String) -> Int { lock.withLock { items.keys.filter { $0.hasPrefix("\(service)|") }.count } }
    func read(service: String, account: String) -> (status: OSStatus, data: Data?) { lock.withLock { items[k(service, account)].map { (errSecSuccess, $0) } ?? (errSecItemNotFound, nil) } }
    func exists(service: String, account: String) -> (status: OSStatus, present: Bool) { lock.withLock { (errSecSuccess, items[k(service, account)] != nil) } }
    func addUnique(service: String, account: String, label: String, data: Data) -> OSStatus { lock.withLock { let key = k(service, account); if items[key] != nil { return errSecDuplicateItem }; items[key] = data; return errSecSuccess } }
    func delete(service: String, account: String) -> OSStatus { lock.withLock { _ = items.removeValue(forKey: k(service, account)); return errSecSuccess } }
}
private actor MockZcashTransport: ZcashEngineTransport {
    let handler: @Sendable ([String: Any]) throws -> Data; private var alive = true
    init(handler: @escaping @Sendable ([String: Any]) throws -> Data) { self.handler = handler }
    var isRunning: Bool { alive }; func stop() async { alive = false }
    func sendLine(_ line: Data) async throws -> Data { guard let o = try JSONSerialization.jsonObject(with: line) as? [String: Any] else { throw ZcashWalletError.unreadable }; return try handler(o) }
}
private final class ZcashStubProtocol: URLProtocol, @unchecked Sendable {
    nonisolated(unsafe) static var payload = Data()
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() { let d = Self.payload; client?.urlProtocol(self, didReceive: HTTPURLResponse(url: request.url!, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: ["Content-Length": "\(d.count)"])!, cacheStoragePolicy: .notAllowed); client?.urlProtocol(self, didLoad: d); client?.urlProtocolDidFinishLoading(self) }
    override func stopLoading() {}
}
private final class MockUnixSocks5: @unchecked Sendable {
    let socketPath: String; private let fd: Int32; private let lock = NSLock(); private var seenPorts: [UInt16] = []
    var ports: [UInt16] { lock.withLock { seenPorts } }
    init() throws {
        socketPath = "/tmp/czw-\(UUID().uuidString.prefix(10)).sock"; _ = unlink(socketPath)
        fd = socket(AF_UNIX, SOCK_STREAM, 0); guard fd >= 0 else { throw POSIXError(.EIO) }
        var addr = sockaddr_un(); addr.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &addr.sun_path) { raw in for (i, b) in socketPath.utf8.enumerated() where i < raw.count - 1 { raw[i] = b } }
        guard withUnsafePointer(to: &addr, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }) == 0, Darwin.listen(fd, 8) == 0 else { Darwin.close(fd); throw POSIXError(.EADDRINUSE) }
        Thread { [weak self] in self?.loop() }.start()
    }
    func stop() { Darwin.shutdown(fd, SHUT_RDWR); Darwin.close(fd); _ = unlink(socketPath) }
    private func loop() {
        while true {
            let c = Darwin.accept(fd, nil, nil); if c < 0 { break }
            var one: Int32 = 1; setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
            handle(c); Darwin.close(c)
        }
    }
    private func handle(_ c: Int32) {
        guard readN(c, 3) != nil else { return }; writeAll(c, [0x05, 0x02])
        guard let ah = readN(c, 2), readN(c, Int(ah[1])) != nil, let pl = readN(c, 1), readN(c, Int(pl[0])) != nil else { return }; writeAll(c, [0x01, 0x00])
        guard let rh = readN(c, 4), rh[3] == 0x03, let hl = readN(c, 1), readN(c, Int(hl[0])) != nil, let pb = readN(c, 2) else { return }
        lock.withLock { seenPorts.append((UInt16(pb[0]) << 8) | UInt16(pb[1])) }; writeAll(c, [0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
    }
    private func readN(_ c: Int32, _ n: Int) -> [UInt8]? { var out = [UInt8](repeating: 0, count: n), off = 0; while off < n { let r = out.withUnsafeMutableBytes { Darwin.read(c, $0.baseAddress!.advanced(by: off), n - off) }; if r <= 0 { return nil }; off += r }; return out }
    private func writeAll(_ c: Int32, _ b: [UInt8]) { _ = b.withUnsafeBytes { Darwin.write(c, $0.baseAddress!, b.count) } }
}
private func sendConnect(port: UInt16, req: String) throws -> String {
    let fd = socket(AF_INET, SOCK_STREAM, 0); guard fd >= 0 else { throw POSIXError(.EIO) }; defer { Darwin.close(fd) }
    var one: Int32 = 1; setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
    var tv = timeval(tv_sec: 5, tv_usec: 0); setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
    var a = sockaddr_in(); a.sin_len = UInt8(MemoryLayout<sockaddr_in>.size); a.sin_family = sa_family_t(AF_INET); a.sin_port = port.bigEndian; a.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
    guard withUnsafePointer(to: &a, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) } }) == 0 else { throw POSIXError(.ECONNREFUSED) }
    let bytes = Array(req.utf8); _ = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!, bytes.count) }
    var buf = [UInt8](repeating: 0, count: 512); let n = Darwin.read(fd, &buf, buf.count)
    return n > 0 ? String(decoding: buf[0..<n], as: UTF8.self) : ""
}
