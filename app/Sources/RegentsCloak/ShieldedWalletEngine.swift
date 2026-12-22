import CloakChat
import CloakControl
import Darwin
import Foundation

@MainActor
final class ShieldedWalletEngine {
    private(set) var isRunning = true
    private let process: Process
    private let input: FileHandle
    private let tunnel: ShieldedWalletTunnel?
    private var active: ActiveRequest?
    private var pending: [QueuedRequest] = []
    private var stoppedWith: any Error = ShieldedWalletProblem.stopped
    private struct ActiveRequest {
        let id: UUID
        var progress: ((Data) throws -> Void)?
        var answer: CheckedContinuation<Data, any Error>?
    }
    private struct QueuedRequest {
        let id: UUID
        var line: Data
        let progress: (Data) throws -> Void
        let answer: CheckedContinuation<Data, any Error>
    }

    static func start(network: ShieldedWalletNetworkConfig?, transport: ShieldedWalletTransport? = nil, allowArtifactLoopback: Bool = false) async throws -> ShieldedWalletEngine {
        let artifactPort = allowArtifactLoopback ? SandboxedWalletProcess.reserveLoopbackPort() : nil
        guard let network else { return try ShieldedWalletEngine(tunnel: nil, loopbackPorts: [], artifactPort: artifactPort) }
        guard let transport else { throw ShieldedWalletProblem.torUnavailable }
        let tunnel = try await ShieldedWalletTunnel.start(allowing: network.hosts, transport: transport)
        do { return try ShieldedWalletEngine(tunnel: tunnel, loopbackPorts: network.localPorts, artifactPort: artifactPort) }
        catch { tunnel.stop(); throw error }
    }

