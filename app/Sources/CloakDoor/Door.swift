import CloakChat
import CloakControl
import CloakSupervisor
import CryptoKit
import Foundation
import Network
import Observation
import os

/// Per-app routing, project, pause, and deterministic spending rules persisted in Cloak's sealed `agents` file.
public struct AgentAppPolicy: Codable, Sendable, Equatable {
    public var route: Door.MacRoute?
    public var modelOverride: String?
    public var allowedAlternatives: [Door.MacRoute]
    public var dailyLimitMicroUSD: UInt64?
    public var monthlyLimitMicroUSD: UInt64?
    public var perRequestLimitMicroUSD: UInt64?
    public var projectID: UUID?
    public var isPaused: Bool
    public var pinnedToMenuBar = false
    public var localOnly = false

    public static let `default` = AgentAppPolicy()

    public init(
        route: Door.MacRoute? = nil, modelOverride: String? = nil, allowedAlternatives: [Door.MacRoute] = [],
        dailyLimitMicroUSD: UInt64? = nil, monthlyLimitMicroUSD: UInt64? = nil, perRequestLimitMicroUSD: UInt64? = nil,
        projectID: UUID? = nil, isPaused: Bool = false
    ) {
        self.route = route; self.modelOverride = modelOverride; self.allowedAlternatives = allowedAlternatives
        self.dailyLimitMicroUSD = dailyLimitMicroUSD; self.monthlyLimitMicroUSD = monthlyLimitMicroUSD
        self.perRequestLimitMicroUSD = perRequestLimitMicroUSD; self.projectID = projectID; self.isPaused = isPaused
    }

    public init(from decoder: any Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            route: try v.decodeIfPresent(Door.MacRoute.self, forKey: .route),
            modelOverride: try v.decodeIfPresent(String.self, forKey: .modelOverride),
            allowedAlternatives: try v.decode([Door.MacRoute].self, forKey: .allowedAlternatives),
            dailyLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .dailyLimitMicroUSD),
            monthlyLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .monthlyLimitMicroUSD),
            perRequestLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .perRequestLimitMicroUSD),
            projectID: try v.decodeIfPresent(UUID.self, forKey: .projectID),
            isPaused: try v.decode(Bool.self, forKey: .isPaused))
        pinnedToMenuBar = try v.decodeIfPresent(Bool.self, forKey: .pinnedToMenuBar) ?? false
        localOnly = try v.decodeIfPresent(Bool.self, forKey: .localOnly) ?? false
    }
}

/// One app given a pass to the door (only its SHA-256 fingerprint is stored).
public struct AgentApp: Codable, Sendable, Identifiable, Equatable {
    public let id: UUID
    public let name: String
    public let added: Date
    let fingerprint: Data
    public internal(set) var requests = 0
    public internal(set) var lastUsed: Date?
    public internal(set) var policy = AgentAppPolicy.default

    public func matches(apiKey: String) -> Bool { Pass.same(fingerprint, Pass.fingerprint(apiKey)) }

    private enum CodingKeys: String, CodingKey { case id, name, added, fingerprint, requests, lastUsed, policy }

    init(id: UUID, name: String, added: Date, fingerprint: Data, requests: Int = 0, lastUsed: Date? = nil, policy: AgentAppPolicy = .default) {
        self.id = id; self.name = name; self.added = added; self.fingerprint = fingerprint
        self.requests = requests; self.lastUsed = lastUsed; self.policy = policy
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(UUID.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        added = try c.decode(Date.self, forKey: .added)
        fingerprint = try c.decode(Data.self, forKey: .fingerprint)
        requests = try c.decodeIfPresent(Int.self, forKey: .requests) ?? 0
        lastUsed = try c.decodeIfPresent(Date.self, forKey: .lastUsed)
        policy = try c.decodeIfPresent(AgentAppPolicy.self, forKey: .policy) ?? .default
    }
}

/// In-memory record of one chat request handled by the door.
public struct AgentRequest: Identifiable, Sendable {
    public enum Sender: Equatable, Sendable { case app(UUID), agent }
    public enum Stage: Equatable, Sendable { case rewording, sending, answered, stopped(String), left(paid: Bool) }
    public struct Message: Sendable { public let written: String; public let sent: String }

    public let id = UUID()
    public let sender: Sender
    public let senderName: String?
    public let started = Date.now
    private let clock = ContinuousClock.now
    public internal(set) var route: Door.MacRoute?
    public internal(set) var destination: String?
    public internal(set) var model: String?
    public internal(set) var reworded: Int?
    public internal(set) var shielded: Int?
    public internal(set) var restoredPlaceholderCount: Int = 0
    public internal(set) var blockedSecret: String?
    public internal(set) var privacyDegraded: String?
    public internal(set) var reservedMicroUSD: UInt64?
    public internal(set) var chargedMicroUSD: UInt64?
    public internal(set) var spendStatus: SpendReceipt.Status?
    public internal(set) var projectName: String?
    public internal(set) var sentReceipt: SentCloudReceipt?
    public internal(set) var stage = Stage.rewording
    public internal(set) var took: Duration?
    public internal(set) var messages: [Message] = []

    public init(sender: Sender, senderName: String? = nil) { self.sender = sender; self.senderName = senderName }
    mutating func end(_ stage: Stage) { self.stage = stage; took = clock.duration(to: .now) }
}

struct AgentStore {
    let file: URL
    let key: SymmetricKey
    private static let tag = Data("agents".utf8)

    func load() throws -> [AgentApp] {
        let box = try ChaChaPoly.SealedBox(combined: Data(contentsOf: file))
        return try JSONDecoder().decode([AgentApp].self, from: ChaChaPoly.open(box, using: key, authenticating: Self.tag))
    }

    func save(_ apps: [AgentApp]) throws {
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        try ConversationStore.replace(file, with: try ChaChaPoly.seal(JSONEncoder().encode(apps), using: key, authenticating: Self.tag).combined)
    }
}

enum Pass {
    static func make() -> String {
        "cloak-" + SymmetricKey(size: .bits256).withUnsafeBytes { $0.map { String(format: "%02x", $0) }.joined() }
    }
    static func fingerprint(_ pass: some StringProtocol) -> Data { Data(SHA256.hash(data: Data(pass.utf8))) }
    static func same(_ a: Data, _ b: Data) -> Bool { a.count == b.count && zip(a, b).reduce(0) { $0 | ($1.0 ^ $1.1) } == 0 }
}

/// Loopback 127.0.0.1 OpenAI/Anthropic/Context API gateway for Connected Apps and guest agents.
@MainActor
@Observable
public final class Door {
    public enum State: Equatable, Sendable { case closed, open, refused(Refusal) }
    public enum Refusal: Equatable, Sendable { case appsUnread, portTaken(UInt16), address }

    public struct TripwirePrompt: Identifiable, Sendable, Equatable {
        public let id: UUID; public let appName: String; public let destination: String
        public let secretKinds: [String]; public let canRerouteLocal: Bool; public let timeoutSeconds: TimeInterval
        public init(id: UUID = UUID(), appName: String, destination: String, secretKinds: [String],
                    canRerouteLocal: Bool, timeoutSeconds: TimeInterval = 8) {
            self.id = id; self.appName = appName; self.destination = destination
            self.secretKinds = secretKinds; self.canRerouteLocal = canRerouteLocal; self.timeoutSeconds = timeoutSeconds
        }
    }

    public enum TripwireDecision: Sendable, Equatable { case block, scrubAndSend, rerouteLocal }
    @ObservationIgnored public var onSecretTripwire: (@MainActor (TripwirePrompt) async -> TripwireDecision)?

    public enum MacRoute: String, Codable, CaseIterable, Identifiable, Equatable, Hashable, Sendable {
        case local, near, venice, surplus, tempo, zkapi
        public var id: Self { self }
        public var isCloud: Bool { self != .local }
        public var providerName: String {
            switch self {
            case .local: "Local"; case .near: "NEAR AI"; case .venice: "Venice"
            case .surplus: "Surplus"; case .tempo: "Boundless"; case .zkapi: "Anon Inference"
            }
        }
        public var title: String {
            switch self {
            case .local: "Local · Free"
            case .near: "NEAR AI"
            case .venice: "Venice · DIEM / Credits or Base USDC"
            case .surplus: "Surplus · Base USDC x402 / Key"
            case .tempo: "Boundless · Tempo USDC.e"
            case .zkapi: "Anon Inference · Unlinkable ETH"
            }
        }
        public var usesSpendLedger: Bool {
            switch self { case .zkapi, .tempo, .venice, .surplus: true; case .local, .near: false }
        }
    }

    public struct Parts: Sendable {
        let reword: @Sendable ([String]) async throws(RewriteStop) -> [String]
        let queue: PayQueue
        let exchange: Exchange
        let wallet: @Sendable () async throws -> String?
        let key: Remote.Key
        let sealing: @Sendable () async throws -> SymmetricKey?
        let macRoute: @Sendable () -> MacRoute
        let routeAllowed: @Sendable (MacRoute) -> String?
        let localModels: @Sendable () async throws -> Data
        let localComplete: @Sendable (Data) async throws -> Data
        let nearModels: @Sendable () async throws -> Data
        let nearComplete: @Sendable (Data) async throws -> Data
        let veniceModels: @Sendable () async throws -> Data
        let veniceComplete: @Sendable (Data, String) async throws -> Data
        let venicePays: @Sendable () -> VeniceChat.Pays
        let preferredVeniceModel: @Sendable () -> String?
        let surplusModels: @Sendable () async throws -> Data
        let surplusComplete: @Sendable (Data, String) async throws -> Data
        let preferredSurplusModel: @Sendable () -> String?
        let preferredModel: @Sendable (Payment) -> String?
        let forcedModel: @Sendable () -> String?
        let spendLedger: SpendLedger
        let spendPolicy: @Sendable () -> SpendPolicy
        let requestMaxMicroUSD: @Sendable (Payment) -> UInt64
        let privacyPolicy: @Sendable () -> PrivacyShieldPolicy
        let privacyPolicyForProject: @Sendable (UUID?) -> (policy: PrivacyShieldPolicy, projectName: String?)
        let routeTransportDescription: @Sendable (MacRoute) -> String
        let boundlessAttribution: @Sendable () -> Bool
        let neuralDetector: NeuralSpanDetector?
        let autoFailoverRoutes: @Sendable (MacRoute) -> [MacRoute]
        let onRailOutcome: @Sendable (MacRoute, Bool, String?) -> Void
        let contextProvider: @Sendable (UUID?) -> LocalContextSnapshot

