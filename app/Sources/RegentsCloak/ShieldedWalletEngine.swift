#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import CloakControl
import Darwin
import Foundation

/// One run of the wallet engine, `cloak-wallet`, under `sandbox-exec`: one
/// JSON request per line in, progress lines and one final answer per request
/// out. The engine answers strictly in order, so each request is written at
/// once and takes the next final answer; a second press while the first runs
/// waits its turn inside the engine.
@MainActor
final class ShieldedWalletEngine {
    /// False once the engine has stopped, by `end()` or by itself.
    private(set) var isRunning = true
    private let process: Process
    private let input: FileHandle
    private let tunnel: ShieldedWalletTunnel?
    private var waiting: [Request] = []
    /// What every later request fails with once the engine has stopped.
    private var stoppedWith: any Error = ShieldedWalletProblem.stopped

    private struct Request {
        let progress: (Data) throws -> Void
        let answer: CheckedContinuation<Data, any Error>
    }

    /// Starts the engine. With a network and transport it reaches that
    /// network's allowlisted hosts strictly through a new tunnel (Tor SOCKS5
    /// by default, or explicit clearnet under All modes), plus the local test
    /// chain / test broadcaster ports when selected; without a network it has
    /// no external network at all.
    static func start(
        network: ShieldedWalletNetworkConfig?,
        transport: ShieldedWalletTransport? = nil,
        allowArtifactLoopback: Bool = false
    ) async throws -> ShieldedWalletEngine {
        let artifactPort = allowArtifactLoopback ? reserveLoopbackPort() : nil
        guard let network else {
            return try ShieldedWalletEngine(
                tunnel: nil,
                loopbackPorts: [],
                artifactPort: artifactPort)
        }
        guard let transport else {
            throw ShieldedWalletProblem.torUnavailable
        }
        let tunnel = try await ShieldedWalletTunnel.start(allowing: network.hosts, transport: transport)
        do {
            return try ShieldedWalletEngine(
                tunnel: tunnel,
                loopbackPorts: network.localPorts,
                artifactPort: artifactPort)
        } catch {
            tunnel.stop()
            throw error
        }
    }

    private init(tunnel: ShieldedWalletTunnel?, loopbackPorts: [UInt16], artifactPort: UInt16?) throws {
        var policy = "(version 1)(allow default)(deny network*)(allow network-bind (local unix-socket))"
            + "(allow network-inbound (local unix-socket))"
        var environment: [String: String] = [:]
        if let tunnel {
            policy += "(allow network-outbound (remote tcp \"localhost:\(tunnel.port)\"))"
            environment["HTTPS_PROXY"] = "http://127.0.0.1:\(tunnel.port)"
        }
        for port in loopbackPorts {
            policy += "(allow network-outbound (remote tcp \"localhost:\(port)\"))"
        }
        var bypassPorts = loopbackPorts
        if let artifactPort {
            policy += "(allow network-bind (local tcp \"localhost:\(artifactPort)\"))"
            policy += "(allow network-inbound (local tcp \"localhost:\(artifactPort)\"))"
            policy += "(allow network-outbound (remote tcp \"localhost:\(artifactPort)\"))"
            environment["CLOAK_WALLET_ARTIFACT_PORT"] = String(artifactPort)
            bypassPorts.append(artifactPort)
        }
        if tunnel != nil, !bypassPorts.isEmpty {
            environment["CLOAK_WALLET_NO_PROXY"] = bypassPorts
                .flatMap { ["127.0.0.1:\($0)", "localhost:\($0)"] }
                .joined(separator: ",")
        }
        let requests = Pipe(), answers = Pipe()
        // A write after the engine exits fails instead of killing Cloak.
        guard fcntl(requests.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) == 0 else {
            throw ShieldedWalletProblem.cannotStart
        }
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
        process.arguments = ["-p", policy, Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-wallet").path]
        process.environment = environment
        process.standardInput = requests.fileHandleForReading
        process.standardOutput = answers.fileHandleForWriting
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            // Only the engine keeps these ends, so its exit reads as the end of its answers.
            try requests.fileHandleForReading.close()
            try answers.fileHandleForWriting.close()
        } catch {
            if process.isRunning { process.terminate() }
            throw ShieldedWalletProblem.cannotStart
        }
        self.process = process
        self.input = requests.fileHandleForWriting
        self.tunnel = tunnel
        let output = answers.fileHandleForReading
        Task { [weak self] in
            var bytes = output.bytes.makeAsyncIterator()
            var line = Data()
            // Lines end at a newline byte alone: JSON may hold other line separators inside a string.
            while let byte = try? await bytes.next() {
                guard byte == 0x0A else {
                    line.append(byte)
                    continue
                }
                self?.receive(line)
                Places.zeroize(&line)
                line = Data()
            }
            Places.zeroize(&line)
            self?.stop(with: ShieldedWalletProblem.stopped)
        }
    }