    private init(tunnel: ShieldedWalletTunnel?, loopbackPorts: [UInt16], artifactPort: UInt16?) throws {
        var env: [String: String] = [
            "HOME": FileManager.default.homeDirectoryForCurrentUser.path,
            "CLOAK_APP_SUPPORT_DIR": Places.support.path,
        ]
        #if DEBUG
        for key in ["CLOAK_NODE_BIN", "CLOAK_PRIVACY_POOLS_WORKER_DIR"] {
            if let v = ProcessInfo.processInfo.environment[key], !v.isEmpty { env[key] = v }
        }
        #endif
        if let tunnel {
            env["HTTPS_PROXY"] = "http://127.0.0.1:\(tunnel.port)"
            if case .tor = tunnel.transport {
                env["CLOAK_WALLET_TOR_ACTIVE"] = "1"
            } else {
                env["CLOAK_WALLET_TOR_ACTIVE"] = "0"
            }
        }
        var bypass = loopbackPorts
        if let artifactPort {
            env["CLOAK_WALLET_ARTIFACT_PORT"] = String(artifactPort)
            bypass.append(artifactPort)
        }
        if tunnel != nil, !bypass.isEmpty {
            env["CLOAK_WALLET_NO_PROXY"] = bypass.flatMap { ["127.0.0.1:\($0)", "localhost:\($0)"] }.joined(separator: ",")
        }
        let policy = SandboxedWalletProcess.sandboxPolicy(
            tunnelPort: tunnel?.port,
            loopbackPorts: loopbackPorts,
            bindLoopbackPort: artifactPort
        )
        let helperPath = Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-wallet").path
        let spawned = try SandboxedWalletProcess.spawn(binaryPath: helperPath, policy: policy, env: env)
        self.process = spawned.process
        self.input = spawned.stdin
        self.tunnel = tunnel
        let output = spawned.stdout
        Task { [weak self] in
            var bytes = output.bytes.makeAsyncIterator()
            var line = Data()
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

    func end() { stop(with: CancellationError()) }
    func phrase() async throws -> String {
        struct Answer: Decodable { let phrase: String }
        return try decode(Answer.self, from: await request("phrase")).phrase
    }
    func exportViewingKey() async throws -> String {
        struct Answer: Decodable { let viewingKey: String }
        return try decode(Answer.self, from: await request("exportViewingKey")).viewingKey
    }

    func open(secret: Data, network: Data, stateDirectory: URL, requirePrewarmedArtifacts: Bool = false) async throws -> ShieldedWalletOpened {
        var f: [(key: String, value: Data)] = [("secret", secret), ("network", network), ("stateDirectory", try ShieldedWalletJSON.value(stateDirectory.path))]
        if requirePrewarmedArtifacts { f.append(("requirePrewarmedArtifacts", try ShieldedWalletJSON.value(true))) }
        return try decode(ShieldedWalletOpened.self, from: await request("open", f))
    }

    func sync(progress: @escaping (ShieldedWalletSyncProgress) -> Void) async throws -> ShieldedWalletSnapshot {
        try decode(ShieldedWalletSnapshot.self, from: await request("sync", progress: Self.updates(progress)))
    }

    func prewarm(circuits: [String]? = nil, progress: @escaping (ShieldedArtifactProgress) -> Void) async throws -> ShieldedArtifactStatus {
        let f: [(key: String, value: Data)] = try circuits.map { [("circuits", try ShieldedWalletJSON.value($0))] } ?? []
        return try decode(ShieldedArtifactStatus.self, from: await request("prewarm", f, progress: Self.updates(progress)))
    }

    func quote(_ action: ShieldedWalletAction, broadcast: ShieldedBroadcastOptions = .selfEoa) async throws -> ShieldedQuote {
        let raw = try await request("quote", [("action", try ShieldedWalletJSON.value(action)), ("broadcast", try ShieldedWalletJSON.value(broadcast))])
        return ShieldedQuote(raw: raw, terms: try decode(ShieldedQuote.Terms.self, from: raw))
    }

    func send(_ quote: ShieldedQuote, progress: @escaping (ShieldedWalletSendStep) -> Void) async throws -> ShieldedWalletSent {
        try decode(ShieldedWalletSent.self, from: await request("send", [("quote", quote.raw)], progress: Self.stepUpdates(progress)))
    }
    func faucet() async throws -> ShieldedWalletSnapshot { try decode(ShieldedWalletSnapshot.self, from: await request("faucet")) }

    func poolStats(protocol proto: String? = nil) async throws -> PoolAnonymitySnapshot {
        let f: [(key: String, value: Data)] = try proto.map { [("protocol", try ShieldedWalletJSON.value($0))] } ?? []
        return try decodeRPC(await request("poolStats", f), PoolAnonymitySnapshot.decodeRPC)
    }
    func notesAndUTXOs() async throws -> ShieldedNotesSnapshot { try decodeRPC(await request("notesAndUtxos"), ShieldedNotesSnapshot.decodeRPC) }
    func activityHistory() async throws -> ShieldedActivitySnapshot { try decodeRPC(await request("activityHistory"), ShieldedActivitySnapshot.decodeRPC) }
    func supportedChains() async throws -> SupportedChainsResponse { try decodeRPC(await request("supportedChains"), SupportedChainsResponse.decodeRPC) }
    func privateSwapQuote(_ req: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote { try decodeRPC(await request("privateSwapQuote", merging: try req.encodeRPC()), PrivateSwapQuote.decodeRPC) }
    func privateSwapExecute(_ req: PrivateSwapExecuteRequest, progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }) async throws -> PrivateSwapExecuteResponse {
        try decodeRPC(await request("privateSwapExecute", merging: try req.encodeRPC(), progress: Self.stepUpdates(progress)), PrivateSwapExecuteResponse.decodeRPC)
    }
    func privateAIFundQuote(_ req: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote { try decodeRPC(await request("privateAiFundQuote", merging: try req.encodeRPC()), PrivateAIFundingQuote.decodeRPC) }
    func privateAIFundExecute(_ req: PrivateAIFundingExecuteRequest, progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }) async throws -> PrivateAIFundingExecuteResponse {
        try decodeRPC(await request("privateAiFundExecute", merging: try req.encodeRPC(), progress: Self.stepUpdates(progress)), PrivateAIFundingExecuteResponse.decodeRPC)
    }
    func ephemeralVaults() async throws -> EphemeralVaultsResponse { try decodeRPC(await request("ephemeralVaults"), EphemeralVaultsResponse.decodeRPC) }
    func sweepEphemeral(addressIndex: UInt32, progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }) async throws -> SweepEphemeralResponse {
        try decodeRPC(await request("sweepEphemeral", merging: try SweepEphemeralRequest(addressIndex: addressIndex).encodeRPC(), progress: Self.stepUpdates(progress)), SweepEphemeralResponse.decodeRPC)
    }
    func privacyAudit() async throws -> PrivacyAuditReport { try decodeRPC(await request("privacyAudit"), PrivacyAuditReport.decodeRPC) }
    func hardwareDevices(accountIndex: UInt32 = 0) async throws -> HardwareDevicesResponse { try decodeRPC(await request("hardwareDevices", merging: try HardwareDevicesRequest(accountIndex: accountIndex).encodeRPC()), HardwareDevicesResponse.decodeRPC) }
    func hardwareDeriveWallet(_ req: HardwareDeriveWalletRequest) async throws -> HardwareDeriveWalletResponse { try decodeRPC(await request("hardwareDeriveWallet", merging: try req.encodeRPC()), HardwareDeriveWalletResponse.decodeRPC) }

    func leanPcsStatus(profile: String? = nil) async throws -> LeanPcsStatusResponse {
        let f: [(key: String, value: Data)] = try profile.map { [("profile", try ShieldedWalletJSON.value($0))] } ?? []
        return try decodeRPC(await request("leanPcsStatus", f), LeanPcsStatusResponse.decodeRPC)
    }
    func leanPcsProvePrototypeMembership(syntheticSeedTag: UInt64 = 42) async throws -> LeanPcsProveResponse {
        try decodeRPC(await request("leanPcsProvePrototypeMembership", [("syntheticSeedTag", try ShieldedWalletJSON.value(syntheticSeedTag)), ("witnessClassification", try ShieldedWalletJSON.value("synthetic_test_fixture"))]), LeanPcsProveResponse.decodeRPC)
    }
    func leanPcsProveWhirClaim(numVariables: UInt8 = 15, syntheticSeedTag: UInt64 = 42) async throws -> LeanPcsWhirResponse {
        try decodeRPC(await request("leanPcsProveWhirClaim", [("numVariables", try ShieldedWalletJSON.value(numVariables)), ("syntheticSeedTag", try ShieldedWalletJSON.value(syntheticSeedTag)), ("witnessClassification", try ShieldedWalletJSON.value("synthetic_test_fixture"))]), LeanPcsWhirResponse.decodeRPC)
    }
    func pqFramesCapabilities(chainId: UInt64 = PqFramesDisclosure.pinnedDaisugiChainId) async throws -> PqFramesCapabilitiesReply {
        try decode(PqFramesCapabilitiesReply.self, from: await request("pqFramesCapabilities", [("chainId", try ShieldedWalletJSON.value(chainId))]))
    }
    func pqFramesPlanPreview(_ req: PqFramesPlanPreviewRequest) async throws -> PqFramesIntentReviewModel {
        try decode(PqFramesIntentReviewModel.self, from: await request("pqFramesPlanPreview", merging: try ShieldedWalletJSON.value(req)))
    }
    func bn254Advisory() async throws -> ShieldedBn254Advisory { try decodeRPC(await request("bn254Advisory"), ShieldedBn254Advisory.decodeRPC) }
    func syncCacheStatus() async throws -> ShieldedSyncCacheStatus { try decodeRPC(await request("syncCacheStatus"), ShieldedSyncCacheStatus.decodeRPC) }
    func stealthAddress() async throws -> ShieldedStealthAddressInfo { try decodeRPC(await request("stealthAddress"), ShieldedStealthAddressInfo.decodeRPC) }
    func resolveEns(name: String) async throws -> ShieldedResolvedEnsRecord {
        try decodeRPC(await request("resolveEns", [("name", try ShieldedWalletJSON.value(name))]), ShieldedResolvedEnsRecord.decodeRPC)
    }
    func prepareTypedIntent(payload: Data) async throws -> ShieldedTypedIntentDryRun {
        try decodeRPC(await request("prepareTypedIntent", merging: payload), ShieldedTypedIntentDryRun.decodeRPC)
    }
    func privacyPoolsState() async throws -> PrivacyPoolsLiveState {
        try decodeRPC(await request("privacyPoolsState"), PrivacyPoolsLiveState.decodeRPC)
    }
    func privacyPoolsPrewarm(circuits: [String]? = nil, progress: @escaping (ShieldedArtifactProgress) -> Void) async throws -> PrivacyPoolsLiveState {
        let f: [(key: String, value: Data)] = try circuits.map { [("circuits", try ShieldedWalletJSON.value($0))] } ?? []
        return try decodeRPC(await request("privacyPoolsPrewarm", f, progress: Self.updates(progress)), PrivacyPoolsLiveState.decodeRPC)
    }
    func privacyPoolsSync(rescanNotes: Bool = false) async throws -> PrivacyPoolsLiveState {
        let f: [(key: String, value: Data)] = rescanNotes ? [("rescanNotes", try ShieldedWalletJSON.value(true))] : []
        return try decodeRPC(await request("privacyPoolsSync", f), PrivacyPoolsLiveState.decodeRPC)
    }
    func privacyPoolsPrepare(_ req: PrivacyPoolsPrepareRequest) async throws -> PrivacyPoolsPreparedPlan {
        try decodeRPC(await request("privacyPoolsPrepare", merging: try req.encodeRPC()), PrivacyPoolsPreparedPlan.decodeRPC)
    }
    func privacyPoolsExecute(_ req: PrivacyPoolsExecuteRequest, progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }) async throws -> PrivacyPoolsExecutedReply {
        try decodeRPC(await request("privacyPoolsExecute", merging: try req.encodeRPC(), progress: Self.stepUpdates(progress)), PrivacyPoolsExecutedReply.decodeRPC)
    }
    func privacyPoolsReconcile(opId: String? = nil) async throws -> PrivacyPoolsLiveState {
        let f: [(key: String, value: Data)] = try opId.map { [("opId", try ShieldedWalletJSON.value($0))] } ?? []
        return try decodeRPC(await request("privacyPoolsReconcile", f), PrivacyPoolsLiveState.decodeRPC)
    }
    func allocateEphemeralRecipient(purpose: String = "withdraw", destinationLabel: String? = nil, chainId: UInt64? = nil) async throws -> AllocatedEphemeralRecipient {
        var f: [(key: String, value: Data)] = [("purpose", try ShieldedWalletJSON.value(purpose))]
        if let lbl = destinationLabel { f.append(("destinationLabel", try ShieldedWalletJSON.value(lbl))) }
        if let cid = chainId { f.append(("chainId", try ShieldedWalletJSON.value(cid))) }
        return try decodeRPC(await request("allocateEphemeralRecipient", f), AllocatedEphemeralRecipient.decodeRPC)
    }
    func privacyPoolsPhase2Plan(_ req: PrivacyPoolsPhase2PlanRequest) async throws -> PrivacyPoolsPhase2PlanReply {
        try decodeRPC(await request("privacyPoolsPhase2Plan", merging: try req.encodeRPC()), PrivacyPoolsPhase2PlanReply.decodeRPC)
    }
    func clearSignPreview(_ req: ClearSignPreviewRequest) async throws -> ClearSignPreviewResponse {
        try decodeRPC(
            await request("clearSignPreview", merging: try req.encodeRPC()),
            ClearSignPreviewResponse.decodeRPC
        )
    }

