@testable import CloakChat
import CloakControl
import CloakDarkbloom
import CloakDoor
@testable import CloakSupervisor
import CryptoKit
import Foundation
import Testing

@Suite("State Machine Audit — P0/P1 & Wave 3 Regression Suite")
struct StateMachineAuditRegressionTests {
    private static func makeTempDir(_ label: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appending(path: "cloak-audit-\(label)-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private struct UnexpectedDownloadError: LocalizedError {
        var errorDescription: String? { "unexpected non-Fault failure" }
    }

    // MARK: - 1. Shielded Wallet Lock Guard, Non-Sensitive Clipboard & Quote Rollback

    @Test("ShieldedWalletSessionGate blocks reopen while locked and never leaves half-closed ready state")
    func shieldedWalletSessionGateBlocksReopenWhileLocked() {
        #expect(!ShieldedWalletSessionGate.allowsReopen(isShowing: true, phase: .locked))
        #expect(!ShieldedWalletSessionGate.allowsReopen(isShowing: false, phase: .closed))
        #expect(ShieldedWalletSessionGate.allowsReopen(isShowing: true, phase: .closed))
        #expect(ShieldedWalletSessionGate.allowsReopen(isShowing: true, phase: .ready))
        #expect(ShieldedWalletSessionGate.phaseAfterEndSession(.locked) == .locked)
        #expect(ShieldedWalletSessionGate.phaseAfterEndSession(.ready) == .closed)
        #expect(ShieldedWalletSessionGate.phaseAfterEndSession(.opening) == .closed)
    }

    @Test("ShieldedWalletClipboard does not auto-clear public non-sensitive addresses after clearDelay")
    @MainActor
    func shieldedWalletClipboardPreservesNonSensitiveCopy() async throws {
        @MainActor final class StubPasteboard: ShieldedPasteboardBacking {
            private(set) var changeCount = 0
            private(set) var currentText: String?
            private(set) var clearCalls = 0
            func write(_ text: String, concealed: Bool) -> Int { changeCount += 1; currentText = text; return changeCount }
            func clear() { changeCount += 1; currentText = nil; clearCalls += 1 }
        }
        let pb = StubPasteboard()
        let clipboard = ShieldedWalletClipboard(backing: pb, clearDelay: .milliseconds(50), observeSleep: false)
        clipboard.copy("0zk1qpublicaddress", sensitive: false)
        try await Task.sleep(for: .milliseconds(160))
        #expect(pb.currentText == "0zk1qpublicaddress")
        #expect(pb.clearCalls == 0)
    }

    @Test("ConsumedSwapQuoteLedger consumes atomically and allows rollback on pre-broadcast refusal")
    func consumedSwapQuoteLedgerAtomicConsumeAndRollback() async {
        let ledger = ConsumedSwapQuoteLedger()
        let quoteHash = String(repeating: "a", count: 64)
        let ephemeral = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        #expect(await ledger.consumeQuoteHash(quoteHash) == true)
        #expect(await ledger.consumeQuoteHash(quoteHash) == false)
        await ledger.releaseQuoteHash(quoteHash)
        #expect(await ledger.consumeQuoteHash(quoteHash) == true)

        #expect(await ledger.recordUsedEphemeralAddress(ephemeral) == true)
        #expect(await ledger.recordUsedEphemeralAddress(ephemeral) == false)
        await ledger.releaseEphemeralAddress(ephemeral)
        #expect(await ledger.recordUsedEphemeralAddress(ephemeral) == true)
    }

    // MARK: - 2. ModelDownload Non-Wedge on Arbitrary Error & Cancellation

    @Test("ModelDownload never wedges at .downloading on non-Fault error or CancellationError")
    @MainActor
    func modelDownloadNeverWedgesOnUnexpectedErrorOrCancellation() async throws {
        let root = try Self.makeTempDir("model-download")
        defer { try? FileManager.default.removeItem(at: root) }
        let bundle = root.appending(path: "bundle", directoryHint: .isDirectory)
        let support = root.appending(path: "support", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: bundle, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)

        let file = Manifest.Model.File(
            path: "weights.gguf",
            size: 1024,
            sha256: String(repeating: "b", count: 64),
            url: URL(string: "https://huggingface.co/example/model/resolve/main/weights.gguf")!)
        let model = Manifest.Model(name: "test-model", label: "Test", engine: .llama, memory: 0, files: [file])
        let manifest = Manifest(release: "0.9.6", build: "test", cloakMemory: 8 << 30, model: "other", answerModels: [model], pins: [])
        let layout = Layout(bundle: bundle, support: support)

        let dl = ModelDownload(model: model, manifest: manifest, layout: layout)
        dl.fetchOverride = { (_: Manifest.Model.File) in throw UnexpectedDownloadError() }
        dl.start()
        await dl.waitForWork()
        #expect(dl.state == ModelDownload.State.stopped(.failed(.other("unexpected non-Fault failure"))))

        dl.fetchOverride = { (_: Manifest.Model.File) in throw CancellationError() }
        dl.start()
        await dl.waitForWork()
        #expect(dl.state == ModelDownload.State.stopped(nil))
    }

    @Test("ModelDownload reports checkpointed bytes on paused parallel preallocated .part files instead of full sparse length")
    @MainActor
    func modelDownloadUsesParallelCheckpointBytesWhenPaused() async throws {
        let root = try Self.makeTempDir("model-download-ckpt")
        defer { try? FileManager.default.removeItem(at: root) }
        let bundle = root.appending(path: "bundle", directoryHint: .isDirectory)
        let support = root.appending(path: "support", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: bundle, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)

        let totalSize = 3_000_000
        let sha = String(repeating: "a", count: 64)
        let file = Manifest.Model.File(
            path: "model.safetensors", size: totalSize, sha256: sha,
            url: URL(string: "https://huggingface.co/example/model/resolve/main/model.safetensors")!)
        let model = Manifest.Model(name: "parallel-test", label: "Parallel Test", engine: .vmlx, memory: 0, files: [file])
        let manifest = Manifest(release: "0.9.6", build: "test", cloakMemory: 8 << 30, model: "other", answerModels: [model], pins: [])
        let layout = Layout(bundle: bundle, support: support)
        let folder = layout.model(model)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)

        // Preallocate .part to full size (matching Rust download_parallel_ranges set_len) with only 250_000 bytes completed.
        let partURL = folder.appending(path: "model.safetensors.part")
        FileManager.default.createFile(atPath: partURL.path, contents: nil)
        let fh = try FileHandle(forWritingTo: partURL)
        try fh.truncate(atOffset: UInt64(totalSize))
        try fh.close()
        let ckptJSON = """
        {"totalBytes":\(totalSize),"sha256":"\(sha)","segments":[{"start":0,"end":1499999,"completed":150000},{"start":1500000,"end":2999999,"completed":100000}]}
        """
        try Data(ckptJSON.utf8).write(to: folder.appending(path: "model.safetensors.part.json"))

        let dl = ModelDownload(model: model, manifest: manifest, layout: layout)
        #expect(dl.done == 250_000)
        #expect(dl.hasPartials)

        // Zero completed bytes in checkpoint still reports 0 done (not 3_000_000), while keeping hasPartials = true for Cancel.
        let zeroCkpt = """
        {"totalBytes":\(totalSize),"sha256":"\(sha)","segments":[{"start":0,"end":2999999,"completed":0}]}
        """
        try Data(zeroCkpt.utf8).write(to: folder.appending(path: "model.safetensors.part.json"))
        dl.refresh()
        #expect(dl.done == 0)
        #expect(dl.hasPartials)

        // Without .part.json (sequential single-stream fallback), falls back to .part file length.
        try FileManager.default.removeItem(at: folder.appending(path: "model.safetensors.part.json"))
        let fh2 = try FileHandle(forWritingTo: partURL)
        try fh2.truncate(atOffset: 400_000)
        try fh2.close()
        dl.refresh()
        #expect(dl.done == 400_000)
    }

