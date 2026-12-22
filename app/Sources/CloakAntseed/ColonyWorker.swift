import CloakControl
import Foundation
import Observation
import os
import Synchronization

// MARK: - Pool WebSocket Transport

public protocol ColonyPoolConnection: AnyObject, Sendable {
    func receive() async throws -> String
    func send(_ text: String) async throws
    func sendPing() async -> Bool
    func close()
}

public protocol ColonyPoolTransport: Sendable {
    func open(_ url: URL) -> any ColonyPoolConnection
}

private final class URLSessionColonyConnection: ColonyPoolConnection, @unchecked Sendable {
    private struct State {
        var closed = false
        var task: URLSessionWebSocketTask?
    }
    private final class StateBox: @unchecked Sendable {
        let lock = Mutex(State())
    }
    private let box = StateBox()
    private let readyTask: Task<URLSessionWebSocketTask, Error>

    init(session: URLSession, url: URL) {
        let stateBox = box
        readyTask = Task.detached(priority: .userInitiated) {
            try ColonyPlan.validateResolvedHostForConnection(url: url)
            try Task.checkCancellation()
            let ws = session.webSocketTask(with: url)
            ws.maximumMessageSize = 16 * 1024 * 1024
            let shouldCancel = stateBox.lock.withLock { s -> Bool in
                if s.closed { return true }
                s.task = ws
                return false
            }
            if shouldCancel {
                ws.cancel(with: .goingAway, reason: nil)
                throw CancellationError()
            }
            ws.resume()
            return ws
        }
    }

    private func activeTask() async throws -> URLSessionWebSocketTask {
        try await readyTask.value
    }

    func receive() async throws -> String {
        let task = try await activeTask()
        while true {
            switch try await task.receive() {
            case .string(let text): return text
            case .data(let data): if let text = String(data: data, encoding: .utf8) { return text }
            @unknown default: continue
            }
        }
    }

    func send(_ text: String) async throws {
        let task = try await activeTask()
        try await task.send(.string(text))
    }

    func sendPing() async -> Bool {
        guard let task = try? await activeTask() else { return false }
        return await withCheckedContinuation { cont in
            task.sendPing { err in cont.resume(returning: err == nil) }
        }
    }

    func close() {
        readyTask.cancel()
        let task = box.lock.withLock { s -> URLSessionWebSocketTask? in
            s.closed = true
            let t = s.task
            s.task = nil
            return t
        }
        task?.cancel(with: .goingAway, reason: nil)
    }
}

public struct URLSessionColonyTransport: ColonyPoolTransport {
    private static let session = URLSession.cloakEphemeralNoRedirect(requestTimeout: 30, resourceTimeout: 0)
    public init() {}
    public func open(_ url: URL) -> any ColonyPoolConnection {
        URLSessionColonyConnection(session: Self.session, url: url)
    }
}

// MARK: - Loopback Inference Client

public enum ColonyInferenceResult: Sendable {
    case buffered(status: Int, body: Data, usageJSON: Data?, counts: ColonyUsageParser.Counts)
    case streamed(status: Int, counts: ColonyUsageParser.Counts)
}

public protocol ColonyLocalInferenceClient: Sendable {
    func complete(
        baseURL: URL,
        requestBody: Data,
        stream: Bool,
        onSSEEvent: @escaping @Sendable (_ eventLine: String, _ usageJSON: Data?) async throws -> Void
    ) async throws -> ColonyInferenceResult
}

public struct LoopbackColonyInferenceClient: ColonyLocalInferenceClient {
    private static let session = URLSession.cloakEphemeralNoRedirect(requestTimeout: 300, resourceTimeout: 300, bypassProxies: true)
    public init() {}

    public func complete(
        baseURL: URL,
        requestBody: Data,
        stream: Bool,
        onSSEEvent: @escaping @Sendable (_ eventLine: String, _ usageJSON: Data?) async throws -> Void
    ) async throws -> ColonyInferenceResult {
        guard let host = baseURL.host, ColonyPlan.isLoopbackHost(host), baseURL.scheme?.lowercased() == "http" else {
            throw AntseedFailure("Invalid local model URL", detail: "Colony only forwards prompts to a loopback http:// server.")
        }
        let endpoint = baseURL.appending(path: "v1/chat/completions")
        var req = URLRequest(url: endpoint)
        req.httpMethod = "POST"
        req.timeoutInterval = 300
        req.setValue("application/json", forHTTPHeaderField: "content-type")
        req.httpBody = requestBody

        if !stream {
            let (data, http) = try await Self.session.cloakBoundedData(
                for: req,
                maxBytes: ColonyE2E.maxBufferedAnswerBytes + 1024
            )
            let (usageJSON, counts) = Self.extractUsage(from: data)
            return .buffered(status: http.statusCode, body: data, usageJSON: usageJSON, counts: counts)
        }

        let (bytes, resp) = try await Self.session.bytes(for: req)
        let status = (resp as? HTTPURLResponse)?.statusCode ?? 502
        let contentType = (resp as? HTTPURLResponse)?.value(forHTTPHeaderField: "content-type")?.lowercased() ?? ""
        if status != 200 || !contentType.contains("text/event-stream") {
            var buf = Data()
            for try await b in bytes {
                buf.append(b)
                if buf.count > ColonyE2E.maxBufferedAnswerBytes { break }
            }
            let (usageJSON, counts) = Self.extractUsage(from: buf)
            return .buffered(status: status, body: buf, usageJSON: usageJSON, counts: counts)
        }

        var latestCounts = ColonyUsageParser.Counts(prompt: 0, cached: 0, completion: 0)
        var lineBytes = Data()
        var totalStreamedBytes = 0
        for try await byte in bytes {
            try Task.checkCancellation()
            if byte == 0x0A {
                if lineBytes.last == 0x0D { lineBytes.removeLast() }
                let line = String(decoding: lineBytes, as: UTF8.self)
                lineBytes.removeAll(keepingCapacity: true)
                let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
                guard trimmed.hasPrefix("data:") else { continue }
                let payload = trimmed.dropFirst("data:".count).trimmingCharacters(in: .whitespaces)
                if payload == "[DONE]" {
                    try await onSSEEvent("data: [DONE]", nil)
                    continue
                }
                totalStreamedBytes += payload.utf8.count + 6
                if totalStreamedBytes > ColonyE2E.maxBufferedAnswerBytes {
                    throw AntseedFailure(
                        "Answer too large",
                        detail: "Local model streamed answer exceeded 15 MiB safety limit."
                    )
                }
                var usageData: Data?
                if let data = payload.data(using: .utf8) {
                    let (uData, parsed) = Self.extractUsage(from: data)
                    usageData = uData
                    if parsed.prompt > 0 || parsed.completion > 0 { latestCounts = parsed }
                }
                try await onSSEEvent("data: " + payload, usageData)
            } else {
                lineBytes.append(byte)
                if lineBytes.count > ColonyPlan.maxSSELineBytes {
                    throw AntseedFailure(
                        "SSE line too large",
                        detail: "Local model SSE event line exceeded 1 MiB safety limit."
                    )
                }
            }
        }
        return .streamed(status: status, counts: latestCounts)
    }

    private static func extractUsage(from data: Data) -> (Data?, ColonyUsageParser.Counts) {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let u = obj["usage"] as? [String: Any] else {
            return (nil, ColonyUsageParser.Counts(prompt: 0, cached: 0, completion: 0))
        }
        let uData = try? JSONSerialization.data(withJSONObject: u)
        return (uData, ColonyUsageParser.counts(u))
    }
}

// MARK: - Native Zero-App Colony Worker

@MainActor @Observable
public final class ColonyWorker {
    public enum Phase: Equatable {
        case idle, starting, connecting, waiting, sharing, paused, retrying, stopping, stopUnconfirmed, stopped, failed
    }
    public struct Event: Identifiable, Sendable {
        public let id: UUID
        public let date: Date
        public let text: String
        public init(id: UUID = UUID(), date: Date = Date(), text: String) {
            self.id = id
            self.date = date
            self.text = text
        }
    }
    public struct Session {
        public let plan: ColonyPlan, model: AntseedLocalModel
        public fileprivate(set) var address: String?, share: String?, poolSeller: String?
        public fileprivate(set) var checks = 0, free = 0, metered = 0
        public fileprivate(set) var events: [Event] = []
    }