    func allowanceScan(_ req: WalletAllowanceScanRequest) async throws -> WalletAllowanceScanResponse {
        try decodeRPC(
            await request("allowanceScan", merging: try req.encodeRPC()),
            WalletAllowanceScanResponse.decodeRPC
        )
    }

    func allowanceRevokeBuild(
        _ req: WalletAllowanceRevokeBuildRequest
    ) async throws -> WalletAllowanceRevokeBuildResponse {
        try decodeRPC(
            await request("allowanceRevokeBuild", merging: try req.encodeRPC()),
            WalletAllowanceRevokeBuildResponse.decodeRPC
        )
    }

    func allowanceRevokeBroadcast(
        _ req: Eip1559SignAndBroadcastRequest
    ) async throws -> Eip1559SignAndBroadcastResponse {
        try decodeRPC(
            await request("allowanceRevokeBroadcast", merging: try req.encodeRPC()),
            Eip1559SignAndBroadcastResponse.decodeRPC
        )
    }

    func eip1559SignAndBroadcast(
        _ req: Eip1559SignAndBroadcastRequest
    ) async throws -> Eip1559SignAndBroadcastResponse {
        try decodeRPC(
            await request("eip1559SignAndBroadcast", merging: try req.encodeRPC()),
            Eip1559SignAndBroadcastResponse.decodeRPC
        )
    }