    // MARK: - 3. DarkbloomMode enforceSecurityProfile Ordering

    @Test(.timeLimit(.minutes(1)))
    @MainActor
    func darkbloomEnforceSecurityProfileRoutesNetworkToLocalOnlyInsteadOfSkipping() async {
        let (events, emit) = AsyncThrowingStream.makeStream(of: DarkbloomSnapshot.self)
        defer { emit.finish() }

        actor Recorder {
            var actions: [DarkbloomAction] = []
            var startedArgs: [[String]] = []
            func recordAction(_ a: DarkbloomAction) -> DarkbloomSnapshot.Operation {
                actions.append(a)
                return DarkbloomSnapshot.Operation(id: "op-\(actions.count)", action: "stop", state: "running")
            }
            func recordRun(_ args: [String]) { startedArgs.append(args) }
        }
        let rec = Recorder()
        let model = DarkbloomSnapshot.Model(
            id: "ternary-bonsai-2-27b", displayName: "Ternary Bonsai 2 27B",
            sizeGb: 9.0, memoryGb: 10.0, downloaded: true, serving: true, loaded: true, eligible: true, network: true)
        let servingSnap = DarkbloomSnapshot(
            version: "0.10.19", linked: true, accountRevision: "rev-1", state: "running",
            models: [model], operations: [], memory: .init(totalGb: 48, pinBudgetGb: 32))

        let client = DarkbloomControlClient(
            state: { servingSnap },
            cloud: { DarkbloomCloudEarnings(linked: true, balanceMicroUsd: 0, lifetimeMicroUsd: 0, weekMicroUsd: 0, settledRecords: 0, earningsComplete: true) },
            endpointKey: { "local-key" },
            act: { action in await rec.recordAction(action) },
            events: { events })

        let parts = DarkbloomMode.Parts(
            systemFits: { true },
            cloakMemory: { 8 * 1_073_741_824 },
            find: { .ready(Darkbloom.Found(binary: URL(filePath: "/tmp/darkbloom"), version: "0.10.19", flags: ["--local", "--me-first", "--route", "--bind", "--model"], control: client, snapshot: servingSnap)) },
            discoverControl: { client },
            isDaemonAlive: { true },
            run: { _, args, _ in await rec.recordRun(args) },
            install: { _ in },
            capture: { _, _ in "" },
            readSetup: { _ in DarkbloomSetup() },
            fetchPricing: { nil },
            fetchCapabilities: { _ in [:] },
            hostSupports: { _ in true },
            openURL: { _ in },
            loadChosenModel: { nil },
            saveChosenModel: { _ in },
            qosPolicy: { .default },
            hostCondition: { ServingHostCondition(onBattery: false, thermal: .nominal, hour: 12) },
            pollInterval: .milliseconds(25),
            reconnectDelay: .milliseconds(25))

        let mode = DarkbloomMode(parts: parts)
        mode.open()
        let openDeadline = ContinuousClock.now + .seconds(15)
        while !mode.connected, ContinuousClock.now < openDeadline { try? await Task.sleep(for: .milliseconds(20)) }
        #expect(mode.connected)

        // Put Darkbloom into active network earning mode first.
        mode.setServingMode(.network)
        #expect(mode.alsoServe == true)
        #expect(mode.servingMode == .network)

        // Switching security profile to disallow network serving MUST detect `.network` BEFORE
        // clearing `alsoServe` and explicitly re-launch with `--local` (never leave network serving on).
        mode.enforceSecurityProfile(allowsNetworkServing: false)
        #expect(mode.alsoServe == false)
        #expect(mode.servingMode == .localOnly)
        let deadline = ContinuousClock.now + .seconds(15)
        while await !rec.startedArgs.contains(where: { $0.contains("--local") }), ContinuousClock.now < deadline {
            try? await Task.sleep(for: .milliseconds(20))
        }
        #expect(await rec.startedArgs.contains(where: { $0.contains("--local") }))
        mode.close()
    }