        public init(
            reword: @escaping @Sendable ([String]) async throws(RewriteStop) -> [String], queue: PayQueue,
            exchange: @escaping Exchange, wallet: @escaping @Sendable () async throws -> String?, key: @escaping Remote.Key,
            sealing: @escaping @Sendable () async throws -> SymmetricKey?,
            macPayment: @escaping @Sendable () -> Payment = { .zkapi },
            macRoute: (@Sendable () -> MacRoute)? = nil,
            routeAllowed: @escaping @Sendable (MacRoute) -> String? = { _ in nil },
            localModels: @escaping @Sendable () async throws -> Data = { Data(#"{"object":"list","data":[{"id":"cloak-local"}]}"#.utf8) },
            localComplete: (@Sendable (Data) async throws -> Data)? = nil,
            nearModels: @escaping @Sendable () async throws -> Data = { Data(#"{"object":"list","data":[{"id":"Qwen/Qwen3.8-27B","object":"model","owned_by":"near-ai"}]}"#.utf8) },
            nearComplete: (@Sendable (Data) async throws -> Data)? = nil,
            veniceModels: (@Sendable () async throws -> Data)? = nil,
            veniceComplete: (@Sendable (Data, String) async throws -> Data)? = nil,
            venicePays: @escaping @Sendable () -> VeniceChat.Pays = { .wallet },
            preferredVeniceModel: @escaping @Sendable () -> String? = { nil },
            surplusModels: (@Sendable () async throws -> Data)? = nil,
            surplusComplete: (@Sendable (Data, String) async throws -> Data)? = nil,
            preferredSurplusModel: @escaping @Sendable () -> String? = { nil },
            preferredModel: @escaping @Sendable (Payment) -> String? = { _ in nil },
            forcedModel: @escaping @Sendable () -> String? = { nil },
            spendLedger: SpendLedger = SpendLedger(),
            spendPolicy: @escaping @Sendable () -> SpendPolicy = { .disabled },
            requestMaxMicroUSD: @escaping @Sendable (Payment) -> UInt64 = { _ in 50_000 },
            privacyPolicy: @escaping @Sendable () -> PrivacyShieldPolicy = { .disabled },
            privacyPolicyForProject: (@Sendable (UUID?) -> (policy: PrivacyShieldPolicy, projectName: String?))? = nil,
            routeTransportDescription: (@Sendable (MacRoute) -> String)? = nil,
            boundlessAttribution: @escaping @Sendable () -> Bool = { false },
            neuralDetector: NeuralSpanDetector? = nil,
            autoFailoverRoutes: @escaping @Sendable (MacRoute) -> [MacRoute] = { _ in [] },
            onRailOutcome: @escaping @Sendable (MacRoute, Bool, String?) -> Void = { _, _, _ in },
            contextProvider: @escaping @Sendable (UUID?) -> LocalContextSnapshot = { _ in .empty }
        ) {
            self.reword = reword; self.queue = queue; self.exchange = exchange; self.wallet = wallet
            self.key = key; self.sealing = sealing
            self.macRoute = macRoute ?? { switch macPayment() { case .zkapi: .zkapi; case .tempo: .tempo; case .venice: .venice } }
            self.routeAllowed = routeAllowed
            self.localModels = localModels
            self.localComplete = localComplete ?? { _ in throw Failure(503, "local_unavailable", "Local inference is not configured for Connected Apps.") }
            self.nearModels = nearModels
            self.nearComplete = nearComplete ?? { _ in throw Failure(503, "near_unavailable", "NEAR AI is not set up for Connected Apps.") }
            self.veniceModels = veniceModels ?? { throw Failure(503, "venice_unavailable", "Venice AI is not configured for Connected Apps.") }
            self.veniceComplete = veniceComplete ?? { _, _ in throw Failure(503, "venice_unavailable", "Venice AI is not configured for Connected Apps.") }
            self.venicePays = venicePays; self.preferredVeniceModel = preferredVeniceModel
            self.surplusModels = surplusModels ?? { throw Failure(503, "surplus_unavailable", "Surplus Intelligence is not configured for Connected Apps.") }
            self.surplusComplete = surplusComplete ?? { _, _ in throw Failure(503, "surplus_unavailable", "Surplus Intelligence is not configured for Connected Apps.") }
            self.preferredSurplusModel = preferredSurplusModel; self.preferredModel = preferredModel
            self.forcedModel = forcedModel; self.spendLedger = spendLedger; self.spendPolicy = spendPolicy
            self.requestMaxMicroUSD = requestMaxMicroUSD; self.privacyPolicy = privacyPolicy
            self.privacyPolicyForProject = privacyPolicyForProject ?? { _ in (privacyPolicy(), nil) }
            self.routeTransportDescription = routeTransportDescription ?? { route in
                switch route {
                case .local: "On this Mac"
                case .near: "Hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                case .venice: "Venice AI"
                case .surplus: "Surplus Intelligence"
                case .tempo: "Tor · Boundless (Tempo USDC.e)"
                case .zkapi: "Tor · fresh circuit · unlinkable zkAPI"
                }
            }
            self.boundlessAttribution = boundlessAttribution; self.neuralDetector = neuralDetector
            self.autoFailoverRoutes = autoFailoverRoutes; self.onRailOutcome = onRailOutcome
            self.contextProvider = contextProvider
        }
    }

    public struct ConnectionCheck: Equatable, Sendable {
        public let ok: Bool; public let summary: String; public let modelCount: Int; public let latencyMs: Int?
        public init(ok: Bool, summary: String, modelCount: Int = 0, latencyMs: Int? = nil) {
            self.ok = ok; self.summary = summary; self.modelCount = modelCount; self.latencyMs = latencyMs
        }
    }

    public private(set) var state = State.closed
    public private(set) var apps: [AgentApp] = []
    public private(set) var problem: String?
    public private(set) var requests: [AgentRequest] = []
    public private(set) var spendSnapshot: SpendSnapshot = .empty
    public private(set) var isPaused = false
    public static let latest = 20
    public let permissionCenter: PermissionCenter

    private enum Access { case unread, loading(Task<Void, Never>), read(SymmetricKey?), failed }
    private enum Side { case mac, guest }
    private enum Routing { case preparing, dropped, sending, unread, answered }
    private enum Routed: Sendable {
        case answer(HTTPResponse), stopped(AgentRequest.ID, Failure), ready(Ready)
        case sent(AgentRequest.ID, Result<HTTPResponse, Failure>), ended
    }
    private struct ModelPricing: Sendable, Equatable {
        let protocolCapMicroUSD: UInt64?; let inputPerMillionUSD: Double?; let outputPerMillionUSD: Double?
    }
    private struct Ready: Sendable {
        enum Way: Sendable {
            case payer, wallet(DepositStore), local, near, venice(VeniceChat.Pays), surplus
            var route: MacRoute {
                switch self {
                case .payer: .zkapi; case .wallet: .tempo; case .local: .local
                case .near: .near; case .venice: .venice; case .surplus: .surplus
                }
            }
        }
        enum WireFormat: Sendable {
            case chatCompletions
            case anthropic(model: String)
            case responses(model: String)
        }
        let app: UUID; let listed: AgentRequest.ID; let body: Data; let identity: String; let streaming: Bool
        let wire: WireFormat; let reservationID: UUID?; let permissionHoldID: UUID?; let estimatedMaxMicroUSD: UInt64
        let pricing: ModelPricing?; let restoreAliases: Bool; let degradedPrivacyReason: String?; let way: Way
    }

    private enum RequestWire: Sendable { case chatCompletions, anthropic, responses }

    private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest) async -> URLRequest? { nil }
    }

    private var opened: UInt16?
    private var serving: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var access = Access.unread
    @ObservationIgnored private let file: URL
    @ObservationIgnored private let walletFolder: URL
    @ObservationIgnored private let parts: Parts
    @ObservationIgnored private let chosen: () -> UInt16
    @ObservationIgnored private var listener: NWListener?
    @ObservationIgnored private var openWaiters: [CheckedContinuation<Void, Never>] = []
    @ObservationIgnored private var preparingCancels: [UUID: (app: UUID, cancel: () -> Void, blockCloud: () -> Void)] = [:]
    @ObservationIgnored private var memories: [UUID: Memory] = [:]
    @ObservationIgnored private var redactionMaps: [UUID: RedactionMap] = [:]
    @ObservationIgnored private var probeFingerprint: Data?
    @ObservationIgnored private var memoryTurns: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var appFlush: Task<Void, Never>?
    @ObservationIgnored private var modelsCache: [MacRoute: (data: Data, at: Date)] = [:]
    @ObservationIgnored private var boxes: [UUID: (pass: String, fingerprint: Data, payment: Payment)] = [:]
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "door")

    private static let probeAppID = UUID(uuidString: "00000000-0000-0000-0000-000000000001")!
    private static let modelsCacheTTL: TimeInterval = 60
    private static let cloudSwitchedOff = Failure(403, "private_cloud_off", "Private cloud was switched off for this app before sending. Try the request again.")
    private static let unreadable = Failure(502, "invalid_upstream_response", "The provider's answer did not read.")
    private nonisolated static let fallbackInputPerMillionUSD: Double = 5.0
    private nonisolated static let fallbackOutputPerMillionUSD: Double = 15.0
    private nonisolated static let defaultUnboundedOutputTokens: Int = 4_096
    private nonisolated static let minAllowedOutputTokens: Int = 64

    public init(file: URL, wallet: URL, parts: Parts, permissionCenter: PermissionCenter? = nil, port: @escaping () -> UInt16) {
        self.file = file; self.walletFolder = wallet; self.parts = parts
        self.permissionCenter = permissionCenter ?? PermissionCenter(); self.chosen = port
    }

    public var port: UInt16 { opened ?? chosen() }
    public var address: String { "http://127.0.0.1:\(port)/v1" }
    public var baseURL: String { "http://127.0.0.1:\(port)" }
    public var contextBaseURL: String { "http://127.0.0.1:\(port)/v1/context" }
    public var contextMCPURL: String { "http://127.0.0.1:\(port)/v1/context/mcp" }
    public var underWay: Bool { !serving.isEmpty }
    public var activeLocalRequestCount: Int { requests.count { ($0.stage == .rewording || $0.stage == .sending) && ($0.route ?? parts.macRoute()) == .local } }
    public var activeCloudRequestCount: Int { requests.count { ($0.stage == .rewording || $0.stage == .sending) && ($0.route ?? parts.macRoute()) != .local } }
    public var hasSpendOrActivityToday: Bool { !requests.isEmpty || spendSnapshot.spentTodayMicroUSD > 0 || spendSnapshot.reservedMicroUSD > 0 }

    public func setPaused(_ paused: Bool) {
        guard isPaused != paused else { return }
        isPaused = paused
        if paused {
            let pending = Array(preparingCancels.values)
            preparingCancels.removeAll()
            for entry in pending { entry.cancel() }
            logger.notice("connected apps paused; cancelled \(pending.count, privacy: .public) queued request(s)")
        } else {
            logger.notice("connected apps resumed")
        }
    }

    public func effectiveRoute(for app: AgentApp) -> MacRoute { app.policy.localOnly ? .local : (app.policy.route ?? parts.macRoute()) }

    public func configuredCloudRoute(for app: AgentApp) -> MacRoute? {
        configuredRoutes(primary: app.policy.route ?? parts.macRoute(), policy: app.policy).first { $0.isCloud && parts.routeAllowed($0) == nil }
    }