    func safeTxPreview(_ req: SafeTxPreviewRequest) async throws -> SafeTxPreviewResponse {
        try decodeRPC(
            await request("safeTxPreview", merging: try req.encodeRPC()),
            SafeTxPreviewResponse.decodeRPC
        )
    }

    func safeState(_ req: SafeStateRequest) async throws -> SafeStateResponse {
        try decodeRPC(
            await request("safeState", merging: try req.encodeRPC()),
            SafeStateResponse.decodeRPC
        )
    }

    func safeTxExecute(_ req: SafeTxExecuteRequest) async throws -> SafeTxExecuteResponse {
        try decodeRPC(
            await request("safeTxExecute", merging: try req.encodeRPC()),
            SafeTxExecuteResponse.decodeRPC
        )
    }

    func hardwareSignTx(_ req: HardwareSignTxRequest) async throws -> HardwareSignTxResponse {
        try decodeRPC(
            await request("hardwareSignTx", merging: try req.encodeRPC()),
            HardwareSignTxResponse.decodeRPC
        )
    }

    struct PersonalSignMessageResponse: Decodable, Sendable {
        let address, digestHex, signatureHex, purpose: String
    }

    func personalSignMessage(
        message: String,
        expectedAddress: String?,
        purpose: String
    ) async throws -> PersonalSignMessageResponse {
        var fields: [(key: String, value: Data)] = [
            ("message", try ShieldedWalletJSON.value(message)),
            ("purpose", try ShieldedWalletJSON.value(purpose)),
        ]
        if let expectedAddress, !expectedAddress.isEmpty {
            fields.append(("expectedAddress", try ShieldedWalletJSON.value(expectedAddress)))
        }
        return try decode(PersonalSignMessageResponse.self, from: await request("personalSignMessage", fields))
    }