    // MARK: - 4. ExpiryGuard Non-Permanent Latch on Confirm Block / Failure

    @Test("ExpiryGuard does not burn attemptedExpiry when confirm is blocked or fails, and retries to success")
    @MainActor
    func expiryGuardDoesNotPermanentlyLatchOnConfirmBlockOrFailure() async {
        @MainActor final class Box {
            var confirmBlock: Payer.Block? = .needsFee
            var confirmNeedsAttention = false
            var confirmCalls = 0
            var cancelReviewCalls = 0
            var state: Payer.State = .ready
        }
        let day: TimeInterval = 24 * 60 * 60
        let now = Date(timeIntervalSince1970: 1_780_000_000)
        let expiry = now.addingTimeInterval(2 * day)
        let box = Box()

        let okEstimate = WithdrawalFeeEstimate(
            balanceWei: "10000000000000000", gasLimit: 250_000,
            expectedFeeWei: "1000000000000000", requiredFeeWei: "1500000000000000",
            feeReserveWei: "2000000000000000", shortfallWei: "0")

        let guardObj = ExpiryGuard(parts: ExpiryGuard.Parts(
            now: { now },
            sleep: { _ in true },
            autoWithdrawEnabled: { true },
            depositExpires: { expiry },
            payerState: { box.state },
            withdrawBlock: { nil },
            isBusy: { false },
            estimateWithdrawalFee: { okEstimate },
            quoteWithdrawal: { box.state = .withdrawing("quoted"); return true },
            withdrawalConfirmBlock: { box.confirmBlock },
            cancelReview: { box.cancelReviewCalls += 1; box.state = .ready },
            confirmWithdrawal: { box.confirmCalls += 1; return box.confirmNeedsAttention },
            syncNotifications: { _ in },
            notifyAttention: { _ in }))

        // Attempt 1: blocked at confirm gate (.needsFee) -> must NOT permanently burn attemptedExpiry.
        guardObj.handle(ExpiryGuard.Snapshot(expiry: expiry, autoWithdraw: true, state: .ready, paused: false))
        await guardObj.waitForAutoWithdraw()
        #expect(box.cancelReviewCalls == 1)
        #expect(box.confirmCalls == 0)
        #expect(guardObj.attemptedExpiry == nil)

        // Attempt 2: confirm gate clears, but confirmWithdrawal returns needsAttention=true (transient failure).
        box.confirmBlock = nil
        box.confirmNeedsAttention = true
        guardObj.handle(ExpiryGuard.Snapshot(expiry: expiry, autoWithdraw: true, state: .ready, paused: false, fundingBalanceWei: "5000000000000000"))
        await guardObj.waitForAutoWithdraw()
        #expect(box.confirmCalls == 1)
        #expect(guardObj.attemptedExpiry == nil)

        // Attempt 3: transient failure clears -> confirmWithdrawal succeeds (returns false) and latches attemptedExpiry.
        box.confirmNeedsAttention = false
        box.state = .ready
        guardObj.handle(ExpiryGuard.Snapshot(expiry: expiry, autoWithdraw: true, state: .ready, paused: false, fundingBalanceWei: "6000000000000000"))
        await guardObj.waitForAutoWithdraw()
        #expect(box.confirmCalls == 2)
        #expect(guardObj.attemptedExpiry == expiry)
    }