    @discardableResult
    public func updateAppPolicy(_ id: UUID, _ mutate: (inout AgentAppPolicy) -> Void) -> Bool {
        guard case .read(let key?) = access, let index = apps.firstIndex(where: { $0.id == id }) else { return false }
        var updated = apps, policy = updated[index].policy
        let previous = policy
        mutate(&policy)
        if let model = policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) {
            policy.modelOverride = model.isEmpty ? nil : model
        }
        var seen: Set<MacRoute> = []
        policy.allowedAlternatives = policy.allowedAlternatives.filter { $0 != policy.route && seen.insert($0).inserted }
        updated[index].policy = policy
        guard keep(updated, key: key) else { return false }
        if policy.localOnly && !previous.localOnly {
            for pending in preparingCancels.values where pending.app == id { pending.blockCloud() }
        }
        if !previous.isPaused && policy.isPaused {
            let matchingKeys = preparingCancels.compactMap { $0.value.app == id ? $0.key : nil }
            for cancelKey in matchingKeys { preparingCancels.removeValue(forKey: cancelKey)?.cancel() }
            logger.notice("paused app \(updated[index].name, privacy: .public); cancelled \(matchingKeys.count, privacy: .public) queued request(s)")
        }
        return true
    }

    @discardableResult public func setAppPaused(_ id: UUID, paused: Bool) -> Bool { updateAppPolicy(id) { $0.isPaused = paused } }
    public func refreshSpendSnapshot() async { spendSnapshot = await parts.spendLedger.snapshot() }
    public func allSpendReceipts() async -> [SpendReceipt] { await parts.spendLedger.allReceipts() }
    public func clearSpendReceipts() async { await parts.spendLedger.clearHistory(); spendSnapshot = await parts.spendLedger.snapshot() }

    @discardableResult
    public func recoverCorruptSpendLedger(carryForwardMicroUSD: UInt64 = 0) async -> URL? {
        let quarantined = await parts.spendLedger.acknowledgeAndResetCorruptLedger(carryForwardSpentTodayMicroUSD: carryForwardMicroUSD)
        spendSnapshot = await parts.spendLedger.snapshot()
        return quarantined
    }