    func defiReadState(_ req: DefiReadStateRequest) async throws -> DefiReadStateResponse {
        try decodeRPC(
            await request("defiReadState", merging: try req.encodeRPC()),
            DefiReadStateResponse.decodeRPC
        )
    }

    func defiBuildPlan(_ req: DefiBuildPlanRequest) async throws -> DefiBuildPlanResponse {
        try decodeRPC(
            await request("defiBuildPlan", merging: try req.encodeRPC()),
            DefiBuildPlanResponse.decodeRPC
        )
    }

    private func request(_ op: String, _ fields: [(key: String, value: Data)] = [], progress: @escaping (Data) throws -> Void = { _ in }) async throws -> Data {
        guard isRunning else { throw stoppedWith }
        var line = ShieldedWalletJSON.object([("op", try ShieldedWalletJSON.value(op))] + fields); line.append(0x0A)
        return try await writeAndAwait(&line, progress: progress)
    }

    private func request(_ op: String, merging payload: Data, progress: @escaping (Data) throws -> Void = { _ in }) async throws -> Data {
        guard isRunning else { throw stoppedWith }
        guard let open = payload.firstIndex(of: 0x7B), let close = payload.lastIndex(of: 0x7D), open < close else { throw ShieldedWalletProblem.unreadable }
        let inner = payload[payload.index(after: open)..<close]
        var line = Data("{\"op\":".utf8); line.append(try ShieldedWalletJSON.value(op))
        if inner.contains(where: { $0 != 0x20 && $0 != 0x09 && $0 != 0x0A && $0 != 0x0D }) { line.append(0x2C); line.append(inner) }
        line.append(0x7D); line.append(0x0A)
        return try await writeAndAwait(&line, progress: progress)
    }