    // MARK: - 5. Zcash State Reducer & Non-Deadlocking SandboxedZcashTransport.stop()

    @Test("ZcashSessionStateReducer never wedges .pendingOutgoing, merges pending txids, and guards lock")
    func zcashSessionStateReducerResetsAndGuardsLock() {
        #expect(ZcashSessionStateReducer.outcomeAfterSendError(existingPending: [], newlyPersisted: [], online: true) == .ready)
        #expect(ZcashSessionStateReducer.outcomeAfterSendError(existingPending: [], newlyPersisted: [], online: false) == .offline)
        #expect(
            ZcashSessionStateReducer.outcomeAfterSendError(
                existingPending: ["tx-1"], newlyPersisted: ["tx-2", "tx-1"], online: true
            ) == .outcomeUnknown(txids: ["tx-1", "tx-2"]))
        #expect(!ZcashSessionStateReducer.shouldApplySyncResult(startedGen: 3, currentGen: 4, isLocked: false))
        #expect(!ZcashSessionStateReducer.shouldApplySyncResult(startedGen: 4, currentGen: 4, isLocked: true))
        #expect(ZcashSessionStateReducer.shouldApplySyncResult(startedGen: 4, currentGen: 4, isLocked: false))
    }

    @Test(.timeLimit(.minutes(1)))
    func sandboxedZcashTransportStopDoesNotDeadlockWhileSendLineBlocks() async throws {
        let dir = try Self.makeTempDir("zcash-stop")
        defer { try? FileManager.default.removeItem(at: dir) }
        let scriptURL = dir.appending(path: "stalled-worker.sh")
        let scriptBytes = Data("#!/bin/sh\nsleep 30\n".utf8)
        try scriptBytes.write(to: scriptURL)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: scriptURL.path)
        let sha = SHA256.hash(data: scriptBytes).map { String(format: "%02x", $0) }.joined()

        let transport = try SandboxedZcashTransport(binaryURL: scriptURL, expectedSHA256: sha, tunnel: nil, dataDirectory: dir)
        let sendTask = Task<Result<Data, any Error>, Never> {
            do { return .success(try await transport.sendLine(Data(#"{"op":"StartSync"}"#.utf8))) }
            catch { return .failure(error) }
        }
        try await Task.sleep(for: .milliseconds(80))
        let startedStop = ContinuousClock.now
        await transport.stop()
        let sendOutcome = await sendTask.value
        let elapsed = startedStop.duration(to: .now)
        #expect(elapsed < .seconds(5))
        if case .success = sendOutcome { Issue.record("Expected blocked sendLine to fail after stop()") }
        #expect(await !transport.isRunning)
    }

    // MARK: - 6. CrossRailQuoteState Stale-Quote Rejection & Expiry Enforcement

    @Test("CrossRailQuoteState rejects stale quotes, modified parameters, expired quotes, and expired permits")
    func crossRailQuoteStateRejectsStaleAndExpiredQuotes() {
        let p1 = CrossRailQuoteParams(origin: .arcUSDC, destination: .baseUSDC, amountText: "10.00", recipient: "0x1111111111111111111111111111111111111111")
        let p2 = CrossRailQuoteParams(origin: .arcUSDC, destination: .baseUSDC, amountText: "25.00", recipient: "0x1111111111111111111111111111111111111111")
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let permit = RelayBasePermitPayload(
            to: "0x2222222222222222222222222222222222222222",
            value: "10000000", validAfter: 0,
            validBefore: UInt64(now.timeIntervalSince1970) + 120,
            nonce: "0x" + String(repeating: "1", count: 64),
            api: "https://api.relay.link/execute/permits")
        let quote = RelayBridgeQuote(
            requestId: "req-1", originChainId: BridgeAsset.arcUSDC.chainID, destinationChainId: BridgeAsset.baseUSDC.chainID,
            executionKind: .baseEip3009Permit, depositAddress: nil, basePermit: permit,
            amountInAtomic: "10000000", amountInFormatted: "10.00", amountInSymbol: "USDC", amountInUsd: "10.00",
            amountOutFormatted: "9.95", amountOutSymbol: "USDC", amountOutUsd: "9.95",
            relayerFeeUsd: "0.04", gasFeeUsd: "0.01", timeEstimateSeconds: 3)

        // Stale quote arriving after user edited amount must be rejected.
        var state = CrossRailQuoteState.idle
        let staleID = state.beginQuoting(p1)
        state.invalidateIfInputsChanged(currentParams: p2)
        let acceptedStale = state.acceptQuote(quote, id: staleID, params: p1, now: now)
        #expect(!acceptedStale)
        #expect(state == .idle)

        // Fresh quote accepted for p1, then rejected if recipient/amount changes before confirm.
        let freshID = state.beginQuoting(p1)
        let acceptedFresh = state.acceptQuote(quote, id: freshID, params: p1, now: now)
        #expect(acceptedFresh)
        if case .failure(let reason) = state.beginExecuting(currentParams: p2, now: now.addingTimeInterval(5)) {
            #expect(reason == .inputsChanged)
        } else {
            Issue.record("Expected inputsChanged rejection")
        }

        // Expired quote (>60s old) is rejected.
        let id2 = state.beginQuoting(p1)
        let accepted2 = state.acceptQuote(quote, id: id2, params: p1, now: now)
        #expect(accepted2)
        if case .failure(let reason) = state.beginExecuting(currentParams: p1, now: now.addingTimeInterval(65)) {
            #expect(reason == .expired)
        } else {
            Issue.record("Expected expired rejection")
        }

        // Quote with expired EIP-3009/permit validBefore is rejected even within 60s window.
        let expiredPermit = RelayBasePermitPayload(
            to: permit.to, value: permit.value, validAfter: 0,
            validBefore: UInt64(now.timeIntervalSince1970) + 10,
            nonce: permit.nonce, api: permit.api)
        let expiringQuote = RelayBridgeQuote(
            requestId: "req-2", originChainId: BridgeAsset.arcUSDC.chainID, destinationChainId: BridgeAsset.baseUSDC.chainID,
            executionKind: .baseEip3009Permit, depositAddress: nil, basePermit: expiredPermit,
            amountInAtomic: "10000000", amountInFormatted: "10.00", amountInSymbol: "USDC", amountInUsd: "10.00",
            amountOutFormatted: "9.95", amountOutSymbol: "USDC", amountOutUsd: "9.95",
            relayerFeeUsd: "0.04", gasFeeUsd: "0.01", timeEstimateSeconds: 3)
        let id3 = state.beginQuoting(p1)
        let accepted3 = state.acceptQuote(expiringQuote, id: id3, params: p1, now: now)
        #expect(accepted3)
        if case .failure(let reason) = state.beginExecuting(currentParams: p1, now: now.addingTimeInterval(15)) {
            #expect(reason == .permitExpired)
        } else {
            Issue.record("Expected permitExpired rejection")
        }

        // Valid quote transitions cleanly into .executing bound to p1.
        let id4 = state.beginQuoting(p1)
        let accepted4 = state.acceptQuote(quote, id: id4, params: p1, now: now)
        #expect(accepted4)
        if case .success(let bound) = state.beginExecuting(currentParams: p1, now: now.addingTimeInterval(5)) {
            #expect(bound.params == p1 && bound.quote.requestId == "req-1")
            #expect(state.isExecuting)
        } else {
            Issue.record("Expected valid quote to enter .executing")
        }
    }

    // MARK: - 7. Conversation Mode Mutual-Exclusion Decoding

    @Test("Conversation init(from:) enforces mode mutual exclusion while normalizing false flags")
    func conversationInitFromEnforcesModeMutualExclusion() throws {
        let baseID = UUID().uuidString
        let validNormalized = Data("""
        {"id":"\(baseID)","created":0,"turns":[],"llama":true,"near":false,"token":false}
        """.utf8)
        let decodedLlama = try JSONDecoder().decode(Conversation.self, from: validNormalized)
        #expect(decodedLlama.mode == .llama && decodedLlama.near == nil && decodedLlama.token == nil)

        let invalidPayloads = [
            // Multiple active modes
            #"{"id":"\#(baseID)","created":0,"turns":[],"llama":true,"near":true}"#,
            #"{"id":"\#(baseID)","created":0,"turns":[],"llama":true,"token":true}"#,
            #"{"id":"\#(baseID)","created":0,"turns":[],"near":true,"token":true}"#,
            // Token metadata attached to local chat
            #"{"id":"\#(baseID)","created":0,"turns":[],"llama":true,"tokenProvider":"venice"}"#,
            // NEAR model attached without NEAR mode
            #"{"id":"\#(baseID)","created":0,"turns":[],"llama":true,"nearModel":"deepseek-v3"}"#,
        ]
        for json in invalidPayloads {
            #expect(throws: DecodingError.self) {
                _ = try JSONDecoder().decode(Conversation.self, from: Data(json.utf8))
            }
        }
    }

    // MARK: - 8. P1 Quarantines, Widget Dedup & PermissionCenter Holds

    @Test("PermissionCenter quarantines corrupt grants.json and revokeAll clears active budget holds")
    @MainActor
    func permissionCenterQuarantinesCorruptGrantsAndClearsHolds() throws {
        let dir = try Self.makeTempDir("perm-center")
        defer { try? FileManager.default.removeItem(at: dir) }
        try Data("{corrupt json".utf8).write(to: dir.appending(path: "grants.json"))

        let center = PermissionCenter(folder: dir)
        #expect(center.grants.isEmpty)
        #expect(center.lastPersistenceError != nil)
        let files = try FileManager.default.contentsOfDirectory(atPath: dir.path)
        #expect(files.contains { $0.hasPrefix("grants.corrupt-") })

        // Verify revokeAll clears active holds as well as revoking grants.
        let appID = UUID()
        let grant = center.grant(
            appID: appID, appName: "CLI", scopes: [.readLibraryFiles],
            allowedProfileCategories: [], inferenceBudgetMicroUSD: 1_000_000, duration: .oneHour)
        let reservation = center.reserveInferenceBudget(for: appID, maxMicroUSD: 600_000)
        if case .reserved = reservation {} else { Issue.record("Expected inference budget reservation") }
        #expect(center.activeInferenceBudgetRemainingMicroUSD(for: appID) == 400_000)
        center.revokeAll()
        #expect(center.activeGrants.isEmpty)
        #expect(center.grants.first(where: { $0.id == grant.id })?.revokedAt != nil)
    }

    @Test("ArcClaimedBurnsJournal and PrivateInboxStore quarantine corrupt JSON instead of wiping data")
    func journalsQuarantineCorruptFiles() throws {
        let dir = try Self.makeTempDir("journals")
        defer { try? FileManager.default.removeItem(at: dir) }

        let burnsURL = dir.appending(path: "arc-claimed-burns.json")
        try Data("NOT JSON".utf8).write(to: burnsURL)
        let burnsJournal = ArcClaimedBurnsJournal(file: burnsURL)
        let loaded = burnsJournal.loadChecked()
        #expect(loaded.corruption != nil && loaded.hashes.isEmpty)
        #expect(throws: Error.self) { try burnsJournal.save(["0xabc"]) }

        let inboxDir = dir.appending(path: "inbox", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: inboxDir, withIntermediateDirectories: true)
        try Data("NOT JSON".utf8).write(to: inboxDir.appending(path: "items.json"))
        let inbox = PrivateInboxStore(folder: inboxDir)
        #expect(throws: PrivateStoreError.self) {
            _ = try inbox.capture(body: "new note", source: .note)
        }
        let inboxFiles = try FileManager.default.contentsOfDirectory(atPath: inboxDir.path)
        #expect(inboxFiles.contains { $0.hasPrefix("items.corrupt-") })
    }

    @Test("WidgetBridge deduplicates duplicate Darwin + URL deliveries for the same command UUID")
    func widgetBridgeDeduplicatesCommandIDs() {
        let id = UUID()
        let url = WidgetBridge.actionURL(for: .newChat, id: id)
        let parsed = WidgetBridge.dispatchedCommand(from: url)
        #expect(parsed?.command == .newChat && parsed?.id == id)
        #expect(WidgetBridge.claimCommand(id: id) == true)
        #expect(WidgetBridge.claimCommand(id: id) == false)
    }

    @Test("LocalFolderRAGWatcher rapid watch/stop cycles complete cleanly without deadlock")
    func localFolderRAGWatcherRapidWatchStopNoDeadlock() throws {
        let dir = try Self.makeTempDir("rag-watcher")
        defer { try? FileManager.default.removeItem(at: dir) }
        let watcher = LocalFolderRAGWatcher()
        for _ in 0..<8 {
            watcher.watch(folders: [dir.path]) { _ in }
            watcher.stop()
        }
    }
}