    private static let savedPlan = "antseed.colony.plan", savedProcess = "antseed.colony.process"
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "antseed.colony")
    private let parts: AntseedMode.Parts
    private let defaults: UserDefaults?
    private let crypto: any ColonyCryptoClient
    private let transport: any ColonyPoolTransport
    private let inference: any ColonyLocalInferenceClient
    private let keyLoader: @Sendable (Bool) throws -> ColonyWorkerKeys
    private let chainFactory: @Sendable ([URL]) -> ColonyChainClient

    private var legacyProcess: AntseedProcess?
    private var keys: ColonyWorkerKeys?
    private var connection: (any ColonyPoolConnection)?
    private var connectionGeneration: UInt64 = 0
    private var userPaused = false
    private var receiveTask: Task<Void, Never>?
    private var pingTask: Task<Void, Never>?
    private var reconnectTask: Task<Void, Never>?
    private var statsPollTask: Task<Void, Never>?
    private var poolCodeTask: Task<Void, Never>?
    private var poolProbeTask: Task<Void, Never>?
    private var activeRequests: [String: Task<Void, Never>] = [:]
    var hasActiveRequests: Bool { !activeRequests.isEmpty }
    private var sentOutput = Set<String>()
    private var startedStreams = Set<String>()
    private var backoffSeconds: UInt64 = 1
    private var lastHeard = Date.distantPast
    private var launch: Task<Void, Never>?
    private var inquiry: Task<Void, Never>?
    private var stopping: Task<Void, Never>?
    private var activeWorkLeaseId: UInt64?
    public private(set) var activeLeaseBytes: UInt64?
    public private(set) var externalColony = ColonyExternalAppStatus()
    public private(set) var networkConflicts = ColonyNetworkConflictStatus()
    public private(set) var hostConditions = AntseedHostConditions()

    @ObservationIgnored private let gate = ColonyRequestGate()
    @ObservationIgnored private let ledger: ColonyPaymentLedger
    @ObservationIgnored private var prices: [String: ColonyServicePrice] = [:]
    @ObservationIgnored private var trustedChainId: UInt64?
    @ObservationIgnored private var trustedChannels: String?
    @ObservationIgnored private var channelDeposits: [String: UInt64] = [:]

    public var plan: ColonyPlan
    public private(set) var installation: AntseedFailure?
    public private(set) var checking = false
    public private(set) var phase = Phase.idle
    public private(set) var message: String?
    public private(set) var poolCodeVerdict: ColonyPoolCodeVerdict?
    public var poolContractUnverified: Bool { poolCodeVerdict?.isUnverifiedWarning ?? false }
    public private(set) var poolOffers: [ColonyOffer] = []
    public private(set) var poolIsFreePool = false
    public private(set) var lastProbedPool: String?
    public private(set) var probingPool = false
    public private(set) var probePoolError: String?
    public private(set) var reconnectAttempts = 0
    public private(set) var protection: ColonyProtectionStatus?
    public private(set) var workerAddress: String?
    public private(set) var linkedPayoutWallet: String?
    public private(set) var pendingPayoutLink: ColonyPayoutLink?
    public private(set) var payoutLinkError: String?
    public private(set) var linkingPayout = false
    public private(set) var session: Session?
    public private(set) var estimate: ColonyEstimate?
    public private(set) var estimateProblem: String?
    public var reading: Bool { inquiry != nil }
    public private(set) var cancellingReport = false
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private var breakUIForceActive = false
    #endif
    public var active: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if breakUIForceActive { return true }
        #endif
        return launch != nil || connection != nil || reconnectTask != nil || legacyProcess != nil || stopping != nil
    }
    /// Always true when worker key is ready: built natively into Cloak.app (zero external app / Node.js).
    public var installed: Bool { installation == nil }

    init(
        parts: AntseedMode.Parts,
        defaults: UserDefaults?,
        crypto: any ColonyCryptoClient = LiveColonyCryptoClient(),
        transport: any ColonyPoolTransport = URLSessionColonyTransport(),
        inference: any ColonyLocalInferenceClient = LoopbackColonyInferenceClient(),
        keyLoader: (@Sendable (Bool) throws -> ColonyWorkerKeys)? = nil,
        chainFactory: (@Sendable ([URL]) -> ColonyChainClient)? = nil
    ) {
        self.parts = parts
        self.defaults = defaults
        self.crypto = crypto
        self.transport = transport
        self.inference = inference
        self.keyLoader = keyLoader ?? { signed in try ColonyWorkerKeys.loadOrCreate(signed: signed, crypto: crypto) }
        self.chainFactory = chainFactory ?? { urls in ColonyChainClient(rpcURLs: urls, timeout: 4, crypto: crypto) }
        self.ledger = ColonyPaymentLedger(file: defaults != nil ? Self.defaultLedgerURL() : nil)
        plan = defaults?.data(forKey: Self.savedPlan).flatMap { try? JSONDecoder().decode(ColonyPlan.self, from: $0) } ?? ColonyPlan()

        // Reap any legacy Node worker process left from an older Cloak version.
        if let data = defaults?.data(forKey: Self.savedProcess),
           let saved = try? JSONDecoder().decode(AntseedProcess.self, from: data), parts.isAlive(saved) {
            legacyProcess = saved
            phase = .stopUnconfirmed
            Task { await stop(reason: "Stopped legacy external worker from a previous Cloak version.") }
        } else {
            defaults?.removeObject(forKey: Self.savedProcess)
        }
    }

    public static func needsRecovery(in defaults: UserDefaults) -> Bool { defaults.data(forKey: savedProcess) != nil }

    private static func defaultLedgerURL() -> URL? {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first?
            .appending(path: "RegentsCloak/colony/payments.json")
    }

    private func releaseWorkLeaseIfHeld(expectedLeaseId: UInt64? = nil) {
        guard let leaseId = activeWorkLeaseId else { return }
        if let expectedLeaseId, expectedLeaseId != leaseId { return }
        activeWorkLeaseId = nil
        activeLeaseBytes = nil
        parts.releaseWorkLease(leaseId)
    }

    public func refreshEnvironmentDiagnostics(model: AntseedLocalModel? = nil) {
        externalColony = parts.detectExternalColony()
        networkConflicts = parts.detectNetworkConflicts()
        let activeModel = model ?? session?.model
        let required = ColonyMemorySizing.estimatedLeaseBytes(
            service: plan.trimmedService,
            pin: plan.trimmedPin,
            modelName: activeModel?.model ?? "",
            managedByCloak: activeModel?.isManagedByCloak == true
        )
        hostConditions = parts.sampleHostConditions(required)
    }

    /// Evaluates thermal, low-power, and battery safety guards while actively sharing.
    public func enforceHostSafetyGuard() {
        guard phase == .sharing else { return }
        if hostConditions.thermalSeriousOrCritical && hostConditions.pauseOnHighThermal {
            pause()
            message = "Paused sharing automatically because Mac thermal pressure is high. Resume once cooled."
        } else if hostConditions.lowPowerMode {
            pause()
            message = "Paused sharing automatically because Low Power Mode is active."
        } else if !hostConditions.ramHeadroomSufficient {
            pause()
            message = "Paused sharing automatically because unified memory headroom is low."
        }
    }

    public func scrubbedDiagnosticReport(
        externalLogURL: URL? = ColonyEnvironmentDiagnostics.defaultExternalColonyLogURL
    ) -> String {
        ColonyEnvironmentDiagnostics.buildScrubbedDiagnosticReport(worker: self, externalLogURL: externalLogURL)
    }

    /// Initializes or verifies the built-in Colony worker identity (zero external binary checks).
    public func checkInstallation() async {
        guard !checking else { return }
        checking = true
        defer { checking = false }
        refreshEnvironmentDiagnostics()
        _ = ensureKeysReady()
    }

    @discardableResult
    private func ensureKeysReady() -> ColonyWorkerKeys? {
        if let keys { return keys }
        let id = ColonyAttestation.codeIdentity()
        do {
            let loaded = try keyLoader(id.teamId != nil)
            self.keys = loaded
            self.workerAddress = loaded.address
            self.protection = ColonyAttestation.inspectProtection(keyAppBound: loaded.appBound, engineConfidential: false)
            self.installation = nil
            return loaded
        } catch {
            self.installation = AntseedFailure("Keychain unavailable", detail: error.localizedDescription)
            return nil
        }
    }

    private func savePlan(_ selection: ColonyPlan? = nil) {
        defaults?.set(try? JSONEncoder().encode(selection ?? plan.trimmed()), forKey: Self.savedPlan)
    }

    /// Imports validated pool settings from an Antseed `.command` Join file without running shell commands.
    @discardableResult
    public func importJoinCommand(_ text: String) -> String? {
        switch ColonyPlan.parseJoinCommand(text) {
        case .failure(let err):
            return err.localizedDescription
        case .success(let imported):
            applyJoinImport(imported)
            return nil
        }
    }

    /// Imports validated pool settings from raw `.command`/`.sh`/`.txt` or `.zip` Join file bytes.
    @discardableResult
    public func importJoinFileData(_ data: Data) -> String? {
        switch ColonyPlan.parseJoinFileData(data) {
        case .failure(let err):
            return err.localizedDescription
        case .success(let imported):
            applyJoinImport(imported)
            return nil
        }
    }

    private func applyJoinImport(_ imported: ColonyJoinImport) {
        if let pool = imported.pool { plan.pool = pool }
        if let svc = imported.service { plan.service = svc }
        if let pin = imported.pin { plan.pin = pin }
        if let rpc = imported.rpcURL { plan.customRPC = rpc }
        if let ch = imported.channelsOverride { plan.channelsOverride = ch }
        if let chain = imported.chain { plan.chain = chain }
        if let free = imported.freePerHour { plan.freePerHour = free }
        savePlan()
    }

    public func applyOffer(_ offer: ColonyOffer) {
        plan.service = offer.service
        plan.pin = offer.model
        savePlan()
    }

    private func receiveWithTimeout(_ conn: any ColonyPoolConnection, timeout: Duration) async throws -> String {
        let timedOut = Mutex(false)
        let timeoutFailure = AntseedFailure(
            "Pool timed out",
            detail: "The pool did not answer within \(timeout.components.seconds) seconds."
        )
        do {
            return try await withThrowingTaskGroup(of: String.self) { group in
                group.addTask { try await conn.receive() }
                group.addTask {
                    try await Task.sleep(for: timeout)
                    timedOut.withLock { $0 = true }
                    conn.close()
                    throw timeoutFailure
                }
                guard let first = try await group.next() else {
                    throw AntseedFailure("Pool closed", detail: "Connection ended before answering.")
                }
                group.cancelAll()
                return first
            }
        } catch {
            if timedOut.withLock({ $0 }) {
                throw timeoutFailure
            }
            throw error
        }
    }

    /// Clears cached pool offer metadata if the user edited the pool URL away from the last probed pool.
    public func clearStalePoolProbeIfNeeded() {
        guard let probed = lastProbedPool else { return }
        let current = ColonyPlan.normalizedPoolURL(plan.trimmedPool)
        if current != probed {
            poolOffers = []
            poolIsFreePool = false
            lastProbedPool = nil
            probePoolError = nil
        }
    }

    private func awaitChallengeFrame(
        _ conn: any ColonyPoolConnection,
        timeout: Duration
    ) async throws -> (pool: String, nonce: String, seller: String?)? {
        let text = try await receiveWithTimeout(conn, timeout: timeout)
        guard !Task.isCancelled, parts.allowsCloud(), parts.allowsServing(),
              let frame = decodeJSONObject(text),
              frame["t"] as? String == "challenge",
              let pool = frame["pool"] as? String,
              let nonce = frame["nonce"] as? String else { return nil }
        return (pool, nonce, frame["seller"] as? String)
    }

    private func decodeJSONObject(_ text: String) -> [String: Any]? {
        text.data(using: .utf8).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
    }

    /// Briefly connects with `services: []` to inspect which pinned models and pricing the pool advertises.
    public func probePoolOffers() {
        guard !active, !probingPool else { return }
        if !parts.allowsCloud() || !parts.allowsServing() {
            probePoolError = "Choose All modes in Settings with Offline Session off to inspect a pool."
            return
        }
        if let prob = plan.poolProblem {
            probePoolError = prob
            return
        }
        guard let url = URL(string: plan.trimmedPool) else {
            probePoolError = "Enter a valid wss:// pool address first."
            return
        }
        guard let workerKeys = ensureKeysReady() else {
            probePoolError = installation?.detail ?? installation?.words ?? "Built-in Colony worker identity is unavailable."
            return
        }
        let targetNormalized = ColonyPlan.normalizedPoolURL(plan.trimmedPool)
        refreshEnvironmentDiagnostics()
        probingPool = true
        probePoolError = nil
        let timeout = parts.colonyProbeTimeout
        poolProbeTask?.cancel()
        poolProbeTask = Task { [weak self] in
            defer {
                self?.probingPool = false
                self?.poolProbeTask = nil
            }
            guard let self else { return }
            let conn = self.transport.open(url)
            defer { conn.close() }
            do {
                guard let ch = try await self.awaitChallengeFrame(conn, timeout: timeout), let seller = ch.seller else {
                    if !Task.isCancelled { self.probePoolError = "Pool did not return a valid handshake challenge." }
                    return
                }
                let hello = try self.buildHelloFrame(
                    pool: ch.pool, nonce: ch.nonce, seller: seller,
                    services: [], pin: "", serveFree: false, keys: workerKeys
                )
                guard let encoded = self.encodeJSON(hello) else { return }
                try await conn.send(encoded)
                let welcomeText = try await self.receiveWithTimeout(conn, timeout: timeout)
                guard !Task.isCancelled, self.parts.allowsCloud(), self.parts.allowsServing(),
                      let wFrame = self.decodeJSONObject(welcomeText),
                      wFrame["t"] as? String == "welcome" else {
                    if !Task.isCancelled { self.probePoolError = "Pool did not return a welcome catalog." }
                    return
                }
                guard ColonyPlan.normalizedPoolURL(self.plan.trimmedPool) == targetNormalized else { return }
                let pins = wFrame["models"] as? [String: String] ?? [:]
                let rawPrices = ((wFrame["prices"] as? [String: Any]) ?? [:]).compactMapValues(ColonyServicePrice.init)
                self.lastProbedPool = targetNormalized
                self.poolOffers = ColonyOffer.offers(from: pins)
                self.poolIsFreePool = !rawPrices.isEmpty && rawPrices.values.allSatisfy { !$0.isChargeable }
                if self.poolIsFreePool && self.plan.freePerHour == 0 { self.plan.freePerHour = 120 }
            } catch {
                if !Task.isCancelled {
                    self.probePoolError = (error as? AntseedFailure).map { $0.detail ?? $0.words }
                        ?? "Could not inspect pool: \(error.localizedDescription)"
                }
            }
        }
    }

    public func cancelPoolProbe() {
        poolProbeTask?.cancel()
        poolProbeTask = nil
        probingPool = false
    }

    public func readiness(model: AntseedLocalModel?) -> String? {
        if !parts.allowsCloud() || !parts.allowsServing() { return "Choose All modes in Settings to share." }
        if checking { return "Preparing built-in Colony identity…" }
        if let issue = installation { return issue.detail ?? issue.words }
        if let collision = externalColony.collisionNotice { return collision }
        return plan.problem(model: model)
    }

    public func start(model: AntseedLocalModel) {
        refreshEnvironmentDiagnostics(model: model)
        guard !active, readiness(model: model) == nil else { return }
        cancelEstimate()
        cancelPoolProbe()
        let selection = plan.trimmed()
        plan = selection
        phase = .starting
        userPaused = false
        reconnectAttempts = 0
        message = nil
        poolCodeVerdict = nil
        if lastProbedPool != ColonyPlan.normalizedPoolURL(selection.pool) {
            poolIsFreePool = false
        }
        linkedPayoutWallet = nil
        payoutLinkError = nil

        let requiredLeaseBytes = ColonyMemorySizing.estimatedLeaseBytes(
            service: selection.service,
            pin: selection.pin,
            modelName: model.model,
            managedByCloak: model.isManagedByCloak
        )

        launch = Task {
            defer {
                launch = nil
                if phase == .starting && connection == nil && stopping == nil {
                    phase = session == nil ? .idle : .stopped
                }
            }
            await inquiry?.value
            guard !Task.isCancelled else { return }
            guard let workerKeys = ensureKeysReady() else {
                fail(installation?.detail ?? "Could not initialize built-in Colony worker key.")
                return
            }
            let liveExt = parts.detectExternalColony()
            externalColony = liveExt
            if let collision = liveExt.collisionNotice {
                fail(collision)
                return
            }
            let leaseId: UInt64
            switch await parts.acquireWorkLease(requiredLeaseBytes) {
            case .success(let id):
                if Task.isCancelled {
                    parts.releaseWorkLease(id)
                    return
                }
                activeWorkLeaseId = id
                activeLeaseBytes = requiredLeaseBytes
                leaseId = id
            case .failure(let denial):
                fail(denial.message)
                return
            }
            let models = await parts.localModels()
            guard !Task.isCancelled else {
                releaseWorkLeaseIfHeld(expectedLeaseId: leaseId)
                return
            }
            guard parts.allowsCloud(), parts.allowsServing(), selection == plan.trimmed(), models.contains(model) else {
                releaseWorkLeaseIfHeld(expectedLeaseId: leaseId)
                fail("Setup changed. Refresh your models and check your privacy mode.")
                return
            }
            savePlan(selection)
            gate.reset()
            prices = [:]
            trustedChainId = nil
            trustedChannels = nil
            channelDeposits = [:]
            session = Session(plan: selection, model: model, address: workerKeys.address)
            estimate = nil
            estimateProblem = nil
            backoffSeconds = 1
            let leaseText = ColonyMemorySizing.formattedGiB(requiredLeaseBytes)
            record("Built-in Colony worker ready (\(workerKeys.address.prefix(10))… · \(leaseText) lease). Connecting to pool.")
            openPoolSocket()
        }
    }

    private func sendServiceUpdate(
        _ payload: [String: Any], expectedPhase: Phase, lostReason: String, on conn: any ColonyPoolConnection
    ) {
        let gen = connectionGeneration
        Task { [weak self] in
            guard let self else { return }
            if !(await self.send(payload, on: conn, generation: gen)),
               self.connectionGeneration == gen, self.phase == expectedPhase {
                self.scheduleReconnect(reason: lostReason)
            }
        }
    }

    public func pause() {
        guard phase == .sharing || phase == .connecting || phase == .waiting || phase == .retrying else { return }
        userPaused = true
        guard phase == .sharing, let conn = connection else {
            record("Will stay paused once connected to the pool.")
            return
        }
        phase = .paused
        record("Paused sharing (withdrew service from pool without disconnecting).")
        sendServiceUpdate(
            ["t": "services", "services": [String]()],
            expectedPhase: .paused, lostReason: "Lost connection while pausing. Reconnecting paused…", on: conn
        )
    }

    public func resume() {
        guard phase == .paused, let conn = connection, let session else { return }
        guard parts.allowsCloud(), parts.allowsServing() else {
            Task { await stop(reason: "Privacy mode changed. Choose All modes to share again.") }
            return
        }
        userPaused = false
        phase = .sharing
        record("Resumed sharing \(session.plan.service).")
        var payload: [String: Any] = ["t": "services", "services": [session.plan.service]]
        if !session.plan.pin.isEmpty { payload["models"] = [session.plan.service: session.plan.pin] }
        sendServiceUpdate(
            payload, expectedPhase: .sharing, lostReason: "Lost connection while resuming. Reconnecting…", on: conn
        )
    }

    public func reap() {
        guard let legacy = legacyProcess, !parts.isAlive(legacy) else { return }
        legacyProcess = nil
        releaseWorkLeaseIfHeld()
        defaults?.removeObject(forKey: Self.savedProcess)
        if phase == .stopping || phase == .stopUnconfirmed {
            if phase == .stopUnconfirmed { message = nil }
            phase = .stopped
            record("Legacy worker stopped.")
        }
    }

    public func stop(reason: String? = nil, expectedLeaseId: UInt64? = nil) async {
        if let expectedLeaseId, activeWorkLeaseId != expectedLeaseId {
            // Do not stop a newer or unrelated lease when a stale preemption callback fires.
            return
        }
        let pending = inquiry
        cancelEstimate()
        cancelPoolProbe()
        if let reason, stopping != nil { message = reason }
        if active && stopping == nil {
            phase = .stopping
            userPaused = false
            reconnectAttempts = 0
            message = reason
            connectionGeneration &+= 1
            launch?.cancel()
            stopping = Task {
                defer { stopping = nil }
                await finishStop(expectedLeaseId: expectedLeaseId)
            }
        }
        await stopping?.value
        await pending?.value
        if !active && activeRequests.isEmpty && connection == nil {
            releaseWorkLeaseIfHeld(expectedLeaseId: expectedLeaseId)
        }
    }

    /// Stops Colony worker and returns `true` ONLY when every active inference request, WebSocket,
    /// and any legacy child process have cleanly terminated and the MemoryGovernor lease is released.
    public func stopAndConfirm(reason: String? = nil, expectedLeaseId: UInt64? = nil) async -> Bool {
        if let expectedLeaseId, activeWorkLeaseId != expectedLeaseId {
            return true
        }
        await stop(reason: reason, expectedLeaseId: expectedLeaseId)
        if let legacy = legacyProcess, parts.isAlive(legacy) { return false }
        if !active && activeRequests.isEmpty && connection == nil {
            releaseWorkLeaseIfHeld(expectedLeaseId: expectedLeaseId)
            return true
        }
        return false
    }

    private func finishStop(expectedLeaseId: UInt64? = nil) async {
        await launch?.value
        if let legacy = legacyProcess {
            await parts.stop(legacy, .seconds(3))
            guard legacyProcess == legacy else { return }
            reap()
            if legacyProcess != nil {
                phase = .stopUnconfirmed
                message = "The legacy worker is still running. Retry Stop before leaving Cloak."
                return
            }
        }

        if let conn = connection, let withdraw = encodeJSON(["t": "services", "services": [String]()]) {
            try? await conn.send(withdraw)
        }
        await teardownConnectionAndDrainRequests()
        releaseWorkLeaseIfHeld(expectedLeaseId: expectedLeaseId)
        phase = .stopped
        record("Worker stopped.")
    }

    private func clearTask(_ task: inout Task<Void, Never>?) {
        task?.cancel()
        task = nil
    }

    private func cancelConnectionTasks(includeReconnect: Bool = true, includePoolCode: Bool = false) {
        if includeReconnect { clearTask(&reconnectTask) }
        clearTask(&pingTask)
        clearTask(&statsPollTask)
        if includePoolCode { clearTask(&poolCodeTask) }
        clearTask(&receiveTask)
    }

    private func resetRequestTracking() {
        activeRequests.removeAll()
        sentOutput.removeAll()
        startedStreams.removeAll()
        ledger.connectionEnded()
        gate.reset()
    }

    private func teardownConnectionAndDrainRequests() async {
        connectionGeneration &+= 1
        cancelConnectionTasks(includePoolCode: true)

        let inFlight = Array(activeRequests.values)
        for t in inFlight { t.cancel() }
        for t in inFlight { await t.value }
        resetRequestTracking()

        let oldConn = connection
        connection = nil
        oldConn?.close()
    }

    // MARK: - WebSocket Loop

    private func openPoolSocket() {
        guard let session, let url = URL(string: session.plan.pool) else {
            fail("Invalid pool URL.")
            return
        }
        cancelConnectionTasks()
        connection?.close()

        connectionGeneration &+= 1
        let gen = connectionGeneration
        let conn = transport.open(url)
        connection = conn
        lastHeard = .now
        if phase != .retrying { phase = .connecting }

        receiveTask = Task { [weak self] in
            while !Task.isCancelled {
                do {
                    let text = try await conn.receive()
                    guard let self, self.connectionGeneration == gen else { return }
                    self.lastHeard = .now
                    await self.handleFrame(text, connection: conn, generation: gen)
                } catch {
                    guard let self, self.connectionGeneration == gen else { return }
                    if self.phase != .stopping && self.phase != .stopped {
                        self.scheduleReconnect(reason: "Connection lost. Retrying…")
                    }
                    return
                }
            }
        }

        pingTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                guard let self, self.connectionGeneration == gen, self.connection === conn else { return }
                if Date().timeIntervalSince(self.lastHeard) >= 45 {
                    self.scheduleReconnect(reason: "Pool silent for 45s. Reconnecting…")
                    return
                }
                if await conn.sendPing(), self.connectionGeneration == gen {
                    self.lastHeard = .now
                }
            }
        }
    }

    private func scheduleReconnect(reason: String) {
        guard phase != .stopping && phase != .stopped else { return }
        connectionGeneration &+= 1
        cancelConnectionTasks(includeReconnect: false)
        for t in activeRequests.values { t.cancel() }
        resetRequestTracking()
        connection?.close()
        connection = nil

        session?.share = nil
        phase = .retrying
        reconnectAttempts += 1
        message = "\(reason) (attempt \(reconnectAttempts))"
        record(reason)
        let delay = backoffSeconds
        backoffSeconds = min(backoffSeconds * 2, 60)
        reconnectTask?.cancel()
        reconnectTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            guard !Task.isCancelled, let self, self.phase == .retrying else { return }
            self.reconnectTask = nil
            guard self.parts.allowsCloud(), self.parts.allowsServing() else {
                await self.stop(reason: "Privacy mode changed. Choose All modes to share again.")
                return
            }
            let ext = self.parts.detectExternalColony()
            self.externalColony = ext
            if let collision = ext.collisionNotice {
                await self.stop(reason: collision)
                return
            }
            self.networkConflicts = self.parts.detectNetworkConflicts()
            self.openPoolSocket()
        }
    }

    private func send(_ frame: [String: Any], on conn: any ColonyPoolConnection, generation: UInt64) async -> Bool {
        guard !Task.isCancelled, connectionGeneration == generation, connection === conn,
              let text = encodeJSON(frame) else { return false }
        do {
            try await conn.send(text)
            return true
        } catch {
            return false
        }
    }

    private func sendResponseStart(
        id: String, status: Int, contentType: String, on conn: any ColonyPoolConnection, generation: UInt64
    ) async -> Bool {
        await send(
            ["t": "response-start", "id": id, "status": status, "headers": ["content-type": contentType]],
            on: conn, generation: generation
        )
    }

    private func sendResponseError(
        id: String, message: String, on conn: any ColonyPoolConnection, generation: UInt64
    ) async {
        _ = await send(["t": "response-error", "id": id, "message": message], on: conn, generation: generation)
    }

    nonisolated private static func parseUsageObject(_ data: Data?) -> [String: Any]? {
        data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
    }

    // MARK: - Protocol Handling

    private func buildHelloFrame(
        pool: String, nonce: String, seller: String, services: [String],
        pin: String, serveFree: Bool, keys workerKeys: ColonyWorkerKeys
    ) throws -> [String: Any] {
        let report = ColonyAttestation.inspectProtection(keyAppBound: workerKeys.appBound, engineConfidential: false)
        protection = report
        let authSig = try crypto.personalSignUTF8(
            privateKeyHex: workerKeys.privateKeyHex,
            message: ColonyE2E.workerAuthMessage(pool: pool, nonce: nonce)
        )
        let expires = Int(Date().timeIntervalSince1970) + 24 * 3600
        let certSig = try crypto.personalSignUTF8(
            privateKeyHex: workerKeys.privateKeyHex,
            message: ColonyE2E.keyCertificateMessage(
                pool: seller,
                keyHex: workerKeys.encryptionKeyHex,
                expires: expires,
                attestationKeyHex: workerKeys.attestationKeyHex
            )
        )
        let attestation = try ColonyAttestation.attest(
            report, nonce: nonce, worker: workerKeys.address,
            keyHex: workerKeys.encryptionKeyHex, signer: workerKeys.attestation
        )
        var hello: [String: Any] = [
            "t": "hello",
            "address": workerKeys.address,
            "signature": authSig,
            "services": services,
            "maxConcurrency": ColonyRequestGate.maxConcurrency,
            "serveFree": serveFree,
            "encryption": [
                "key": workerKeys.encryptionKeyHex,
                "expires": expires,
                "certificate": certSig,
                "attestationKey": workerKeys.attestationKeyHex,
            ],
            "attestation": attestation,
            "agent": "regents-cloak/0.11",
        ]
        if let first = services.first, !pin.isEmpty {
            hello["models"] = [first: pin]
        }
        return hello
    }

    private func handleFrame(_ text: String, connection conn: any ColonyPoolConnection, generation gen: UInt64) async {
        guard phase != .stopping, phase != .stopped, connectionGeneration == gen, connection === conn else { return }
        guard let data = text.data(using: .utf8),
              let frame = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let type = frame["t"] as? String else { return }

        switch type {
        case "challenge":
            guard let pool = frame["pool"] as? String,
                  let nonce = frame["nonce"] as? String,
                  let seller = frame["seller"] as? String,
                  let session, let workerKeys = keys else { return }
            phase = .waiting
            self.session?.poolSeller = seller
            startPoolCodeVerification(poolSeller: seller, rpcs: session.plan.resolvedRPCURLs, generation: gen)
            do {
                let offered = userPaused ? [] : [session.plan.service]
                let hello = try buildHelloFrame(
                    pool: pool, nonce: nonce, seller: seller,
                    services: offered, pin: session.plan.pin,
                    serveFree: session.plan.freePerHour > 0, keys: workerKeys
                )
                _ = await send(hello, on: conn, generation: gen)
            } catch {
                await stop(reason: "Could not sign pool handshake: \(error.localizedDescription)")
            }

        case "welcome":
            guard let session else { return }
            backoffSeconds = 1
            reconnectAttempts = 0
            let acceptedPresent = frame["accepted"] != nil
            let accepted = frame["accepted"] as? [String] ?? []
            let rejected = frame["rejected"] as? [String] ?? []
            let bps = frame["workerShareBps"] as? Int ?? 0
            prices = ((frame["prices"] as? [String: Any]) ?? [:]).compactMapValues(ColonyServicePrice.init)
            if let pins = frame["models"] as? [String: String] {
                lastProbedPool = ColonyPlan.normalizedPoolURL(session.plan.pool)
                poolOffers = ColonyOffer.offers(from: pins)
            }
            let servicePrice = prices[session.plan.service]
            poolIsFreePool = servicePrice.map { !$0.isChargeable } ?? false
            let refusedExplicitly = rejected.contains(session.plan.service)
                || (!accepted.isEmpty && !accepted.contains(session.plan.service))
                || (acceptedPresent && accepted.isEmpty)
            if !userPaused && refusedExplicitly {
                await stop(
                    reason: "Pool declined \(session.plan.service). Confirm the service name, model revision, and free request limit."
                )
                return
            }
            let pct = Double(bps) / 100.0
            let shareText = pct.truncatingRemainder(dividingBy: 1) == 0 ? String(Int(pct)) : String(format: "%.2f", pct)
            let wasSharing = phase == .sharing
            self.session?.share = shareText
            phase = userPaused ? .paused : .sharing
            if poolIsFreePool && session.plan.freePerHour == 0 {
                message = "This pool prices \(session.plan.service) at $0 (Free pool), while Free requests is 0/hr. "
                    + "Stop, raise Free requests above 0, and restart to serve buyer traffic."
            } else {
                message = nil
            }
            if !wasSharing { record("Joined pool (\(shareText)% share) · E2EE v3 active.") }
            _ = await send(["t": "stats-request", "id": UUID().uuidString], on: conn, generation: gen)
            startStatsPolling(connection: conn, generation: gen)

        case "request":
            guard let id = frame["id"] as? String else { return }
            let refusal: String? = if phase != .sharing || userPaused {
                "Worker is paused or not sharing"
            } else if ledger.awaitingDelivery(id) {
                "Duplicate request id"
            } else {
                gate.reserve(id)
            }
            if let refusal {
                await sendResponseError(id: id, message: refusal, on: conn, generation: gen)
                return
            }
            activeRequests[id] = Task { [weak self] in
                guard let self else { return }
                await self.serveRequest(frame, id: id, connection: conn, generation: gen)
                if self.connectionGeneration == gen {
                    self.gate.release(id)
                    self.activeRequests.removeValue(forKey: id)
                }
            }

        case "attest":
            guard let nonce = frame["nonce"] as? String, let workerKeys = keys else { return }
            let report = ColonyAttestation.inspectProtection(keyAppBound: workerKeys.appBound, engineConfidential: false)
            protection = report
            if let att = try? ColonyAttestation.attest(
                report, nonce: nonce, worker: workerKeys.address, keyHex: workerKeys.encryptionKeyHex, signer: workerKeys.attestation
            ) {
                _ = await send(["t": "attestation", "attestation": att], on: conn, generation: gen)
            }

        case "cancel":
            if let id = frame["id"] as? String {
                activeRequests.removeValue(forKey: id)?.cancel()
                ledger.cancelled(id)
            }

        case "delivered":
            if let id = frame["id"] as? String {
                ledger.delivered(id, running: activeRequests[id] != nil)
            }

        case "stats":
            if let raw = frame["stats"] as? [String: Any], let report = ColonyEstimate(poolStats: raw) {
                estimate = report
                estimateProblem = nil
            }

        case "error":
            let msg = frame["message"] as? String ?? "Pool reported an error."
            await stop(reason: "Pool error: \(msg)")

        default:
            break
        }
    }

    private func startPoolCodeVerification(poolSeller: String, rpcs: [URL], generation gen: UInt64) {
        poolCodeTask?.cancel()
        poolCodeVerdict = .checking
        let chain = chainFactory(rpcs)
        let workerAddr = workerAddress
        poolCodeTask = Task { [weak self] in
            let verdict = await chain.poolCodeVerdict(pool: poolSeller)
            guard !Task.isCancelled, let self,
                  self.connectionGeneration == gen,
                  self.session?.poolSeller?.lowercased() == poolSeller.lowercased() else { return }
            self.poolCodeVerdict = verdict
            if verdict == .verified, let workerAddr, let payout = try? await chain.payoutOf(worker: workerAddr, pool: poolSeller) {
                guard !Task.isCancelled, self.connectionGeneration == gen else { return }
                self.linkedPayoutWallet = payout
            } else if verdict.isUnverifiedWarning {
                self.record(verdict == .noContract ? "Pool has no contract (Free / direct seller mode)." : "Pool contract unverified.")
            }
        }
    }

    private func startStatsPolling(connection conn: any ColonyPoolConnection, generation gen: UInt64) {
        statsPollTask?.cancel()
        statsPollTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(30))
                guard let self, self.connectionGeneration == gen, self.connection === conn else { return }
                _ = await self.send(["t": "stats-request", "id": UUID().uuidString], on: conn, generation: gen)
            }
        }
    }

    // MARK: - Encrypted Request Serving

    private func serveRequest(
        _ frame: [String: Any], id: String, connection conn: any ColonyPoolConnection, generation gen: UInt64
    ) async {
        var owed: (channel: String, price: ColonyServicePrice)?
        var answered: ColonyUsageParser.Counts?
        defer {
            if connectionGeneration == gen {
                let hadOutput = sentOutput.remove(id) != nil
                let hadStarted = startedStreams.remove(id) != nil
                if let owed {
                    if let answered, !Task.isCancelled {
                        let cost = owed.price.costUnits(
                            promptTokens: answered.prompt,
                            cachedTokens: answered.cached,
                            completionTokens: answered.completion
                        )
                        ledger.sent(id, channel: owed.channel, cost: cost)
                    } else if answered != nil || hadOutput || hadStarted {
                        ledger.interrupted(channel: owed.channel)
                    } else {
                        ledger.released(channel: owed.channel)
                    }
                }
                ledger.finished(id)
            }
        }
        do {
            try await executeServeRequest(
                frame, id: id, connection: conn, generation: gen, owed: &owed, answered: &answered
            )
        } catch let failure as AntseedFailure {
            if !Task.isCancelled && !startedStreams.contains(id) {
                await sendResponseError(id: id, message: failure.words, on: conn, generation: gen)
            }
        } catch {
            if !Task.isCancelled && !startedStreams.contains(id) {
                await sendResponseError(
                    id: id, message: "Local model server error: \(error.localizedDescription)", on: conn, generation: gen
                )
            }
        }
    }

    private func executeServeRequest(
        _ frame: [String: Any],
        id: String,
        connection conn: any ColonyPoolConnection,
        generation gen: UInt64,
        owed: inout (channel: String, price: ColonyServicePrice)?,
        answered: inout ColonyUsageParser.Counts?
    ) async throws {
        guard frame["method"] as? String == ColonyE2E.routeMethod,
              frame["path"] as? String == ColonyE2E.routePath,
              let bodyB64 = frame["body"] as? String,
              let body = Data(base64Encoded: bodyB64) else {
            throw AntseedFailure("Unsupported route")
        }
        guard ColonyE2E.isSealed(body) else { throw AntseedFailure(ColonyE2E.Failure.notEncrypted.localizedDescription) }
        guard let session, let workerKeys = keys, phase == .sharing else {
            throw AntseedFailure("Worker is not currently sharing")
        }
        let sealed: ColonyE2E.SealedRequest
        do {
            sealed = try ColonyE2E.inspectRequest(body, workerAddress: workerKeys.address, crypto: crypto)
        } catch {
            throw AntseedFailure(error.localizedDescription)
        }
        guard sealed.model == session.plan.service else { throw AntseedFailure("Not serving \(sealed.model)") }

        let isCheck = frame["check"] as? Bool == true

        var checkMaxTokens: Int?
        var admittedKind = "paid"
        if let nonChannel = gate.admitNonChannel(
            buyer: sealed.buyer, channel: sealed.channel, poolCheck: isCheck,
            bodyBytes: sealed.bodyBytes, price: prices[sealed.model], freePerHour: session.plan.freePerHour
        ) {
            switch nonChannel {
            case .check(let maxTok):
                checkMaxTokens = maxTok
                admittedKind = "check"
            case .free:
                guard let binding = sealed.bindingHex, let exp = sealed.expires else {
                    throw AntseedFailure("Free requests must be signed by the buyer")
                }
                if let dup = gate.claimOnce(bindingHex: binding, expires: Date(timeIntervalSince1970: TimeInterval(exp))) {
                    throw AntseedFailure(dup)
                }
                gate.recordFreeAccepted()
                admittedKind = "free"
            case .refused(let reason):
                throw AntseedFailure(reason)
            case .full:
                admittedKind = "free"
            }
        } else {
            owed = try await admitPaidChannelRequest(
                sealed: sealed, session: session, workerKeys: workerKeys, connection: conn, generation: gen
            )
            guard owed != nil else { return }
        }

        guard !Task.isCancelled, connectionGeneration == gen, connection === conn else { return }
        let opened: ColonyE2E.OpenedRequest
        do {
            opened = try ColonyE2E.decrypt(sealed, key: workerKeys.encryption)
        } catch {
            throw AntseedFailure(error.localizedDescription)
        }
        guard var inner = try? JSONSerialization.jsonObject(with: opened.body) as? [String: Any] else {
            throw AntseedFailure("Decrypted request is not a JSON object")
        }
        switch admittedKind {
        case "check":
            self.session?.checks += 1
            record("Serving encrypted pool check.")
        case "free":
            self.session?.free += 1
            record("Serving encrypted free request.")
        default:
            self.session?.metered += 1
            record("Serving encrypted paid channel request.")
        }
        let stream = inner["stream"] as? Bool ?? false
        inner["model"] = session.model.model
        if stream {
            var streamOpts = (inner["stream_options"] as? [String: Any]) ?? [:]
            streamOpts["include_usage"] = true
            inner["stream_options"] = streamOpts
        }
        if let maxTok = checkMaxTokens {
            let current = (inner["max_tokens"] as? Int) ?? maxTok
            inner["max_tokens"] = max(1, min(current, maxTok))
            inner["reasoning_effort"] = "none"
            inner["chat_template_kwargs"] = ["enable_thinking": false]
        }
        guard let forwardedBody = try? JSONSerialization.data(withJSONObject: inner),
              let baseURL = URL(string: session.model.baseURL) else {
            throw AntseedFailure("Could not prepare local model request")
        }

        _ = await send(["t": "accepted", "id": id], on: conn, generation: gen)

        let result = try await inference.complete(
            baseURL: baseURL,
            requestBody: forwardedBody,
            stream: stream
        ) { [weak self] eventLine, usageJSON in
            guard let self else { throw CancellationError() }
            let started = await MainActor.run { self.startedStreams.insert(id).inserted }
            if started {
                let ok = await self.sendResponseStart(
                    id: id, status: 200, contentType: "text/event-stream", on: conn, generation: gen
                )
                if !ok { throw CancellationError() }
            }
            let sealedChunk = try opened.sealer.sealEvent(eventLine, status: 200, usage: Self.parseUsageObject(usageJSON))
            await MainActor.run { _ = self.sentOutput.insert(id) }
            let ok = await self.send(
                ["t": "response-chunk", "id": id, "data": sealedChunk.base64EncodedString()],
                on: conn, generation: gen
            )
            if !ok { throw CancellationError() }
        }

        switch result {
        case .streamed(let status, let counts):
            if !startedStreams.contains(id) {
                _ = await sendResponseStart(id: id, status: status, contentType: "text/event-stream", on: conn, generation: gen)
                startedStreams.insert(id)
            }
            let tail = try opened.sealer.finish(status: status)
            sentOutput.insert(id)
            let tailOk = await send(["t": "response-chunk", "id": id, "data": tail.base64EncodedString()], on: conn, generation: gen)
            if tailOk, await send(["t": "response-end", "id": id], on: conn, generation: gen) {
                answered = counts
            }
        case .buffered(let status, let bodyData, let usageJSON, let counts):
            let sealedBody = try opened.sealer.sealBody(bodyData, status: status, usage: Self.parseUsageObject(usageJSON))
            if sealedBody.count > ColonyE2E.maxBufferedAnswerBytes {
                let errMsg = #"{"error":{"message":"Response exceeds pool buffered limit","type":"invalid_request_error"}}"#
                let sealedErr = try opened.sealer.sealBody(Data(errMsg.utf8), status: 413, usage: nil)
                if await sendResponseStart(id: id, status: 413, contentType: "application/json", on: conn, generation: gen) {
                    for chunk in ColonyE2E.chunkFrames(sealedErr, id: id) { _ = await send(chunk, on: conn, generation: gen) }
                    _ = await send(["t": "response-end", "id": id], on: conn, generation: gen)
                }
                return
            }
            guard await sendResponseStart(
                id: id, status: status, contentType: "application/json", on: conn, generation: gen
            ) else { return }
            var allSent = true
            for chunk in ColonyE2E.chunkFrames(sealedBody, id: id) {
                sentOutput.insert(id)
                if !(await send(chunk, on: conn, generation: gen)) {
                    allSent = false
                    break
                }
            }
            if allSent, await send(["t": "response-end", "id": id], on: conn, generation: gen) {
                answered = counts
            }
        }
    }

    private func admitPaidChannelRequest(
        sealed: ColonyE2E.SealedRequest,
        session: Session,
        workerKeys: ColonyWorkerKeys,
        connection conn: any ColonyPoolConnection,
        generation gen: UInt64
    ) async throws -> (channel: String, price: ColonyServicePrice)? {
        guard let channel = sealed.channel, let buyer = sealed.buyer,
              let binding = sealed.bindingHex, let exp = sealed.expires,
              let price = prices[sealed.model], price.isChargeable,
              let poolSeller = session.poolSeller else {
            throw AntseedFailure("Missing price, channel, or pool seller for paid request")
        }
        if poolCodeVerdict == .checking, let codeTask = poolCodeTask { await codeTask.value }
        let chain = chainFactory(session.plan.resolvedRPCURLs)
        do {
            if trustedChannels == nil || trustedChainId == nil {
                let cid = try await chain.chainId()
                let explicitDevnetOverride = !session.plan.trimmedCustomRPC.isEmpty && !session.plan.trimmedChannelsOverride.isEmpty
                if !explicitDevnetOverride && cid != session.plan.chain.defaultChainId {
                    let netName = session.plan.chain.rawValue
                    let expectedId = session.plan.chain.defaultChainId
                    throw AntseedFailure("RPC chain \(cid) does not match selected network \(netName) (\(expectedId))")
                }
                guard let chAddr = ColonyContractConfig.trustedChannels(chainId: cid, override: session.plan.channelsOverride) else {
                    throw AntseedFailure("No trusted AntseedChannels contract for chain \(cid)")
                }
                trustedChainId = cid
                trustedChannels = chAddr
            }
            guard let chAddr = trustedChannels, let cid = trustedChainId else {
                throw AntseedFailure("Channels contract unavailable")
            }
            let state = try await chain.channelState(channel: channel, buyer: buyer, pool: poolSeller, channels: chAddr)
            if state.closed { ledger.markClosed(channel: channel) }
            guard state.belongs == true else {
                throw AntseedFailure(state.belongs == false
                    ? "Channel does not belong to this buyer and pool"
                    : "Channel not visible on-chain yet; retry shortly")
            }
            channelDeposits[channel.lowercased()] = state.deposit

            var attributed: UInt64 = 0
            var cumulative: UInt64 = 0
            if let pay = sealed.payment, let verified = try? crypto.verifySpendingAuth(
                channelHex: channel, cumulativeAmount: pay.cumulativeAmount, metadataHex: pay.metadataHex,
                signatureHex: pay.signatureHex, buyer: buyer, worker: workerKeys.address,
                deposit: state.deposit, chainId: cid, channelsAddress: chAddr
            ) {
                attributed = verified.attributed
                cumulative = verified.cumulative
            }

            var credited: UInt64 = 0
            switch poolCodeVerdict {
            case .verified?:
                if let credit = try await chain.poolCredit(channel: channel, worker: workerKeys.address, pool: poolSeller) {
                    guard credit.channels?.lowercased() == chAddr.lowercased() else {
                        throw AntseedFailure("Pool settles on a different Channels contract")
                    }
                    ledger.reconcile(channel: channel, settled: credit.settled, credited: credit.credited, held: credit.held)
                    attributed = ColonyPaymentLedger.redeemable(
                        attributed: attributed, cumulative: cumulative,
                        settled: credit.settled, credited: credit.credited, held: credit.held
                    )
                    credited = credit.credited
                }
            case .noContract?: break
            case .unverified?: attributed = 0
            case .checking?, .unreadable?, nil:
                throw AntseedFailure("Could not verify the pool's contract yet; retry shortly")
            }

            guard !Task.isCancelled, connectionGeneration == gen, connection === conn, phase == .sharing else { return nil }
            if let refused = ledger.admit(channel: channel, attributed: attributed, cumulative: cumulative, credited: credited) {
                throw AntseedFailure(refused)
            }
            if let dup = gate.claimOnce(bindingHex: binding, expires: Date(timeIntervalSince1970: TimeInterval(exp))) {
                ledger.released(channel: channel)
                throw AntseedFailure(dup)
            }
            return (channel, price)
        } catch let failure as AntseedFailure {
            throw failure
        } catch {
            throw AntseedFailure("On-chain channel check failed: \(error.localizedDescription)")
        }
    }

    // MARK: - Pool Stats & Payout Wallet Link

    public var canRequestEstimate: Bool {
        installed && !checking && parts.allowsCloud() && parts.allowsServing()
            && phase != .starting && phase != .stopping && phase != .stopUnconfirmed
            && !(session?.plan.pool ?? plan.trimmedPool).isEmpty
    }

    public func refreshEstimate() {
        let poolRaw = session?.plan.pool ?? plan.trimmedPool
        guard !poolRaw.isEmpty, canRequestEstimate, !reading else { return }
        estimateProblem = nil

        if let conn = connection, phase == .sharing || phase == .paused || phase == .waiting {
            let gen = connectionGeneration
            Task { [weak self] in
                guard let self else { return }
                let sent = await self.send(["t": "stats-request", "id": UUID().uuidString], on: conn, generation: gen)
                if !sent && self.connectionGeneration == gen {
                    self.estimateProblem = "Could not request pool report over the current connection."
                }
            }
            return
        }

        guard let url = URL(string: poolRaw), let workerKeys = ensureKeysReady() else {
            estimateProblem = "Could not open pool address or worker key."
            return
        }
        let timeout = parts.colonyProbeTimeout
        inquiry = Task { [weak self] in
            defer {
                self?.inquiry = nil
                self?.cancellingReport = false
            }
            guard let self else { return }
            let conn = self.transport.open(url)
            defer { conn.close() }
            do {
                guard let ch = try await self.awaitChallengeFrame(conn, timeout: timeout) else {
                    if !Task.isCancelled { self.estimateProblem = "Pool did not send a valid handshake challenge." }
                    return
                }
                let sig = try self.crypto.personalSignUTF8(
                    privateKeyHex: workerKeys.privateKeyHex,
                    message: ColonyE2E.workerAuthMessage(pool: ch.pool, nonce: ch.nonce)
                )
                guard let hello = self.encodeJSON(["t": "stats-hello", "address": workerKeys.address, "signature": sig]) else { return }
                try await conn.send(hello)
                let statsText = try await self.receiveWithTimeout(conn, timeout: timeout)
                guard !Task.isCancelled, self.parts.allowsCloud(), self.parts.allowsServing(),
                      let sFrame = self.decodeJSONObject(statsText),
                      sFrame["t"] as? String == "stats",
                      let raw = sFrame["stats"] as? [String: Any],
                      let report = ColonyEstimate(poolStats: raw) else {
                    if !Task.isCancelled { self.estimateProblem = "No matching worker report returned by pool." }
                    return
                }
                self.estimate = report
            } catch {
                if !Task.isCancelled {
                    self.estimateProblem = (error as? AntseedFailure).map { $0.detail ?? $0.words }
                        ?? "Could not fetch pool report: \(error.localizedDescription)"
                }
            }
        }
    }

    public func cancelEstimate() {
        cancellingReport = inquiry != nil
        inquiry?.cancel()
    }

    /// Owner-authorized (Touch ID + exact-effect ApprovalBindingV3) payout link code (`antseed-link:...`)
    /// for verified AntseedColonyPool contracts. Revalidates posture, pool identity, and V3 binding before signing.
    public func generatePayoutLink(wallet rawWallet: String) async {
        let wallet = rawWallet.trimmingCharacters(in: .whitespacesAndNewlines)
        guard ColonyPlan.isValidEthereumAddress(wallet) else {
            payoutLinkError = "Enter a valid non-zero 0x wallet address."
            return
        }
        guard parts.allowsCloud(), parts.allowsServing() else {
            payoutLinkError = "Choose All modes in Settings before signing a payout link."
            return
        }
        guard let poolSeller = session?.poolSeller, poolCodeVerdict == .verified else {
            payoutLinkError = "Payout links require joining a pool with a verified AntseedColonyPool contract."
            return
        }
        guard let workerKeys = ensureKeysReady() else {
            payoutLinkError = installation?.detail ?? "Worker key unavailable."
            return
        }
        guard !linkingPayout else { return }
        linkingPayout = true
        payoutLinkError = nil
        defer { linkingPayout = false }

        let targetPool = poolSeller.lowercased()
        let bindingArgs = [
            "payout": wallet.lowercased(),
            "pool": targetPool,
            "worker": workerKeys.address.lowercased(),
        ]
        let prePolicy = await parts.policySnapshot()
        let binding = AntseedApprovalPreflight.makeBinding(
            opId: "antseed.payout_link",
            stage: .claimOrFund,
            destination: targetPool,
            arguments: bindingArgs,
            maxCostMicroUSD: 0,
            currency: "USDC",
            policyEpoch: prePolicy.epoch,
            postureHash: prePolicy.postureHash
        )

        let approved = await parts.authorize("Sign Antseed Colony payout wallet link to \(wallet)")
        guard approved else {
            payoutLinkError = "Owner authorization cancelled."
            return
        }

        func revalidateLiveState() async -> String? {
            guard !Task.isCancelled else { return "Signing cancelled." }
            guard parts.allowsCloud(), parts.allowsServing() else {
                return "Security posture changed before signing. Choose All modes and retry."
            }
            guard let livePool = session?.poolSeller?.lowercased(), livePool == targetPool, poolCodeVerdict == .verified else {
                return "Active Colony pool changed or stopped before signing. Reconnect and approve again."
            }
            let livePolicy = await parts.policySnapshot()
            return AntseedApprovalPreflight.revalidateBeforeExecution(
                binding,
                expectedStage: .claimOrFund,
                liveDestination: livePool,
                liveArguments: bindingArgs,
                livePolicyEpoch: livePolicy.epoch,
                livePostureHash: livePolicy.postureHash
            )
        }

        if let drift = await revalidateLiveState() {
            payoutLinkError = drift
            return
        }

        do {
            let rpcs = (session?.plan ?? plan).resolvedRPCURLs
            let chain = chainFactory(rpcs)
            async let cid = chain.chainId()
            async let nonce = chain.payoutNonce(worker: workerKeys.address, pool: poolSeller)
            let (chainId, payoutNonce) = try await (cid, nonce)
            if let drift = await revalidateLiveState() {
                payoutLinkError = drift
                return
            }
            let deadline = UInt64(Date().timeIntervalSince1970) + 7 * 24 * 3600
            let link = try crypto.signPayoutAuth(
                privateKeyHex: workerKeys.privateKeyHex,
                chainId: chainId,
                pool: poolSeller,
                worker: workerKeys.address,
                payout: wallet,
                nonce: payoutNonce,
                deadline: deadline
            )
            pendingPayoutLink = link
            record("Signed payout wallet link for \(wallet.prefix(10))…")
        } catch {
            payoutLinkError = "Could not sign payout link: \(error.localizedDescription)"
        }
    }

    // MARK: - Helpers

    private func fail(_ detail: String) {
        if phase != .starting { record(detail) }
        releaseWorkLeaseIfHeld()
        phase = .failed
        message = detail
    }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    /// Dev-only BreakUI fixture hydration (zero production code path).
    public func applyBreakUIFixture(
        plan: ColonyPlan,
        phase: Phase,
        forceActive: Bool = false,
        message: String? = nil,
        poolOffers: [ColonyOffer] = [],
        poolIsFreePool: Bool = false,
        poolCodeVerdict: ColonyPoolCodeVerdict? = nil,
        protection: ColonyProtectionStatus? = nil,
        workerAddress: String? = nil,
        linkedPayoutWallet: String? = nil,
        pendingPayoutLink: ColonyPayoutLink? = nil,
        payoutLinkError: String? = nil,
        estimate: ColonyEstimate? = nil,
        estimateProblem: String? = nil,
        activeLeaseBytes: UInt64? = nil,
        externalColony: ColonyExternalAppStatus = ColonyExternalAppStatus(),
        networkConflicts: ColonyNetworkConflictStatus = ColonyNetworkConflictStatus(),
        hostConditions: AntseedHostConditions = AntseedHostConditions(),
        sessionModel: AntseedLocalModel? = nil,
        sessionShare: String? = nil,
        sessionPoolSeller: String? = nil,
        metered: Int = 0,
        free: Int = 0,
        checks: Int = 0,
        events: [Event] = []
    ) {
        self.plan = plan
        self.phase = phase
        self.breakUIForceActive = forceActive
        self.message = message
        self.poolOffers = poolOffers
        self.poolIsFreePool = poolIsFreePool
        self.poolCodeVerdict = poolCodeVerdict
        self.protection = protection
        self.workerAddress = workerAddress
        self.linkedPayoutWallet = linkedPayoutWallet
        self.pendingPayoutLink = pendingPayoutLink
        self.payoutLinkError = payoutLinkError
        self.estimate = estimate
        self.estimateProblem = estimateProblem
        self.activeLeaseBytes = activeLeaseBytes
        self.externalColony = externalColony
        self.networkConflicts = networkConflicts
        self.hostConditions = hostConditions
        if let sessionModel {
            var sess = Session(plan: plan, model: sessionModel, address: workerAddress)
            sess.share = sessionShare
            sess.poolSeller = sessionPoolSeller
            sess.metered = metered
            sess.free = free
            sess.checks = checks
            sess.events = events
            self.session = sess
        } else {
            self.session = nil
        }
    }
    #endif

    private func record(_ text: String) {
        session?.events.insert(Event(text: text), at: 0)
        if let count = session?.events.count, count > 60 { session?.events.removeLast(count - 60) }
    }

    private func encodeJSON(_ object: [String: Any]) -> String? {
        guard let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}