    public func load() async {
        spendSnapshot = await parts.spendLedger.snapshot()
        switch access {
        case .read: return
        case .loading(let task): await task.value; return
        case .unread, .failed: break
        }
        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                guard FileManager.default.fileExists(atPath: self.file.path) else { self.access = .read(nil); return }
                guard let key = try await self.parts.sealing() else { throw CocoaError(.fileReadNoPermission) }
                self.apps = try AgentStore(file: self.file, key: key).load()
                self.access = .read(key); self.problem = nil
            } catch {
                self.logger.error("cannot read the apps: \(String(describing: error), privacy: .public)")
                self.access = .failed; self.problem = "Cloak couldn't read your apps."
            }
        }
        access = .loading(task)
        await task.value
    }

    public func add(_ name: String) async -> String? {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return nil }
        await load()
        let key: SymmetricKey
        switch access {
        case .read(let found?): key = found
        case .read(nil):
            do {
                guard let made = try await parts.sealing() else { throw CocoaError(.fileReadNoPermission) }
                key = made; access = .read(made)
            } catch {
                logger.error("cannot get the key for the apps: \(String(describing: error), privacy: .public)")
                problem = "Cloak couldn't keep the app."
                return nil
            }
        case .unread, .loading, .failed: return nil
        }
        guard !Task.isCancelled else { return nil }
        let pass = Pass.make()
        return keep(apps + [AgentApp(id: UUID(), name: name, added: .now, fingerprint: Pass.fingerprint(pass))], key: key) ? pass : nil
    }

    public func remove(_ id: UUID) {
        guard case .read(let key?) = access, keep(apps.filter { $0.id != id }, key: key) else { return }
        memories[id] = nil; redactionMaps[id] = nil; permissionCenter.revokeAll(for: id)
    }

    private func keep(_ apps: [AgentApp], key: SymmetricKey) -> Bool {
        appFlush?.cancel(); appFlush = nil
        do {
            try AgentStore(file: file, key: key).save(apps)
            self.apps = apps; problem = nil; return true
        } catch {
            logger.error("cannot keep the apps: \(String(describing: error), privacy: .public)")
            problem = "Cloak couldn't keep the change to your apps."
            return false
        }
    }

    private func scheduleKeep(key: SymmetricKey) {
        appFlush?.cancel()
        let store = AgentStore(file: file, key: key)
        appFlush = Task {
            try? await Task.sleep(for: .milliseconds(500))
            guard !Task.isCancelled else { return }
            do { try store.save(apps) }
            catch { logger.error("cannot keep the apps: \(String(describing: error), privacy: .public)") }
        }
    }

    // MARK: Opening and closing

    public func open() async {
        if listener != nil && opened == chosen() {
            if state == .closed { await withCheckedContinuation { openWaiters.append($0) } }
            return
        }
        listener?.cancel(); listener = nil; resumeOpenWaiters()
        await load()
        guard case .read = access else { state = .refused(.appsUnread); return }
        let port = chosen()
        guard let endpointPort = NWEndpoint.Port(rawValue: port) else { opened = nil; state = .refused(.address); return }
        opened = port; state = .closed
        let params = NWParameters.tcp
        params.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: endpointPort)
        params.allowLocalEndpointReuse = false; params.acceptLocalOnly = true
        let listener: NWListener
        do { listener = try NWListener(using: params) } catch {
            logger.error("door cannot listen: \(String(describing: error), privacy: .public)")
            opened = nil; state = .refused(.address); return
        }
        listener.stateUpdateHandler = { [weak self, weak listener] change in
            MainActor.assumeIsolated {
                guard let self, let listener, self.listener === listener else { return }
                self.changed(change)
            }
        }
        listener.newConnectionHandler = { [weak self] conn in
            MainActor.assumeIsolated {
                guard let self else { return conn.cancel() }
                conn.start(queue: .main); self.accept(conn, from: .mac)
            }
        }
        self.listener = listener
        listener.start(queue: .main)
        if self.listener === listener && state == .closed { await withCheckedContinuation { openWaiters.append($0) } }
    }

    private func resumeOpenWaiters() {
        let waiters = openWaiters; openWaiters = []
        for waiter in waiters { waiter.resume() }
    }

    private func changed(_ change: NWListener.State) {
        switch change {
        case .ready:
            if opened == 0, let bound = listener?.port?.rawValue { opened = bound }
            logger.info("door open on 127.0.0.1:\(self.port, privacy: .public)")
            state = .open; resumeOpenWaiters()
        case .failed(let error), .waiting(let error):
            let attempted = port
            logger.error("door refused: \(String(describing: error), privacy: .public)")
            listener?.cancel(); listener = nil; opened = nil
            state = .refused(error == .posix(.EADDRINUSE) ? .portTaken(attempted) : .address)
            resumeOpenWaiters()
        case .cancelled: resumeOpenWaiters()
        default: break
        }
    }

    public func close() async {
        listener?.cancel(); listener = nil
        if state == .open { logger.info("door closed") }
        state = .closed; opened = nil; resumeOpenWaiters()
        for conversation in boxes.keys { memories[conversation] = nil; memoryTurns[conversation] = nil }
        redactionMaps = [:]; probeFingerprint = nil; boxes = [:]
        let active = Array(serving.values)
        for task in active { task.cancel() }
        for task in active { await task.value }
        if let pending = appFlush {
            pending.cancel(); appFlush = nil
            if case .read(let key?) = access { try? AgentStore(file: file, key: key).save(apps) }
        }
    }

    private func rewriteInOrder(for app: UUID, asked: Asked) async throws(Failure) -> (identity: String, messages: [[UInt8]]) {
        let previous = memoryTurns[app]
        let (done, release) = AsyncStream<Void>.makeStream()
        let marker = Task { for await _ in done {} }
        memoryTurns[app] = marker
        defer { release.finish(); if memoryTurns[app] == marker { memoryTurns[app] = nil } }
        if let previous { await previous.value }
        guard !Task.isCancelled else { throw Failure(503, "cloak_stopped", "Cloak was paused or stopped.") }
        var memory = memories[app] ?? Memory()
        let identity = memory.identity(for: asked.messages)
        let (messages, transcript) = try await memory.rewrite(asked, reword: parts.reword)
        memory.transcript = transcript
        if apps.contains(where: { $0.id == app }) || boxes[app] != nil { memories[app] = memory }
        return (identity, messages)
    }

    // MARK: Guest agent & loopback checks

    public func pass(for conversation: UUID, paying payment: Payment) -> String? {
        guard state == .open else { return nil }
        if let box = boxes[conversation] { return box.pass }
        let pass = Pass.make()
        boxes[conversation] = (pass, Pass.fingerprint(pass), payment)
        return pass
    }

    public func reworded(for conversation: UUID) -> String? {
        guard boxes[conversation] != nil, let user = memories[conversation]?.transcript.last(where: { $0.user != nil })?.user else { return nil }
        return Self.text(ofUser: user)
    }

    private nonisolated static func text(ofUser message: [UInt8]) -> String? {
        guard let content = (try? GoJSON.read(message))?.members?["content"] else { return nil }
        switch content.value {
        case .string(let text): return text
        case .array(let parts):
            let texts = parts.compactMap { part -> String? in
                guard let m = part.members, (try? m["type"]?.string()) == "text", case .string(let text)? = m["text"]?.value, !Asked.isBlank(text) else { return nil }
                return text
            }
            return texts.isEmpty ? nil : texts.joined(separator: "\n")
        default: return nil
        }
    }

    public func accept(guest socket: Int32) {
        guard state == .open else { Darwin.close(socket); return }
        if let link = GuestLink.take(socket) { accept(link, from: .guest) }
    }

    public func verifyConnection(using apiKey: String? = nil) async -> ConnectionCheck {
        guard state == .open else {
            return ConnectionCheck(ok: false, summary: "Door is closed. Start Cloak to open 127.0.0.1:\(port).")
        }
        let pass: String; let usedProbe: Bool
        if let apiKey, !apiKey.isEmpty { pass = apiKey; usedProbe = false }
        else { pass = Pass.make(); probeFingerprint = Pass.fingerprint(pass); usedProbe = true }
        let currentPort = port
        defer { if usedProbe { probeFingerprint = nil } }
        guard let url = URL(string: "http://127.0.0.1:\(currentPort)/v1/models"),
              url.user == nil, url.password == nil, url.host()?.lowercased() == "127.0.0.1" else {
            return ConnectionCheck(ok: false, summary: "Invalid local door address.")
        }
        var request = URLRequest(url: url)
        request.httpMethod = "GET"; request.timeoutInterval = 15
        request.setValue("Bearer \(pass)", forHTTPHeaderField: "Authorization")
        let config = URLSessionConfiguration.ephemeral
        config.connectionProxyDictionary = [:]; config.httpCookieStorage = nil; config.httpShouldSetCookies = false; config.urlCache = nil
        let session = URLSession(configuration: config, delegate: NoRedirectDelegate(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let started = ContinuousClock.now
        do {
            let (data, response) = try await session.data(for: request)
            let elapsed = started.duration(to: .now)
            let latencyMs = max(1, Int(elapsed.components.seconds * 1000 + elapsed.components.attoseconds / 1_000_000_000_000_000))
            guard let http = response as? HTTPURLResponse else {
                return ConnectionCheck(ok: false, summary: "Door returned a non-HTTP response.", latencyMs: latencyMs)
            }
            if http.statusCode == 200, let ids = Self.orderedIDs(data) {
                return ConnectionCheck(ok: true, summary: "Connected on 127.0.0.1:\(currentPort) · \(ids.count) \(ids.count == 1 ? "model" : "models") ready", modelCount: ids.count, latencyMs: latencyMs)
            }
            if let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
               let msg = (root["error"] as? [String: Any])?["message"] as? String, !msg.isEmpty {
                return ConnectionCheck(ok: false, summary: msg, latencyMs: latencyMs)
            }
            return ConnectionCheck(ok: false, summary: "Door answered HTTP \(http.statusCode).", latencyMs: latencyMs)
        } catch {
            return ConnectionCheck(ok: false, summary: error.localizedDescription)
        }
    }

    // MARK: Request pipeline

    private func accept(_ connection: some Link, from side: Side) {
        let id = UUID()
        serving[id] = Task { await serve(connection, from: side); serving[id] = nil }
    }

    private func serve(_ connection: some Link, from side: Side) async {
        let started = ContinuousClock.now
        let limit = Task { try? await Task.sleep(for: HTTPRequest.readLimit); if !Task.isCancelled { connection.cancel() } }
        var isAnthropic = false
        do {
            let (request, after) = try await HTTPRequest.head(connection)
            isAnthropic = request.path.hasPrefix("/v1/messages")
            let (app, route) = try admit(request, from: side)
            let body = try await request.body(after: after, from: connection)
            limit.cancel()
            await routing(request, body: body, for: app, route: route, from: side, on: connection, since: started)
        } catch let failure as Failure {
            limit.cancel()
            await answer(failure.response(anthropic: isAnthropic), on: connection, since: started)
        } catch {
            limit.cancel(); connection.cancel()
        }
    }

    private func answer(_ response: HTTPResponse, on connection: some Link, since started: ContinuousClock.Instant) async {
        await connection.write(response.bytes, final: true)
        connection.cancel()
        logger.info("door answered \(response.status, privacy: .public) after \(started.duration(to: .now), privacy: .public)")
    }

    private func routing(
        _ request: HTTPRequest, body: [UInt8], for app: UUID, route: MacRoute, from side: Side, on connection: some Link,
        since started: ContinuousClock.Instant
    ) async {
        let isAnthropic = request.path.hasPrefix("/v1/messages")
        func finish(_ response: HTTPResponse, at stage: inout Routing) async {
            guard stage == .preparing || stage == .sending else { return }
            await answer(response, on: connection, since: started); stage = .answered
        }
        let preparingID = UUID()
        var pausedWhilePreparing = false, cloudBlockedWhilePreparing = false
        defer { preparingCancels.removeValue(forKey: preparingID) }

        await withTaskGroup(of: Routed.self) { group in
            group.addTask { await connection.ended(); return .ended }
            let routeTask = Task { await self.route(request, body: body, for: app, route: route, from: side) }
            if side == .mac && app != Self.probeAppID {
                preparingCancels[preparingID] = (app: app, cancel: { [weak self] in
                    pausedWhilePreparing = true; routeTask.cancel(); connection.cancel(); _ = self
                }, blockCloud: { cloudBlockedWhilePreparing = true })
            }
            group.addTask { await routeTask.value }
            var stage = Routing.preparing
            var activeSendTask: Task<Routed, Never>?
            var activeSendIsLocal = false
            while let routed = await group.next() {
                switch routed {
                case .ended:
                    preparingCancels.removeValue(forKey: preparingID)
                    switch stage {
                    case .preparing: stage = .dropped; routeTask.cancel(); group.cancelAll()
                    case .sending:
                        if activeSendIsLocal {
                            stage = .dropped
                            activeSendTask?.cancel()
                            group.cancelAll()
                        } else {
                            stage = .unread
                        }
                    case .dropped, .unread, .answered: continue
                    }
                    connection.cancel()
                    logger.info("door request's app left after \(started.duration(to: .now), privacy: .public)")
                case .answer(let response):
                    preparingCancels.removeValue(forKey: preparingID)
                    await finish(response, at: &stage)
                case .stopped(let listed, let failure):
                    preparingCancels.removeValue(forKey: preparingID)
                    if pausedWhilePreparing {
                        let appOnly = apps.first(where: { $0.id == app })?.policy.isPaused == true && !isPaused
                        note(listed) { $0.end(.stopped(appOnly ? "App paused before send." : "Connected apps paused before send.")) }
                        await finish(Failure(503, appOnly ? "app_paused" : "connected_apps_paused",
                                             appOnly ? "This app is paused in Cloak. Resume it in Connected Apps to send new requests." : "Connected apps are paused in Cloak.")
                                     .response(anthropic: isAnthropic), at: &stage)
                    } else {
                        note(listed) { $0.end(stage == .dropped ? .left(paid: false) : .stopped(failure.message)) }
                        await finish(failure.response(anthropic: isAnthropic), at: &stage)
                    }
                case .ready(let ready):
                    preparingCancels.removeValue(forKey: preparingID)
                    let appPausedNow = side == .mac && app != Self.probeAppID && (apps.first(where: { $0.id == app })?.policy.isPaused == true)
                    let refusal: Failure? = if side == .mac && app != Self.probeAppID && (isPaused || appPausedNow || pausedWhilePreparing) {
                        appPausedNow && !isPaused
                            ? Failure(503, "app_paused", "This app is paused in Cloak. Resume it in Connected Apps to send new requests.")
                            : Failure(503, "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to send new requests.")
                    } else if let profileRefusal = parts.routeAllowed(ready.way.route) {
                        Failure(403, "security_profile_blocked", profileRefusal)
                    } else if cloudBlockedWhilePreparing, ready.way.route.isCloud {
                        Self.cloudSwitchedOff
                    } else { nil }
                    if let refusal {
                        await releaseBeforeSend(ready, endStage: .stopped(refusal.message), clearReceipt: true)
                        await finish(refusal.response(anthropic: isAnthropic), at: &stage)
                        continue
                    }
                    guard stage == .preparing else {
                        await releaseBeforeSend(ready, endStage: .left(paid: false), clearReceipt: false)
                        continue
                    }
                    stage = .sending
                    activeSendIsLocal = (ready.way.route == .local)
                    note(ready.listed) { $0.stage = .sending }
                    let sendTask = Task { await self.send(ready) }
                    activeSendTask = sendTask
                    group.addTask { await sendTask.value }
                case .sent(let listed, .success(let response)):
                    activeSendTask = nil
                    note(listed) { $0.end(stage == .unread ? .left(paid: true) : (stage == .dropped ? .left(paid: false) : .answered)) }
                    await finish(response, at: &stage)
                case .sent(let listed, .failure(let failure)):
                    activeSendTask = nil
                    if ["tor_down", "tor_exit_blocked", "failed", "timed_out"].contains(failure.code) { memories[app]?.rotateIdentity() }
                    note(listed) { $0.end(stage == .dropped ? .left(paid: false) : .stopped(failure.message)) }
                    await finish(failure.response(anthropic: isAnthropic), at: &stage)
                }
            }
        }
    }

    private func releaseBeforeSend(_ ready: Ready, endStage: AgentRequest.Stage, clearReceipt: Bool) async {
        if let holdID = ready.permissionHoldID {
            permissionCenter.releaseInferenceBudgetHold(holdID)
        }
        if let reservationID = ready.reservationID {
            await parts.spendLedger.release(reservationID: reservationID, failed: false)
            spendSnapshot = await parts.spendLedger.snapshot()
        }
        note(ready.listed) { entry in
            entry.spendStatus = ready.reservationID != nil ? .released : entry.spendStatus
            if clearReceipt { entry.sentReceipt = nil }
            entry.end(endStage)
        }
    }

    private func admit(_ request: HTTPRequest, from side: Side) throws(Failure) -> (UUID, MacRoute) {
        guard request.headers["origin"] == nil, request.headers["sec-fetch-site"] != "cross-site" else { throw .origin }
        let rawPass: Substring
        if let header = request.headers["authorization"], header.hasPrefix("Bearer ") { rawPass = header.dropFirst("Bearer ".count) }
        else if let apiKey = request.headers["x-api-key"], !apiKey.isEmpty { rawPass = Substring(apiKey) }
        else { throw .pass }
        let presented = Pass.fingerprint(rawPass)
        if case .guest = side {
            var found: (UUID, MacRoute)?
            for (conversation, box) in boxes where Pass.same(box.fingerprint, presented) {
                let r: MacRoute = switch box.payment { case .zkapi: .zkapi; case .tempo: .tempo; case .venice: .venice }
                found = (conversation, r)
            }
            guard let found else { throw .pass }
            return found
        }
        if let probe = probeFingerprint, Pass.same(probe, presented) {
            guard request.method == "GET", request.path == "/v1/models" else { throw .pass }
            return (Self.probeAppID, parts.macRoute())
        }
        if isPaused {
            throw Failure(503, "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to allow new requests.")
        }
        var found: Int?
        for (index, app) in apps.enumerated() where Pass.same(app.fingerprint, presented) { found = index }
        guard let found, case .read(let key?) = access else { throw .pass }
        if apps[found].policy.isPaused {
            throw Failure(503, "app_paused", "Connected app ‘\(apps[found].name)’ is paused in Cloak. Resume it in Connected Apps to allow new requests.")
        }
        apps[found].requests += 1; apps[found].lastUsed = .now
        scheduleKeep(key: key)
        return (apps[found].id, effectiveRoute(for: apps[found]))
    }

    private func candidateRoutes(primary: MacRoute, for app: UUID, from side: Side) -> [MacRoute] {
        guard side == .mac, app != Self.probeAppID, let record = apps.first(where: { $0.id == app }) else { return [primary] }
        return record.policy.localOnly ? [.local] : configuredRoutes(primary: primary, policy: record.policy)
    }

    private func configuredRoutes(primary: MacRoute, policy: AgentAppPolicy) -> [MacRoute] {
        var seen: Set<MacRoute> = [primary], list = [primary]
        for alt in policy.allowedAlternatives where seen.insert(alt).inserted { list.append(alt) }
        if primary.isCloud {
            for autoAlt in parts.autoFailoverRoutes(primary) where autoAlt.isCloud && seen.insert(autoAlt).inserted { list.append(autoAlt) }
        }
        return list
    }

    private func resolveRouteAndModels(primary: MacRoute, for app: UUID, from side: Side) async throws(Failure) -> (route: MacRoute, modelList: Data, ordered: [String]) {
        let candidates = candidateRoutes(primary: primary, for: app, from: side)
        var firstRefusal: String?, firstFailure: Failure?
        for candidate in candidates {
            if candidate.isCloud, side == .mac, apps.first(where: { $0.id == app })?.policy.localOnly == true { continue }
            if let refusal = parts.routeAllowed(candidate) { firstRefusal = firstRefusal ?? refusal; continue }
            do throws(Failure) {
                let list = try await models(route: candidate)
                if candidate.isCloud, side == .mac, apps.first(where: { $0.id == app })?.policy.localOnly == true { throw Self.cloudSwitchedOff }
                guard let ordered = Self.orderedIDs(list) else { throw Self.unreadable }
                if ordered.isEmpty, candidate != candidates.last {
                    firstFailure = firstFailure ?? Failure(503, "\(candidate.rawValue)_unavailable", "\(candidate.providerName) lists no models right now.")
                    continue
                }
                return (candidate, list, ordered)
            } catch {
                firstFailure = firstFailure ?? error
            }
        }
        if let firstFailure { throw firstFailure }
        if let firstRefusal { throw Failure(403, "security_profile_blocked", firstRefusal) }
        throw Failure(503, "route_unavailable", "No configured route is available for this app.")
    }

    private func route(_ request: HTTPRequest, body: [UInt8], for app: UUID, route: MacRoute, from side: Side) async -> Routed {
        let path = request.path
        if path.hasPrefix("/v1/context") {
            guard side == .mac, let appRecord = apps.first(where: { $0.id == app }) else { return .answer(Failure.pass.response(anthropic: false)) }
            return .answer(await LocalContextAPI.handle(request, body: body, app: appRecord, permissionCenter: permissionCenter, snapshot: parts.contextProvider(appRecord.policy.projectID)))
        }
        let isAnthropic = path.hasPrefix("/v1/messages")
        do throws(Failure) {
            if candidateRoutes(primary: route, for: app, from: side).allSatisfy({ parts.routeAllowed($0) != nil }) {
                throw Failure(403, "security_profile_blocked", parts.routeAllowed(route) ?? "Route is blocked by Allowed connections.")
            }
            switch (request.method, path) {
            case ("GET", "/v1/models"):
                let resolved = try await resolveRouteAndModels(primary: route, for: app, from: side)
                guard (try? GoJSON.read([UInt8](resolved.modelList)))?.members != nil else { throw Self.unreadable }
                return .answer(HTTPResponse(status: 200, body: resolved.modelList))
            case ("POST", "/v1/messages/count_tokens"):
                try Asked.check(type: request.headers["content-type"])
                return .answer(try Anthropic.countTokens(body))
            case ("POST", "/v1/chat/completions"), ("POST", "/v1/messages"), ("POST", "/v1/responses"):
                let snapshotName = side == .mac ? (app == Self.probeAppID ? "Connection test" : (apps.first { $0.id == app }?.name ?? "Connected app")) : "Cloak agent"
                var listed = AgentRequest(sender: side == .mac ? .app(app) : .agent, senderName: snapshotName)
                listed.route = route
                requests.insert(listed, at: 0)
                if requests.count > 200 { requests.removeLast() }
                if requests.count > Self.latest { requests[Self.latest].messages = [] }
                let wire: RequestWire = path == "/v1/messages" ? .anthropic : (path == "/v1/responses" ? .responses : .chatCompletions)
                do throws(Failure) {
                    return .ready(try await prepare(request, body: body, for: app, primaryRoute: route, from: side, wire: wire, listed: listed.id))
                } catch { return .stopped(listed.id, error) }
            case (_, "/v1/models"), (_, "/v1/chat/completions"), (_, "/v1/messages"), (_, "/v1/messages/count_tokens"), (_, "/v1/responses"):
                throw Failure(405, "method_not_allowed", "Method not allowed.")
            default:
                throw Failure(404, "not_found", "Cloak answers /v1/chat/completions, /v1/responses, /v1/messages, and /v1/models only.")
            }
        } catch {
            return .answer(error.response(anthropic: isAnthropic))
        }
    }

    private func models(route: MacRoute) async throws(Failure) -> Data {
        if route != .local, let cached = modelsCache[route], Date.now.timeIntervalSince(cached.at) < Self.modelsCacheTTL { return cached.data }
        func fetch(_ code: String, _ call: () async throws -> Data) async throws(Failure) -> Data {
            do { return try await call() }
            catch let f as Failure { throw f }
            catch { throw Failure(503, code, error.localizedDescription) }
        }
        let fresh: Data
        switch route {
        case .zkapi:
            do { fresh = try await parts.queue.call("GET", "/v1/models") } catch { throw Failure(error) }
        case .tempo:
            do { fresh = try await Remote.models(exchange: parts.exchange) } catch { throw Failure(error) }
        case .local: fresh = try await fetch("local_unavailable", parts.localModels)
        case .near: fresh = try await fetch("near_unavailable", parts.nearModels)
        case .venice: fresh = try await fetch("venice_unavailable", parts.veniceModels)
        case .surplus: fresh = try await fetch("surplus_unavailable", parts.surplusModels)
        }
        if route != .local { modelsCache[route] = (fresh, .now) }
        return fresh
    }

    private func resolveModel(
        route: MacRoute, askedModel: String, ordered: [String], forced: String?, side: Side, anthropic: Bool
    ) throws(Failure) -> String {
        let ids = Set(ordered)
        switch route {
        case .local, .near, .venice, .surplus:
            let preferred: String? = switch route {
            case .venice: parts.preferredVeniceModel()
            case .surplus: parts.preferredSurplusModel()
            default: nil
            }
            if let forced, ids.contains(forced) { return forced }
            if ids.contains(askedModel) { return askedModel }
            if let preferred, ids.contains(preferred) { return preferred }
            if let first = ordered.first { return first }
            let emptyMsg: (String, String) = switch route {
            case .local: ("local_unavailable", "No local model is ready on this Mac. Download one in Settings → Local Models.")
            case .near: ("near_unavailable", "NEAR AI lists no models right now.")
            case .venice: ("venice_unavailable", "Venice lists no private models right now.")
            default: ("surplus_unavailable", "Surplus Intelligence lists no models right now.")
            }
            throw Failure(503, emptyMsg.0, emptyMsg.1)
        case .tempo, .zkapi:
            if side == .mac, let forced, ids.contains(forced) { return forced }
            if ids.contains(askedModel) { return askedModel }
            guard anthropic else { throw Failure(404, "model_not_found", "The provider has no model \(askedModel).") }
            if let preferred = parts.preferredModel(route == .tempo ? .tempo : .zkapi), ids.contains(preferred) { return preferred }
            if let first = ordered.first { return first }
            throw Failure(404, "model_not_found", "The provider lists no models right now.")
        }
    }

    private func prepare(
        _ request: HTTPRequest, body: [UInt8], for app: UUID, primaryRoute: MacRoute, from side: Side,
        wire: RequestWire, listed: AgentRequest.ID
    ) async throws(Failure) -> Ready {
        try Asked.check(type: request.headers["content-type"])
        let anthropic = (wire == .anthropic)
        var openAIBytes: [UInt8]; let requestedModel: String
        switch wire {
        case .anthropic:
            let translated = try Anthropic.translateRequest(body)
            openAIBytes = translated.openAIBytes; requestedModel = translated.requestedModel
        case .responses:
            let translated = try Responses.translateRequest(body)
            openAIBytes = translated.openAIBytes; requestedModel = translated.requestedModel
        case .chatCompletions:
            openAIBytes = body; requestedModel = ""
        }
        var asked = try await Asked.read(openAIBytes)
        let clientModel = wire == .chatCompletions ? asked.model : requestedModel
        let appRecord = side == .mac ? apps.first(where: { $0.id == app }) : nil
        let (policy, projectName) = parts.privacyPolicyForProject(appRecord?.policy.projectID)
        note(listed) { $0.model = clientModel; $0.projectName = projectName }

        var effectivePrimaryRoute = primaryRoute, scrubbedSecretCount = 0, reroutedLocallyOnTripwire = false
        if policy.blockSecrets {
            var findings = PrivacyShield.scanRequestJSONForSecrets(Data(openAIBytes))
            if wire != .chatCompletions {
                let rawKinds = Set(findings.map(\.kind))
                for f in PrivacyShield.scanRequestJSONForSecrets(Data(body)) where !rawKinds.contains(f.kind) {
                    findings.append(f)
                }
            }
            if !findings.isEmpty {
                let kinds = findings.map(\.kind), summary = kinds.joined(separator: ", ")
                func block() throws(Failure) -> Never {
                    note(listed) { $0.blockedSecret = summary }
                    throw Failure(400, "secret_blocked", CloudRequestInspector.secretBlockedMessage(kinds: kinds))
                }
                let hasLocalModel: Bool
                let decision: TripwireDecision
                if side == .mac, primaryRoute != .local, let hook = onSecretTripwire {
                    hasLocalModel = !((try? await parts.localModels()).flatMap { Self.orderedIDs($0) } ?? []).isEmpty
                    decision = await hook(TripwirePrompt(appName: appRecord?.name ?? "Connected App", destination: primaryRoute.providerName, secretKinds: kinds, canRerouteLocal: hasLocalModel))
                } else { hasLocalModel = false; decision = .block }
                switch decision {
                case .block: try block()
                case .scrubAndSend:
                    guard let scrubbed = PrivacyShield.scrubSecretsInRequestJSON(Data(openAIBytes)) else { try block() }
                    openAIBytes = Array(scrubbed.data); asked = try await Asked.read(openAIBytes)
                    scrubbedSecretCount = scrubbed.scrubbedCount
                    note(listed) { $0.shielded = ($0.shielded ?? 0) + scrubbed.scrubbedCount }
                case .rerouteLocal:
                    guard hasLocalModel else { try block() }
                    effectivePrimaryRoute = .local; reroutedLocallyOnTripwire = true
                }
            }
        }

        let resolved = try await resolveRouteAndModels(primary: effectivePrimaryRoute, for: app, from: side)
        let route = resolved.route
        note(listed) { $0.route = route }
        let appForced = appRecord?.policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        let globalForced = parts.forcedModel()?.trimmingCharacters(in: .whitespacesAndNewlines)
        let forced = (appForced?.isEmpty == false ? appForced : nil) ?? (globalForced?.isEmpty == false ? globalForced : nil)
        let effectiveModel = try resolveModel(route: route, askedModel: asked.model, ordered: resolved.ordered, forced: forced, side: side, anthropic: anthropic)
        let shortModel = effectiveModel.split(separator: "/").last.map(String.init) ?? effectiveModel
        let destination = "\(route.providerName) · \(shortModel)"
        note(listed) { $0.destination = destination; if effectiveModel != clientModel { $0.model = "\(clientModel) → \(effectiveModel)" } }

        let identity: String; let messages: [[UInt8]]; let rewrittenLocally: Bool
        if route == .local || route == .near {
            identity = route == .local ? "local" : "near"
            messages = asked.messages.map { Array(asked.bytes[$0.value.span]) }
            rewrittenLocally = false
            note(listed) { $0.reworded = 0 }
        } else {
            (identity, messages) = try await rewriteInOrder(for: app, asked: asked)
            let count = asked.messages.count { $0.draft != nil }
            rewrittenLocally = count > 0
            note(listed) { $0.reworded = count }
        }
        let pairs = await Self.pairs(asked, sent: messages)
        if let index = requests.firstIndex(where: { $0.id == listed }), index < Self.latest { requests[index].messages = pairs }

        let way: Ready.Way
        switch route {
        case .local: way = .local
        case .near: way = .near
        case .venice: way = .venice(parts.venicePays())
        case .surplus: way = .surplus
        case .zkapi: way = .payer
        case .tempo:
            let key = try await sealing()
            do {
                guard try await parts.wallet() != nil else { throw Failure(402, "no_wallet", "Cloak has no wallet yet. Create one in Chat, under Funds.") }
            } catch let f as Failure { throw f }
            catch {
                logger.error("cannot read the wallet: \(String(describing: error), privacy: .public)")
                throw Failure(502, "failed", "Cloak couldn't read the wallet.")
            }
            way = .wallet(DepositStore(folder: walletFolder, key: key))
        }

        var outboundBody = asked.body(messages, modelOverride: effectiveModel == asked.model ? nil : effectiveModel)
        var restoreAliases = false, effectivePolicy = policy, degradedPrivacyReason: String?, appliedMapSnapshot = RedactionMap(), maskedCount = 0
        if route == .local {
            effectivePolicy.neuralPII = false
            if reroutedLocallyOnTripwire { effectivePolicy.blockSecrets = false }
        }
        if effectivePolicy.isActive {
            var map = redactionMaps[app] ?? RedactionMap()
            let protection: PrivacyShield.RequestProtection
            do throws(Failure) {
                protection = try PrivacyShield.protectRequestJSONWithPolicy(outboundBody, map: &map, policy: effectivePolicy, neuralDetector: effectivePolicy.neuralPII ? parts.neuralDetector : nil)
            } catch {
                if error.code == "secret_blocked" { note(listed) { $0.blockedSecret = error.message } }
                else if error.code == "neural_pii_unavailable" { note(listed) { $0.privacyDegraded = error.message } }
                throw error
            }
            outboundBody = protection.data; degradedPrivacyReason = protection.degradedNeuralReason
            maskedCount = protection.maskedCount; appliedMapSnapshot = map
            if let degradedPrivacyReason { note(listed) { $0.privacyDegraded = degradedPrivacyReason } }
            if effectivePolicy.maskEntities {
                if !map.isEmpty { redactionMaps[app] = map; restoreAliases = true }
                if protection.maskedCount > 0 {
                    let snapshotMap = map, totalShielded = scrubbedSecretCount + protection.maskedCount
                    note(listed) { entry in
                        entry.shielded = totalShielded
                        entry.messages = entry.messages.map { AgentRequest.Message(written: $0.written, sent: snapshotMap.applyExistingAliases(to: $0.sent)) }
                    }
                }
            }
        }
        guard !Task.isCancelled else { throw .stopped }

        var modelPricing = Self.modelPricing(in: resolved.modelList, for: effectiveModel)
        if route == .near && modelPricing == nil,
           let fallback = NearModel.defaultCatalog.first(where: { $0.id == effectiveModel }),
           let inp = fallback.inputPricePerMillion, let out = fallback.outputPricePerMillion {
            modelPricing = ModelPricing(protocolCapMicroUSD: nil, inputPerMillionUSD: inp, outputPerMillionUSD: out)
        }

        let (estimatedMax, reservationID, permissionHoldID, spendMethod, spendDetail) = try await authorizeSpendIfCloud(
            route: route, way: way, outboundBody: &outboundBody, pricing: modelPricing,
            app: app, side: side, appRecord: appRecord, listed: listed, effectivePolicy: effectivePolicy)

        if route.isCloud {
            let wireMessages = Self.extractWireMessages(from: outboundBody)
            let outgoingText = wireMessages.last(where: { $0.role == "user" })?.content ?? wireMessages.last?.content ?? pairs.last?.sent ?? ""
            let replacements = CloudRequestReplacement.extract(from: appliedMapSnapshot.aliases, in: wireMessages)
            let prepared = PreparedCloudRequest(
                conversationID: app, turnID: listed, providerName: route.providerName, modelName: effectiveModel,
                destination: destination, transport: parts.routeTransportDescription(route),
                outgoingText: outgoingText, wireMessages: wireMessages, replacements: replacements,
                replacementCount: max(maskedCount, replacements.count),
                includedContext: CloudIncludedContext(
                    priorTurnCount: max(0, wireMessages.count - 1), projectName: projectName,
                    privateTermsCount: effectivePolicy.privateTerms.count,
                    localContextExcludedNote: "Sent by \(appRecord?.name ?? "Connected App") through Cloak. Cloak applied the Firewall before sending."),
                spending: CloudSpendingSummary(method: spendMethod, detail: spendDetail),
                rewrittenLocally: rewrittenLocally, restoresInReply: restoreAliases, degradedNotice: degradedPrivacyReason)
            note(listed) { $0.sentReceipt = SentCloudReceipt(from: prepared, sentAt: .now) }
        }

        let readyWire: Ready.WireFormat = switch wire {
        case .chatCompletions: .chatCompletions
        case .anthropic: .anthropic(model: clientModel)
        case .responses: .responses(model: clientModel)
        }
        return Ready(
            app: app, listed: listed, body: outboundBody, identity: identity, streaming: asked.streaming,
            wire: readyWire, reservationID: reservationID, permissionHoldID: permissionHoldID,
            estimatedMaxMicroUSD: estimatedMax, pricing: modelPricing, restoreAliases: restoreAliases,
            degradedPrivacyReason: degradedPrivacyReason, way: way)
    }

    private func authorizeSpendIfCloud(
        route: MacRoute, way: Ready.Way, outboundBody: inout Data, pricing: ModelPricing?,
        app: UUID, side: Side, appRecord: AgentApp?, listed: AgentRequest.ID, effectivePolicy: PrivacyShieldPolicy
    ) async throws(Failure) -> (UInt64, UUID?, UUID?, String, String) {
        guard route.isCloud else { return (0, nil, nil, "Free", "Runs on this Mac ($0).") }
        let spendPolicy = parts.spendPolicy(), snap = await parts.spendLedger.snapshot()
        let appDaily = appRecord?.policy.dailyLimitMicroUSD, appMonthly = appRecord?.policy.monthlyLimitMicroUSD, appPerCall = appRecord?.policy.perRequestLimitMicroUSD
        let globalCommitted = snap.spentTodayMicroUSD.saturatingAdd(snap.reservedMicroUSD)
        let globalRemDaily: UInt64 = snap.corruption == nil && spendPolicy.dailyLimitMicroUSD > globalCommitted ? spendPolicy.dailyLimitMicroUSD - globalCommitted : 0
        let appSummary = snap.spendSummary(for: app)
        let grantBudget: UInt64? = side == .mac ? permissionCenter.activeInferenceBudgetRemainingMicroUSD(for: app) : nil
        if let grantBudget, grantBudget == 0 {
            throw Failure(403, "permission_budget_exhausted", "This app reached its temporary inference spend budget in Cloak Permissions.")
        }
        var caps: [UInt64] = []
        if spendPolicy.enabled {
            caps += [spendPolicy.perCallLimitMicroUSD, globalRemDaily]
            if let m = spendPolicy.monthlyLimitMicroUSD { caps.append(snap.remainingThisMonthMicroUSD(limit: m)) }
        }
        if let v = appPerCall { caps.append(v) }
        if let v = appDaily { caps.append(snap.corruption != nil ? 0 : appSummary.remainingTodayMicroUSD(limit: v)) }
        if let v = appMonthly { caps.append(snap.corruption != nil ? 0 : appSummary.remainingThisMonthMicroUSD(limit: v)) }
        if let v = grantBudget { caps.append(v) }

        let plan = Self.planSpendAndCapOutput(
            body: outboundBody, pricing: pricing,
            fallbackMinMicroUSD: route == .near ? 1_000 : parts.requestMaxMicroUSD(route == .zkapi ? .zkapi : .tempo),
            policyEnabled: !caps.isEmpty, effectiveCapMicroUSD: caps.min() ?? .max)
        outboundBody = plan.body
        let estimatedMax = plan.estimatedMaxMicroUSD
        let venicePays: VeniceChat.Pays? = if case .venice(let p) = way { p } else { nil }
        let fundingKind: SpendFundingKind = (route == .near || venicePays == .key) ? .accountCredit : .walletPayment
        let networkID: PaymentNetwork.ID? = switch route {
        case .zkapi: .ethereum; case .venice: venicePays == .key ? nil : .base
        case .surplus: .base; case .near: nil; case .tempo, .local: .tempo
        }
        let spec = networkID.map(PaymentNetwork.network(for:))
        let (providerSlug, assetName, method, detail): (String, String, String, String) = switch route {
        case .zkapi: ("zkapi", "ETH", "Ethereum ETH deposit (zkAPI)", "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) (pending settlement).")
        case .venice: ("venice", venicePays == .key ? "Venice credits" : (spec?.stableAsset ?? "USDC"),
                       venicePays == .key ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)",
                       fundingKind == .accountCredit ? "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) compute budget (Venice account credits)." : "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) (pending settlement).")
        case .surplus: ("surplus", spec?.stableAsset ?? "USDC", "Surplus · Base USDC x402 / API key", "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) (Surplus Base USDC x402 / API key).")
        case .near: ("near", "NEAR credits", "NEAR AI account (API key)", "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) compute budget (NEAR AI account · \(Near.encryptionLabel)).")
        case .tempo, .local: ("boundless", spec?.stableAsset ?? "USDC.e", "Tempo USDC.e wallet (Boundless)", "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) (pending settlement).")
        }
        let leaves = route == .near
            ? (effectivePolicy.maskEntities ? "E2EE & alias-shielded prompt" : "E2EE prompt (\(Near.encryptionLabel))")
            : (effectivePolicy.maskEntities ? "Rewritten & alias-shielded prompt" : "Rewritten prompt only")
        let quote = SpendQuote(
            idempotencyKey: listed.uuidString, appID: side == .mac ? app : nil,
            service: "Connected App · \(appRecord?.name ?? "Connected App")", provider: providerSlug,
            network: networkID, expectedChainID: spec?.chainID, asset: assetName,
            maxMicroUSD: estimatedMax, leavesThisMac: leaves, fundingKind: fundingKind)
        let permissionHoldID: UUID?
        if side == .mac {
            switch permissionCenter.reserveInferenceBudget(for: app, maxMicroUSD: estimatedMax) {
            case .notRequired: permissionHoldID = nil
            case .reserved(let holdID, _): permissionHoldID = holdID
            case .exhausted:
                throw Failure(403, "permission_budget_exhausted", "This app reached its temporary inference spend budget in Cloak Permissions.")
            }
        } else {
            permissionHoldID = nil
        }
        let effPerCall = [appPerCall, grantBudget].compactMap { $0 }.min()
        let decision = await parts.spendLedger.authorize(quote, policy: spendPolicy, appDailyLimitMicroUSD: appDaily, appMonthlyLimitMicroUSD: appMonthly, appPerCallLimitMicroUSD: effPerCall)
        spendSnapshot = await parts.spendLedger.snapshot()
        switch decision {
        case .approved(let id):
            note(listed) { $0.reservedMicroUSD = estimatedMax; $0.spendStatus = .reserved }
            return (estimatedMax, id, permissionHoldID, method, detail)
        case .idempotentReplay:
            if let permissionHoldID { permissionCenter.releaseInferenceBudgetHold(permissionHoldID) }
            throw Failure(409, "duplicate_request", "This payment authorization was already settled.")
        case .rejected(let r):
            if let permissionHoldID { permissionCenter.releaseInferenceBudgetHold(permissionHoldID) }
            switch r {
            case .ledgerCorrupted: throw Failure(503, "spend_ledger_corrupted", r.message)
            case .clockRollback: throw Failure(503, "spend_clock_rollback", r.message)
            default: throw Failure(402, "budget_limit_exceeded", r.message)
            }
        }
    }

    private nonisolated static func extractWireMessages(from body: Data) -> [CloudWireMessage] {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
              let rawMessages = root["messages"] as? [[String: Any]] else { return [] }
        return rawMessages.enumerated().compactMap { idx, msg in
            let role = (msg["role"] as? String) ?? "user"
            let text: String
            if let str = msg["content"] as? String { text = str }
            else if let parts = msg["content"] as? [[String: Any]] {
                text = parts.compactMap { ($0["text"] as? String) ?? (($0["type"] as? String) == "image_url" ? "[image]" : nil) }.joined(separator: "\n")
            } else if let toolCalls = msg["tool_calls"] as? [[String: Any]], !toolCalls.isEmpty {
                text = "[tool_calls: \(toolCalls.compactMap { ($0["function"] as? [String: Any])?["name"] as? String }.joined(separator: ", "))]"
            } else { return nil }
            return CloudWireMessage(index: idx, role: role, content: text)
        }
    }

    private func send(_ ready: Ready) async -> Routed {
        var providerResponded = false, dispatchedPaidRequest = false, definitePreChargeStop = false, tempoDelta: UInt64?
        do throws(Failure) {
            guard !Task.isCancelled else { throw .stopped }
            let completion: Data
            switch ready.way {
            case .payer:
                dispatchedPaidRequest = true
                do { completion = try await parts.queue.complete(ready.body, identity: ready.identity, rank: .door) }
                catch {
                    if [.unreachable, .noDeposit, .withdrawing, .busy, .modelUnavailable, .depositTooLow, .torDown, .refused, .heldTooLong, .cancelled].contains(error.code) { definitePreChargeStop = true }
                    logger.error("door payment stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .private)")
                    throw Failure(error)
                }
            case .wallet(let deposits):
                dispatchedPaidRequest = true
                do {
                    let result = try await Remote.completeWithReceipt(ready.body, identity: ready.identity, key: parts.key, deposits: deposits, exchange: parts.exchange, attributeCloak: parts.boundlessAttribution())
                    completion = result.completion; tempoDelta = result.voucherDeltaMicroUSD
                } catch {
                    if [.noFunds, .walletRefused, .modelUnavailable, .torDown, .torExitBlocked, .unreachable].contains(error.code) { definitePreChargeStop = true }
                    logger.error("door send stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .private)")
                    throw Failure(error)
                }
            case .local:
                do { completion = try await parts.localComplete(ready.body) }
                catch let f as Failure { throw f }
                catch let err as LocalServerDiscovery.DiscoveryError {
                    if case .clientError(let status, let detail) = err {
                        throw Failure(status, "local_client_error", detail)
                    }
                    logger.error("door local completion failed: \(String(describing: err), privacy: .private)")
                    throw Failure(503, "local_failed", err.localizedDescription)
                }
                catch { logger.error("door local completion failed: \(String(describing: error), privacy: .private)"); throw Failure(503, "local_failed", error.localizedDescription) }
            case .near:
                dispatchedPaidRequest = true
                do { completion = try await parts.nearComplete(ready.body) }
                catch let stop as NearStop {
                    if !stop.sent { definitePreChargeStop = true }
                    logger.error("door NEAR stopped: \(stop.kind.rawValue, privacy: .public) \(stop.text, privacy: .private)")
                    throw stop.kind == .key ? Failure(401, "near_auth_failed", "NEAR AI rejected the configured API key.") : Failure(stop.sent ? 502 : 503, "near_\(stop.kind.rawValue)", stop.text)
                } catch let f as Failure { if f.code == "near_unavailable" { definitePreChargeStop = true }; throw f }
                catch { logger.error("door NEAR completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "near_failed", error.localizedDescription) }
            case .venice:
                dispatchedPaidRequest = true
                do { completion = try await parts.veniceComplete(ready.body, ready.identity) }
                catch let stop as VeniceStop {
                    if !stop.sent { definitePreChargeStop = true }
                    logger.error("door Venice stopped: \(stop.kind.rawValue, privacy: .public) \(stop.text, privacy: .private)")
                    if stop.kind == .key || stop.kind == .signIn { throw Failure(401, "venice_auth_failed", stop.kind.words) }
                    if stop.kind == .noBalance { throw Failure(402, "no_balance", stop.kind.words) }
                    throw Failure(stop.sent ? 502 : 503, "venice_\(stop.kind.rawValue)", stop.kind.words)
                } catch let f as Failure { if f.code == "venice_unavailable" { definitePreChargeStop = true }; throw f }
                catch { logger.error("door Venice completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "venice_failed", error.localizedDescription) }
            case .surplus:
                dispatchedPaidRequest = true
                do { completion = try await parts.surplusComplete(ready.body, ready.identity) }
                catch let stop as SurplusStop {
                    if !stop.sent { definitePreChargeStop = true }
                    logger.error("door Surplus stopped: \(stop.kind.rawValue, privacy: .public) \(stop.text, privacy: .private)")
                    if stop.kind == .badKey { throw Failure(401, "surplus_auth_failed", stop.text) }
                    if [.noFunds, .exceedsTurnSpendCap, .permit2AllowanceRequired].contains(stop.kind) { throw Failure(402, "surplus_\(stop.kind.rawValue)", stop.text) }
                    throw Failure(stop.sent ? 502 : 503, "surplus_\(stop.kind.rawValue)", stop.text)
                } catch let f as Failure { if f.code == "surplus_unavailable" { definitePreChargeStop = true }; throw f }
                catch { logger.error("door Surplus completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "surplus_failed", error.localizedDescription) }
            }
            providerResponded = true
            var completionData = completion
            if ready.restoreAliases, let map = redactionMaps[ready.app], !map.isEmpty {
                let (restored, count) = PrivacyShield.restoreCompletionJSON(completionData, map: map)
                completionData = restored
                if count > 0 { note(ready.listed) { $0.restoredPlaceholderCount = count; $0.sentReceipt?.restoredPlaceholderCount = count } }
            }
            var response = switch ready.wire {
            case .anthropic(let anthropicModel):
                try Anthropic.answer(completionData, requestedModel: anthropicModel, streaming: ready.streaming)
            case .responses(let responsesModel):
                try Responses.answer(completionData, requestedModel: responsesModel, streaming: ready.streaming)
            case .chatCompletions:
                try Asked.answer(completionData, streaming: ready.streaming)
            }
            if ready.degradedPrivacyReason != nil { response.headers.append(("X-Cloak-Privacy-Mode", "degraded-regex-only")) }
            if let reservationID = ready.reservationID {
                await settleReservation(ready: ready, reservationID: reservationID, completion: completion, tempoVoucherDeltaMicroUSD: tempoDelta)
            }
            parts.onRailOutcome(ready.way.route, true, nil)
            return .sent(ready.listed, .success(response))
        } catch {
            parts.onRailOutcome(ready.way.route, false, error.code)
            if let reservationID = ready.reservationID {
                await settleFailedReservation(ready: ready, reservationID: reservationID, providerResponded: providerResponded, dispatchedPaidRequest: dispatchedPaidRequest, definitePreChargeStop: definitePreChargeStop, error: error)
            }
            return .sent(ready.listed, .failure(error))
        }
    }

    private func settleReservation(ready: Ready, reservationID: UUID, completion: Data, tempoVoucherDeltaMicroUSD: UInt64?) async {
        let reservedStr = ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD
        func commitSettled(_ amount: UInt64, source: SpendCostSource, diem: UInt64? = nil, usd: UInt64? = nil, receipt: CloudUsageReceipt, detail: String) async {
            await parts.spendLedger.settle(reservationID: reservationID, actualMicroUSD: amount, costSource: source, diemCreditsMicroUSD: diem, usdCreditsMicroUSD: usd)
            spendSnapshot = await parts.spendLedger.snapshot()
            note(ready.listed) { e in
                e.chargedMicroUSD = amount; e.spendStatus = .settled
                e.sentReceipt?.usage = receipt; e.sentReceipt?.spending = CloudSpendingSummary(method: receipt.spendingSummaryMethod, detail: detail)
            }
        }
        func commitAmbiguous(_ receipt: CloudUsageReceipt, detail: String) async {
            await parts.spendLedger.markAmbiguous(reservationID: reservationID)
            spendSnapshot = await parts.spendLedger.snapshot()
            note(ready.listed) { e in
                e.chargedMicroUSD = ready.estimatedMaxMicroUSD; e.spendStatus = .ambiguous
                e.sentReceipt?.usage = receipt; e.sentReceipt?.spending = CloudSpendingSummary(method: receipt.spendingSummaryMethod, detail: detail)
            }
        }
        let estimated = Self.estimatedMicroUSDFromUsage(from: completion, pricing: ready.pricing)
        switch ready.way {
        case .venice(let pays):
            if let rep = VeniceCost.parse(fromCompletionJSON: completion) {
                let charge = rep.totalComputeMicroUSD ?? 0
                await commitSettled(charge, source: .reported, diem: rep.diemMicroUnits, usd: rep.usdMicroUnits,
                                    receipt: .forVeniceCompletion(pays: pays, usageCost: rep, promptTokens: nil, answerTokens: nil),
                                    detail: "\(rep.formattedSummary) (reserved up to \(reservedStr)).")
            } else if let est = estimated {
                let s = ArcUSDC(microUnits: est).formattedUSD
                await commitSettled(est, source: .estimated,
                                    receipt: CloudUsageReceipt(fundingKind: pays == .key ? .accountCredit : .walletPayment, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, note: "Estimated \(s) compute value from token counts (Venice omitted cost)."),
                                    detail: "Estimated \(s) compute usage (Venice omitted cost; reserved up to \(reservedStr)).")
            } else {
                await commitAmbiguous(.unresolvedVenice(pays: pays, reason: "provider omitted cost and token counts"),
                                      detail: "Usage unknown — Venice omitted cost and token counts (conservatively counted up to \(reservedStr)).")
            }
        case .wallet:
            if let delta = tempoVoucherDeltaMicroUSD, delta > 0 {
                await commitSettled(delta, source: .reported,
                                    receipt: .forBoundlessCompletion(voucherDeltaMicroUSD: delta, promptTokens: nil, answerTokens: nil),
                                    detail: "Channel voucher: \(ArcUSDC(microUnits: delta).formattedUSD) USDC.e (reserved up to \(reservedStr)).")
            } else if let est = estimated {
                let s = ArcUSDC(microUnits: est).formattedUSD
                await commitSettled(est, source: .estimated,
                                    receipt: CloudUsageReceipt(fundingKind: .walletPayment, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: "Tempo USDC.e wallet (Boundless)", note: "Estimated \(s) USDC.e from token counts on Tempo."),
                                    detail: "Estimated \(s) USDC.e (reserved up to \(reservedStr)).")
            } else {
                await commitAmbiguous(.unresolvedBoundless(reason: "provider omitted voucher delta and token counts"),
                                      detail: "Usage unknown — Boundless omitted voucher delta and token counts (conservatively counted up to \(reservedStr)).")
            }
        case .near:
            if let est = estimated {
                let s = ArcUSDC(microUnits: est).formattedUSD
                await commitSettled(est, source: .estimated,
                                    receipt: CloudUsageReceipt(fundingKind: .accountCredit, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: "NEAR AI account (API key)", note: "Estimated \(s) compute value from NEAR token counts (no wallet transfer)."),
                                    detail: "Estimated \(s) compute usage on your NEAR AI account (reserved up to \(reservedStr)).")
            } else {
                await commitAmbiguous(.unresolvedNear(reason: "provider omitted token counts"),
                                      detail: "Usage unknown — NEAR omitted token counts (conservatively counted up to \(reservedStr)).")
            }
        case .surplus:
            if let est = estimated {
                let s = ArcUSDC(microUnits: est).formattedUSD
                await commitSettled(est, source: .estimated,
                                    receipt: CloudUsageReceipt(fundingKind: .walletPayment, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: "Surplus · Base USDC x402 / Key", note: "Estimated \(s) compute value from Surplus token counts."),
                                    detail: "Estimated \(s) compute usage on Surplus (reserved up to \(reservedStr)).")
            } else {
                await commitAmbiguous(.unresolvedSurplus(reason: "provider omitted token counts"),
                                      detail: "Usage unknown — Surplus omitted token counts (conservatively counted up to \(reservedStr)).")
            }
        case .payer, .local:
            if let est = estimated {
                let s = ArcUSDC(microUnits: est).formattedUSD
                await commitSettled(est, source: .estimated,
                                    receipt: CloudUsageReceipt(fundingKind: .walletPayment, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: "Ethereum ETH deposit (zkAPI)", note: "Estimated \(s) compute value from token counts (settled in ETH from your zkAPI deposit)."),
                                    detail: "Estimated \(s) compute usage from zkAPI ETH deposit (reserved up to \(reservedStr)).")
            } else {
                await commitAmbiguous(.unresolvedZkAPI(reason: "provider omitted token counts"),
                                      detail: "Usage unknown — Anon Inference omitted token counts (conservatively counted up to \(reservedStr)).")
            }
        }
        if let holdID = ready.permissionHoldID {
            let entry = requests.first(where: { $0.id == ready.listed })
            if entry?.spendStatus == .ambiguous {
                permissionCenter.chargeAmbiguousInferenceBudgetHold(holdID)
            } else {
                permissionCenter.settleInferenceBudgetHold(holdID, actualMicroUSD: entry?.chargedMicroUSD ?? 0)
            }
        } else if let charged = requests.first(where: { $0.id == ready.listed })?.chargedMicroUSD, charged > 0 {
            permissionCenter.recordInferenceSpend(for: ready.app, microUSD: charged)
        }
    }

    private func settleFailedReservation(
        ready: Ready, reservationID: UUID, providerResponded: Bool, dispatchedPaidRequest: Bool,
        definitePreChargeStop: Bool, error: Failure
    ) async {
        let isAmbiguous = providerResponded || (dispatchedPaidRequest && !definitePreChargeStop && !Self.isDefinitePreChargeFailure(error))
        if isAmbiguous { await parts.spendLedger.markAmbiguous(reservationID: reservationID) }
        else { await parts.spendLedger.release(reservationID: reservationID, failed: true) }
        let finalStatus: SpendReceipt.Status = isAmbiguous ? .ambiguous : .failed
        spendSnapshot = await parts.spendLedger.snapshot()
        if let holdID = ready.permissionHoldID {
            if isAmbiguous { permissionCenter.chargeAmbiguousInferenceBudgetHold(holdID) }
            else { permissionCenter.releaseInferenceBudgetHold(holdID) }
        } else if isAmbiguous && ready.estimatedMaxMicroUSD > 0 {
            permissionCenter.recordInferenceSpend(for: ready.app, microUSD: ready.estimatedMaxMicroUSD)
        }
        note(ready.listed) { entry in
            entry.spendStatus = finalStatus
            if isAmbiguous {
                entry.chargedMicroUSD = ready.estimatedMaxMicroUSD
                switch ready.way {
                case .venice(let pays): entry.sentReceipt?.usage = .unresolvedVenice(pays: pays)
                case .surplus: entry.sentReceipt?.usage = .unresolvedSurplus()
                case .wallet: entry.sentReceipt?.usage = .unresolvedBoundless()
                case .near: entry.sentReceipt?.usage = .unresolvedNear()
                case .payer: entry.sentReceipt?.usage = .unresolvedZkAPI()
                case .local: break
                }
            }
            if let existing = entry.sentReceipt?.spending {
                let detail = switch finalStatus {
                case .ambiguous: "Ambiguous charge (conservatively counted up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD))."
                case .failed, .released: "No charge (reservation released after pre-charge stop)."
                case .settled, .reserved: existing.detail
                }
                entry.sentReceipt?.spending = CloudSpendingSummary(method: existing.method, detail: detail)
            }
        }
    }

    // MARK: Spend estimation & helpers

    internal nonisolated static func isDefinitePreChargeFailure(_ error: Failure) -> Bool {
        [400, 401, 402, 403, 404, 429].contains(error.status)
            || ["no_funds", "no_wallet", "model_not_found", "model_unavailable"].contains(error.code)
    }

    private nonisolated static func safeMicroUSD(tokens: Int, ratePerMillion: Double) -> UInt64 {
        guard tokens > 0, ratePerMillion.isFinite, ratePerMillion > 0 else { return 0 }
        let product = ceil(Double(tokens) * ratePerMillion)
        return (!product.isFinite || product >= Double(UInt64.max)) ? .max : UInt64(product)
    }

    private nonisolated static func planSpendAndCapOutput(
        body: Data, pricing: ModelPricing?, fallbackMinMicroUSD: UInt64, policyEnabled: Bool, effectiveCapMicroUSD: UInt64
    ) -> (body: Data, estimatedMaxMicroUSD: UInt64) {
        let inputRate = pricing?.inputPerMillionUSD ?? fallbackInputPerMillionUSD
        let outputRate = pricing?.outputPerMillionUSD ?? fallbackOutputPerMillionUSD
        let inputCost = safeMicroUSD(tokens: max(1, (body.count + 2) / 3), ratePerMillion: inputRate)
        let protoCap = pricing?.protocolCapMicroUSD ?? 0
        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            return (body, max(fallbackMinMicroUSD, protoCap, inputCost.saturatingAdd(safeMicroUSD(tokens: defaultUnboundedOutputTokens, ratePerMillion: outputRate))))
        }
        if let maxOut = (root["max_completion_tokens"] as? Int) ?? (root["max_tokens"] as? Int), maxOut > 0 {
            return (body, max(fallbackMinMicroUSD, protoCap, inputCost.saturatingAdd(safeMicroUSD(tokens: maxOut, ratePerMillion: outputRate))))
        }
        if policyEnabled {
            if inputCost < effectiveCapMicroUSD {
                let rawAffordable = floor(Double(effectiveCapMicroUSD - inputCost) / max(0.01, outputRate))
                let affordable = rawAffordable >= 16_384 ? 16_384 : Int(max(0, rawAffordable))
                if affordable >= minAllowedOutputTokens {
                    let capped = min(affordable, 16_384)
                    root["max_tokens"] = capped
                    let cappedBody = (try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes])) ?? body
                    return (cappedBody, max(fallbackMinMicroUSD, protoCap, inputCost.saturatingAdd(safeMicroUSD(tokens: capped, ratePerMillion: outputRate))))
                }
            }
            let minNeeded = inputCost.saturatingAdd(UInt64(ceil(Double(minAllowedOutputTokens) * outputRate)))
            return (body, max(fallbackMinMicroUSD, protoCap, minNeeded, effectiveCapMicroUSD.saturatingAdd(1)))
        }
        return (body, max(fallbackMinMicroUSD, protoCap, inputCost.saturatingAdd(UInt64(ceil(Double(defaultUnboundedOutputTokens) * outputRate)))))
    }

    private nonisolated static func estimatedMicroUSDFromUsage(from completion: Data, pricing: ModelPricing?) -> UInt64? {
        guard let object = try? JSONSerialization.jsonObject(with: completion) as? [String: Any],
              let usage = object["usage"] as? [String: Any] else { return nil }
        let inp = (usage["prompt_tokens"] as? Int) ?? (usage["input_tokens"] as? Int) ?? 0
        let out = (usage["completion_tokens"] as? Int) ?? (usage["output_tokens"] as? Int) ?? 0
        guard inp > 0 || out > 0 else { return nil }
        return max(1, UInt64(ceil((Double(inp) * (pricing?.inputPerMillionUSD ?? fallbackInputPerMillionUSD)) + (Double(out) * (pricing?.outputPerMillionUSD ?? fallbackOutputPerMillionUSD)))))
    }

    private nonisolated static func modelPricing(in list: Data, for modelID: String) -> ModelPricing? {
        guard let root = try? JSONSerialization.jsonObject(with: list) as? [String: Any],
              let match = (root["data"] as? [[String: Any]])?.first(where: { ($0["id"] as? String) == modelID }) else { return nil }
        let protoCap: UInt64? = (match["oaRequestLimitMicroUsd"] as? UInt64)
            ?? (match["oaRequestLimitMicroUsd"] as? Int).flatMap { $0 > 0 ? UInt64($0) : nil }
            ?? (match["oaRequestLimitMicroUsd"] as? String).flatMap(UInt64.init)
        var inp: Double?, out: Double?
        if let p = match["pricing"] as? [String: Any] {
            if let v = doubleValue(p["input"]), v >= 0 { inp = v }
            if let v = doubleValue(p["output"]), v >= 0 { out = v }
            if inp == nil, let v = doubleValue(p["prompt"]), v >= 0 { inp = v * 1_000_000.0 }
            if out == nil, let v = doubleValue(p["completion"]), v >= 0 { out = v * 1_000_000.0 }
        }
        return (protoCap != nil || inp != nil || out != nil) ? ModelPricing(protocolCapMicroUSD: protoCap, inputPerMillionUSD: inp, outputPerMillionUSD: out) : nil
    }

    private nonisolated static func doubleValue(_ raw: Any?) -> Double? {
        (raw as? Double) ?? (raw as? Int).map(Double.init) ?? (raw as? String).flatMap(Double.init)
    }

    @concurrent
    private static func pairs(_ asked: Asked, sent: [[UInt8]]) async -> [AgentRequest.Message] {
        zip(asked.messages, sent).compactMap { msg, sent in
            guard let draft = msg.draft, let text = text(ofUser: sent) else { return nil }
            return AgentRequest.Message(written: draft.texts.joined(separator: "\n"), sent: text)
        }
    }

    private func note(_ id: AgentRequest.ID, _ change: (inout AgentRequest) -> Void) {
        guard let index = requests.firstIndex(where: { $0.id == id }) else { return }
        change(&requests[index])
    }

    private func sealing() async throws(Failure) -> SymmetricKey {
        if case .loading(let task) = access { await task.value }
        switch access {
        case .read(let key?): return key
        case .read(nil):
            do {
                guard let key = try await parts.sealing() else { throw CocoaError(.fileReadNoPermission) }
                access = .read(key); return key
            } catch {
                logger.error("cannot get the key for the deposit: \(String(describing: error), privacy: .public)")
                throw Failure(502, "failed", "Cloak couldn't read its key.")
            }
        case .unread, .loading, .failed: throw .stopped
        }
    }

    private static func orderedIDs(_ list: Data) -> [String]? {
        guard let data = try? GoJSON.read([UInt8](list)).members?["data"], case .array(let models) = data.value else { return nil }
        return models.compactMap { if case .string(let id)? = $0.members?["id"]?.value { id } else { nil } }
    }
}

private extension UInt64 {
    func saturatingAdd(_ other: UInt64) -> UInt64 {
        let (sum, overflow) = addingReportingOverflow(other)
        return overflow ? .max : sum
    }
}