    /// Stops the engine and its tunnel. Requests still waiting fail with
    /// `CancellationError`, which the screens don't show.
    func end() {
        stop(with: CancellationError())
    }

    func phrase() async throws -> String {
        struct Answer: Decodable { let phrase: String }
        return try decode(Answer.self, from: await request("phrase")).phrase
    }

    /// `secret` and `network` are JSON, put into the request as they are.
    func open(
        secret: Data,
        network: Data,
        stateDirectory: URL,
        requirePrewarmedArtifacts: Bool = false
    ) async throws -> ShieldedWalletOpened {
        var fields: [(key: String, value: Data)] = [
            ("secret", secret),
            ("network", network),
            ("stateDirectory", try ShieldedWalletJSON.value(stateDirectory.path)),
        ]
        if requirePrewarmedArtifacts {
            fields.append(("requirePrewarmedArtifacts", try ShieldedWalletJSON.value(true)))
        }
        return try decode(ShieldedWalletOpened.self, from: await request("open", fields))
    }

    func sync(progress: @escaping (ShieldedWalletSyncProgress) -> Void) async throws -> ShieldedWalletSnapshot {
        try decode(ShieldedWalletSnapshot.self, from: await request("sync", progress: Self.updates(progress)))
    }

    func prewarm(
        circuits: [String]? = nil,
        progress: @escaping (ShieldedArtifactProgress) -> Void
    ) async throws -> ShieldedArtifactStatus {
        var fields: [(key: String, value: Data)] = []
        if let circuits {
            fields.append(("circuits", try ShieldedWalletJSON.value(circuits)))
        }
        return try decode(
            ShieldedArtifactStatus.self,
            from: await request("prewarm", fields, progress: Self.updates(progress)))
    }

    func quote(
        _ action: ShieldedWalletAction,
        broadcast: ShieldedBroadcastOptions = .selfEoa
    ) async throws -> ShieldedQuote {
        let fields: [(key: String, value: Data)] = [
            ("action", try ShieldedWalletJSON.value(action)),
            ("broadcast", try ShieldedWalletJSON.value(broadcast)),
        ]
        let raw = try await request("quote", fields)
        return ShieldedQuote(raw: raw, terms: try decode(ShieldedQuote.Terms.self, from: raw))
    }

    /// Sends the quote's own bytes back, exactly as the engine gave them.
    func send(_ quote: ShieldedQuote, progress: @escaping (ShieldedWalletSendStep) -> Void) async throws -> ShieldedWalletSent {
        let answer = try await request("send", [("quote", quote.raw)], progress: Self.updates {
            (update: ShieldedWalletSendProgress) in progress(update.step)
        })
        return try decode(ShieldedWalletSent.self, from: answer)
    }

    func faucet() async throws -> ShieldedWalletSnapshot {
        try decode(ShieldedWalletSnapshot.self, from: await request("faucet"))
    }

    // MARK: - Phase 2 Read Models (`poolStats`, `notesAndUtxos`, `activityHistory`)

    func poolStats() async throws -> PoolAnonymitySnapshot {
        try decodePhase2Or3(from: await request("poolStats"), using: PoolAnonymitySnapshot.decodeRPC)
    }

    func notesAndUTXOs() async throws -> ShieldedNotesSnapshot {
        try decodePhase2Or3(from: await request("notesAndUtxos"), using: ShieldedNotesSnapshot.decodeRPC)
    }

    func activityHistory() async throws -> ShieldedActivitySnapshot {
        try decodePhase2Or3(from: await request("activityHistory"), using: ShieldedActivitySnapshot.decodeRPC)
    }

    // MARK: - Phase 3 Multi-Chain, Verified Private Swaps & 1-Click Private AI Funding

    func supportedChains() async throws -> SupportedChainsResponse {
        try decodePhase2Or3(from: await request("supportedChains"), using: SupportedChainsResponse.decodeRPC)
    }

    func privateSwapQuote(_ req: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote {
        let data = try await request("privateSwapQuote", merging: try req.encodeRPC())
        return try decodePhase2Or3(from: data, using: PrivateSwapQuote.decodeRPC)
    }

    func privateSwapExecute(
        _ req: PrivateSwapExecuteRequest,
        progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }
    ) async throws -> PrivateSwapExecuteResponse {
        let data = try await request(
            "privateSwapExecute",
            merging: try req.encodeRPC(),
            progress: Self.updates { (update: ShieldedWalletSendProgress) in progress(update.step) }
        )
        return try decodePhase2Or3(from: data, using: PrivateSwapExecuteResponse.decodeRPC)
    }