    private func writeAndAwait(_ line: inout Data, progress: @escaping (Data) throws -> Void) async throws -> Data {
        let outbound = line; Places.zeroize(&line)
        let requestID = UUID()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { answer in
                if Task.isCancelled {
                    var copy = outbound; Places.zeroize(&copy)
                    answer.resume(throwing: CancellationError())
                    return
                }
                guard isRunning else {
                    var copy = outbound; Places.zeroize(&copy)
                    answer.resume(throwing: stoppedWith)
                    return
                }
                pending.append(QueuedRequest(id: requestID, line: outbound, progress: progress, answer: answer))
                pumpNext()
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.cancelRequest(id: requestID) }
        }
    }

    private func pumpNext() {
        guard isRunning, active == nil, !pending.isEmpty else { return }
        var next = pending.removeFirst()
        active = ActiveRequest(id: next.id, progress: next.progress, answer: next.answer)
        defer { Places.zeroize(&next.line) }
        do { try input.write(contentsOf: next.line) } catch { stop(with: ShieldedWalletProblem.stopped) }
    }

    private func cancelRequest(id: UUID) {
        if let idx = pending.firstIndex(where: { $0.id == id }) {
            var removed = pending.remove(at: idx)
            Places.zeroize(&removed.line)
            removed.answer.resume(throwing: CancellationError())
            return
        }
        if active?.id == id {
            let cont = active?.answer
            active?.answer = nil
            active?.progress = nil
            cont?.resume(throwing: CancellationError())
        }
    }

    private static func updates<U: Decodable>(_ deliver: @escaping (U) -> Void) -> (Data) throws -> Void { { deliver(try JSONDecoder().decode(U.self, from: $0)) } }
    private static func stepUpdates(_ deliver: @escaping (ShieldedWalletSendStep) -> Void) -> (Data) throws -> Void { updates { (u: ShieldedWalletSendProgress) in deliver(u.step) } }

    private func receive(_ line: Data) {
        guard isRunning else { return }
        guard let (key, value) = ShieldedWalletJSON.split(line) else { stop(with: ShieldedWalletProblem.unreadable); return }
        switch key {
        case "progress":
            guard let progress = active?.progress else { return }
            do { try progress(value) } catch { stop(with: ShieldedWalletProblem.unreadable) }
        case "ok" where active != nil:
            let done = active; active = nil
            done?.answer?.resume(returning: value)
            pumpNext()
        case "error" where active != nil:
            guard let f = try? JSONDecoder().decode(ShieldedWalletFailure.self, from: value) else { stop(with: ShieldedWalletProblem.unreadable); return }
            let done = active; active = nil
            done?.answer?.resume(throwing: f)
            pumpNext()
        default: stop(with: ShieldedWalletProblem.unreadable)
        }
    }

    private func stop(with error: any Error) {
        guard isRunning else { return }
        isRunning = false; stoppedWith = error
        if process.isRunning { process.terminate() }
        try? input.close(); tunnel?.stop()
        let activeAnswer = active?.answer; active = nil
        var queued = pending; pending = []
        activeAnswer?.resume(throwing: error)
        for idx in queued.indices {
            Places.zeroize(&queued[idx].line)
            queued[idx].answer.resume(throwing: error)
        }
    }

    private func decode<A: Decodable>(_ type: A.Type, from data: Data) throws -> A { do { return try JSONDecoder().decode(type, from: data) } catch { throw ShieldedWalletProblem.unreadable } }
    private func decodeRPC<A>(_ data: Data, _ dec: (Data) throws -> A) throws -> A { do { return try dec(data) } catch { throw ShieldedWalletProblem.unreadable } }
}