    func privateAIFundQuote(_ req: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote {
        let data = try await request("privateAiFundQuote", merging: try req.encodeRPC())
        return try decodePhase2Or3(from: data, using: PrivateAIFundingQuote.decodeRPC)
    }

    func privateAIFundExecute(
        _ req: PrivateAIFundingExecuteRequest,
        progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }
    ) async throws -> PrivateAIFundingExecuteResponse {
        let data = try await request(
            "privateAiFundExecute",
            merging: try req.encodeRPC(),
            progress: Self.updates { (update: ShieldedWalletSendProgress) in progress(update.step) }
        )
        return try decodePhase2Or3(from: data, using: PrivateAIFundingExecuteResponse.decodeRPC)
    }

    // MARK: - Ephemeral AI Vault Recovery & Live Privacy Audit

    func ephemeralVaults() async throws -> EphemeralVaultsResponse {
        try decodePhase2Or3(from: await request("ephemeralVaults"), using: EphemeralVaultsResponse.decodeRPC)
    }

    func sweepEphemeral(
        addressIndex: UInt32,
        progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }
    ) async throws -> SweepEphemeralResponse {
        let req = SweepEphemeralRequest(addressIndex: addressIndex)
        let data = try await request(
            "sweepEphemeral",
            merging: try req.encodeRPC(),
            progress: Self.updates { (update: ShieldedWalletSendProgress) in progress(update.step) }
        )
        return try decodePhase2Or3(from: data, using: SweepEphemeralResponse.decodeRPC)
    }

    func privacyAudit() async throws -> PrivacyAuditReport {
        try decodePhase2Or3(from: await request("privacyAudit"), using: PrivacyAuditReport.decodeRPC)
    }

    // MARK: - Phase 4B USB-Only Hardware-Derived Custody (`hardwareDevices`, `hardwareDeriveWallet`)

    func hardwareDevices(accountIndex: UInt32 = 0) async throws -> HardwareDevicesResponse {
        let req = HardwareDevicesRequest(accountIndex: accountIndex)
        let data = try await request("hardwareDevices", merging: try req.encodeRPC())
        return try decodePhase2Or3(from: data, using: HardwareDevicesResponse.decodeRPC)
    }

    func hardwareDeriveWallet(_ req: HardwareDeriveWalletRequest) async throws -> HardwareDeriveWalletResponse {
        let data = try await request("hardwareDeriveWallet", merging: try req.encodeRPC())
        return try decodePhase2Or3(from: data, using: HardwareDeriveWalletResponse.decodeRPC)
    }

    // MARK: - Phase 5 Experimental PQ / Daisugi / leanPCS Interop

    func leanPcsStatus(profile: String? = nil) async throws -> LeanPcsStatusResponse {
        let fields: [(key: String, value: Data)] = if let profile {
            [("profile", try ShieldedWalletJSON.value(profile))]
        } else {
            []
        }
        return try decodePhase2Or3(
            from: await request("leanPcsStatus", fields),
            using: LeanPcsStatusResponse.decodeRPC
        )
    }

    func leanPcsProvePrototypeMembership(syntheticSeedTag: UInt64 = 42) async throws -> LeanPcsProveResponse {
        let fields: [(key: String, value: Data)] = [
            ("syntheticSeedTag", try ShieldedWalletJSON.value(syntheticSeedTag)),
            ("witnessClassification", try ShieldedWalletJSON.value("synthetic_test_fixture")),
        ]
        return try decodePhase2Or3(
            from: await request("leanPcsProvePrototypeMembership", fields),
            using: LeanPcsProveResponse.decodeRPC
        )
    }

    func leanPcsProveWhirClaim(numVariables: UInt8 = 15, syntheticSeedTag: UInt64 = 42) async throws -> LeanPcsWhirResponse {
        let fields: [(key: String, value: Data)] = [
            ("numVariables", try ShieldedWalletJSON.value(numVariables)),
            ("syntheticSeedTag", try ShieldedWalletJSON.value(syntheticSeedTag)),
            ("witnessClassification", try ShieldedWalletJSON.value("synthetic_test_fixture")),
        ]
        return try decodePhase2Or3(
            from: await request("leanPcsProveWhirClaim", fields),
            using: LeanPcsWhirResponse.decodeRPC
        )
    }

    /// Writes one request and waits for its final answer, passing each
    /// progress line on as it comes.
    private func request(
        _ op: String, _ fields: [(key: String, value: Data)] = [], progress: @escaping (Data) throws -> Void = { _ in }
    ) async throws -> Data {
        guard isRunning else { throw stoppedWith }
        var line = ShieldedWalletJSON.object([("op", try ShieldedWalletJSON.value(op))] + fields)
        line.append(0x0A)
        return try await writeAndAwait(&line, progress: progress)
    }

    /// Merges `"op"` into an already-encoded JSON object payload for flat RPC requests.
    private func request(
        _ op: String,
        merging payloadObject: Data,
        progress: @escaping (Data) throws -> Void = { _ in }
    ) async throws -> Data {
        guard isRunning else { throw stoppedWith }
        guard let openBrace = payloadObject.firstIndex(of: 0x7B),
              let closeBrace = payloadObject.lastIndex(of: 0x7D),
              openBrace < closeBrace
        else {
            throw ShieldedWalletProblem.unreadable
        }
        let opBytes = try ShieldedWalletJSON.value(op)
        let inner = payloadObject[payloadObject.index(after: openBrace)..<closeBrace]
        let hasFields = inner.contains { byte in
            byte != 0x20 && byte != 0x09 && byte != 0x0A && byte != 0x0D
        }
        var line = Data("{\"op\":".utf8)
        line.append(opBytes)
        if hasFields {
            line.append(0x2C)
            line.append(inner)
        }
        line.append(0x7D)
        line.append(0x0A)
        return try await writeAndAwait(&line, progress: progress)
    }

    private func writeAndAwait(
        _ line: inout Data,
        progress: @escaping (Data) throws -> Void
    ) async throws -> Data {
        let outbound = line
        Places.zeroize(&line)
        return try await withCheckedThrowingContinuation { answer in
            var copy = outbound
            defer { Places.zeroize(&copy) }
            waiting.append(Request(progress: progress, answer: answer))
            do {
                try input.write(contentsOf: copy)
            } catch {
                stop(with: ShieldedWalletProblem.stopped)
            }
        }
    }

    /// Reads progress lines as `Update`. A line that can't be read stops the
    /// engine like any other unreadable line.
    private static func updates<Update: Decodable>(_ deliver: @escaping (Update) -> Void) -> (Data) throws -> Void {
        { deliver(try JSONDecoder().decode(Update.self, from: $0)) }
    }

    private func receive(_ line: Data) {
        guard isRunning else { return }
        guard let (key, value) = ShieldedWalletJSON.split(line) else {
            stop(with: ShieldedWalletProblem.unreadable)
            return
        }
        switch key {
        case "progress":
            do { try waiting.first?.progress(value) } catch { stop(with: ShieldedWalletProblem.unreadable) }
        case "ok" where !waiting.isEmpty:
            waiting.removeFirst().answer.resume(returning: value)
        case "error" where !waiting.isEmpty:
            guard let failure = try? JSONDecoder().decode(ShieldedWalletFailure.self, from: value) else {
                stop(with: ShieldedWalletProblem.unreadable)
                return
            }
            waiting.removeFirst().answer.resume(throwing: failure)
        default:
            stop(with: ShieldedWalletProblem.unreadable)
        }
    }

    private func stop(with error: any Error) {
        guard isRunning else { return }
        isRunning = false
        stoppedWith = error
        if process.isRunning { process.terminate() }
        // The engine is gone either way; a failed close leaves nothing to undo.
        try? input.close()
        tunnel?.stop()
        let unanswered = waiting
        waiting = []
        for request in unanswered { request.answer.resume(throwing: error) }
    }

    private func decode<Answer: Decodable>(_ type: Answer.Type, from data: Data) throws -> Answer {
        do { return try JSONDecoder().decode(type, from: data) } catch { throw ShieldedWalletProblem.unreadable }
    }

    private func decodePhase2Or3<Answer>(from data: Data, using decoder: (Data) throws -> Answer) throws -> Answer {
        do { return try decoder(data) } catch { throw ShieldedWalletProblem.unreadable }
    }

    /// Reserves an ephemeral loopback TCP port on `127.0.0.1` so `sandbox-exec`
    /// can allow the engine's SHA-256-verified artifact server on that exact
    /// port without granting wildcard `localhost:*` access.
    private static func reserveLoopbackPort() -> UInt16? {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        defer { Darwin.close(fd) }
        var reuse: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &reuse, socklen_t(MemoryLayout<Int32>.size))
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = 0
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        let bindResult = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bindResult == 0 else { return nil }
        var bound = sockaddr_in()
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        let nameResult = withUnsafeMutablePointer(to: &bound) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                getsockname(fd, $0, &len)
            }
        }
        guard nameResult == 0 else { return nil }
        return UInt16(bigEndian: bound.sin_port)
    }
}
#endif
