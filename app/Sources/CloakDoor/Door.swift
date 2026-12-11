import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import CryptoKit
import Foundation
import Network
import Observation
import os

/// Per-app routing, project, pause, and deterministic spending rules persisted in Cloak's sealed `agents` file.
public struct AgentAppPolicy: Codable, Sendable, Equatable {
    public var route: Door.MacRoute?, modelOverride: String?, allowedAlternatives: [Door.MacRoute]
    public var dailyLimitMicroUSD, monthlyLimitMicroUSD, perRequestLimitMicroUSD: UInt64?
    public var projectID: UUID?; public var isPaused: Bool, pinnedToMenuBar = false, localOnly = false, leanLocalMode = false
    public var thinkingBudgetTokens: Int? = nil, repetitionGuardEnabled = true
    public static let `default` = AgentAppPolicy()

    public init(route: Door.MacRoute? = nil, modelOverride: String? = nil, allowedAlternatives: [Door.MacRoute] = [],
                dailyLimitMicroUSD: UInt64? = nil, monthlyLimitMicroUSD: UInt64? = nil, perRequestLimitMicroUSD: UInt64? = nil,
                projectID: UUID? = nil, isPaused: Bool = false) {
        self.route = route; self.modelOverride = modelOverride; self.allowedAlternatives = allowedAlternatives
        self.dailyLimitMicroUSD = dailyLimitMicroUSD; self.monthlyLimitMicroUSD = monthlyLimitMicroUSD
        self.perRequestLimitMicroUSD = perRequestLimitMicroUSD; self.projectID = projectID; self.isPaused = isPaused
    }
    public init(from decoder: any Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        self.init(route: try v.decodeIfPresent(Door.MacRoute.self, forKey: .route), modelOverride: try v.decodeIfPresent(String.self, forKey: .modelOverride),
                  allowedAlternatives: try v.decode([Door.MacRoute].self, forKey: .allowedAlternatives), dailyLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .dailyLimitMicroUSD),
                  monthlyLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .monthlyLimitMicroUSD), perRequestLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .perRequestLimitMicroUSD),
                  projectID: try v.decodeIfPresent(UUID.self, forKey: .projectID), isPaused: try v.decode(Bool.self, forKey: .isPaused))
        pinnedToMenuBar = try v.decodeIfPresent(Bool.self, forKey: .pinnedToMenuBar) ?? false
        localOnly = try v.decodeIfPresent(Bool.self, forKey: .localOnly) ?? false
        leanLocalMode = try v.decodeIfPresent(Bool.self, forKey: .leanLocalMode) ?? false
        thinkingBudgetTokens = try v.decodeIfPresent(Int.self, forKey: .thinkingBudgetTokens)
        repetitionGuardEnabled = try v.decodeIfPresent(Bool.self, forKey: .repetitionGuardEnabled) ?? true
    }
}

/// One app given a pass to the door (only its SHA-256 fingerprint is stored).
public struct AgentApp: Codable, Sendable, Identifiable, Equatable {
    public static let maxNameLength = 80
    public let id: UUID, name: String, added: Date; let fingerprint: Data
    public internal(set) var requests = 0, lastUsed: Date?, policy = AgentAppPolicy.default
    public func matches(apiKey: String) -> Bool { Pass.same(fingerprint, Pass.fingerprint(apiKey)) }
    private enum CodingKeys: String, CodingKey { case id, name, added, fingerprint, requests, lastUsed, policy }
    init(id: UUID, name: String, added: Date, fingerprint: Data, requests: Int = 0, lastUsed: Date? = nil, policy: AgentAppPolicy = .default) {
        self.id = id; self.name = name; self.added = added; self.fingerprint = fingerprint; self.requests = requests; self.lastUsed = lastUsed; self.policy = policy
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(UUID.self, forKey: .id); name = try c.decode(String.self, forKey: .name); added = try c.decode(Date.self, forKey: .added)
        fingerprint = try c.decode(Data.self, forKey: .fingerprint); requests = try c.decodeIfPresent(Int.self, forKey: .requests) ?? 0
        lastUsed = try c.decodeIfPresent(Date.self, forKey: .lastUsed); policy = try c.decodeIfPresent(AgentAppPolicy.self, forKey: .policy) ?? .default
    }
}

/// In-memory record of one chat request handled by the door.
public struct AgentRequest: Identifiable, Sendable {
    public enum Sender: Equatable, Sendable { case app(UUID), agent }
    public enum Stage: Equatable, Sendable { case rewording, sending, answered, stopped(String), left(paid: Bool) }
    public struct Message: Sendable { public let written, sent: String }
    public let id = UUID(), sender: Sender, senderName: String?, started = Date.now; private let clock = ContinuousClock.now
    public internal(set) var route: Door.MacRoute?, destination, model, blockedSecret, privacyDegraded, projectName: String?
    public internal(set) var reworded, shielded: Int?; public internal(set) var restoredPlaceholderCount = 0
    public internal(set) var leanTokensSaved = 0, healedToolCalls = 0, loopTrimmedTokens = 0
    public internal(set) var promptTokens, completionTokens, cachedPromptTokens, cacheWriteTokens, cacheHitPercent: Int?
    public internal(set) var reservedMicroUSD, chargedMicroUSD: UInt64?; public internal(set) var spendStatus: SpendReceipt.Status?
    public internal(set) var sentReceipt: SentCloudReceipt?; public internal(set) var stage = Stage.rewording, took: Duration?, messages: [Message] = []
    public init(sender: Sender, senderName: String? = nil) { self.sender = sender; self.senderName = senderName }
    mutating func end(_ stage: Stage) { self.stage = stage; took = clock.duration(to: .now) }
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    public static func breakUIFixture(
        senderName: String, destination: String?, model: String?, leanTokensSaved: Int, healedToolCalls: Int,
        loopTrimmedTokens: Int, cachedPromptTokens: Int?, cacheHitPercent: Int?, shielded: Int, restored: Int, reworded: Int, projectName: String?
    ) -> AgentRequest {
        var r = AgentRequest(sender: .agent, senderName: senderName)
        r.route = .local; r.destination = destination; r.model = model; r.leanTokensSaved = leanTokensSaved; r.healedToolCalls = healedToolCalls
        r.loopTrimmedTokens = loopTrimmedTokens; r.cachedPromptTokens = cachedPromptTokens; r.cacheHitPercent = cacheHitPercent
        r.shielded = shielded > 0 ? shielded : nil; r.restoredPlaceholderCount = restored; r.reworded = reworded > 0 ? reworded : nil
        r.projectName = projectName; r.stage = .answered; r.took = .milliseconds(4200); return r
    }
    #endif
}

struct AgentStore {
    let file: URL, key: SymmetricKey; private static let tag = Data("agents".utf8)
    func load() throws -> [AgentApp] {
        try JSONDecoder().decode([AgentApp].self, from: ChaChaPoly.open(try ChaChaPoly.SealedBox(combined: Data(contentsOf: file)), using: key, authenticating: Self.tag))
    }
    func save(_ apps: [AgentApp]) throws {
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        try ConversationStore.replace(file, with: try ChaChaPoly.seal(JSONEncoder().encode(apps), using: key, authenticating: Self.tag).combined)
    }
}

enum Pass {
    static func make() -> String { "cloak-" + SymmetricKey(size: .bits256).withUnsafeBytes { $0.map { String(format: "%02x", $0) }.joined() } }
    static func fingerprint(_ pass: some StringProtocol) -> Data { Data(SHA256.hash(data: Data(pass.utf8))) }
    static func same(_ a: Data, _ b: Data) -> Bool { a.count == b.count && zip(a, b).reduce(0) { $0 | ($1.0 ^ $1.1) } == 0 }
}

/// Loopback 127.0.0.1 OpenAI/Anthropic/Context API gateway for Connected Apps and guest agents.
@MainActor @Observable
public final class Door {
    public enum State: Equatable, Sendable { case closed, open, refused(Refusal) }
    public enum Refusal: Equatable, Sendable { case appsUnread, portTaken(UInt16), address }
    public struct TripwirePrompt: Identifiable, Sendable, Equatable {
        public let id: UUID, appName, destination: String, secretKinds: [String], canRerouteLocal: Bool, timeoutSeconds: TimeInterval
        public init(id: UUID = UUID(), appName: String, destination: String, secretKinds: [String], canRerouteLocal: Bool, timeoutSeconds: TimeInterval = 8) {
            self.id = id; self.appName = appName; self.destination = destination; self.secretKinds = secretKinds; self.canRerouteLocal = canRerouteLocal; self.timeoutSeconds = timeoutSeconds
        }
    }
    public enum TripwireDecision: Sendable, Equatable { case block, scrubAndSend, rerouteLocal }
    @ObservationIgnored public var onSecretTripwire: (@MainActor (TripwirePrompt) async -> TripwireDecision)?

    public enum MacRoute: String, Codable, CaseIterable, Identifiable, Equatable, Hashable, Sendable {
        case local, near, venice, surplus, tempo, zkapi
        case primeInference = "prime_inference", openRouter = "openrouter", engy, deepInfra = "deepinfra", akashMl = "akashml", chutes
        case orbioIncognito = "orbio_incognito", orbioGateway = "orbio_gateway"
        case openGradientPrivate = "opengradient_private", openGradientVerified = "opengradient_verified", phala
        public var id: Self { self }; public var isCloud: Bool { self != .local }
        public var isCompatCloud: Bool { switch self { case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified: true; default: false } }
        public var providerName: String { switch self {
        case .local: "Local"; case .near: "NEAR AI"; case .venice: "Venice"; case .surplus: "Surplus"; case .tempo: "Boundless"; case .zkapi: "Anon Inference"
        case .primeInference: "Prime Inference"; case .openRouter: "OpenRouter"; case .engy: "Engy"; case .deepInfra: "DeepInfra"; case .akashMl: "AkashML"; case .chutes: "Chutes"
        case .orbioIncognito: "Orbio Incognito"; case .orbioGateway: "Orbio Gateway"
        case .openGradientPrivate: "OpenGradient Private"; case .openGradientVerified: "OpenGradient Verified"; case .phala: "Phala"
        } }
        public var title: String { switch self {
        case .local: "Local · Free"; case .near: "NEAR AI"; case .venice: "Venice · DIEM / Credits or Base USDC"
        case .surplus: "Surplus · Base USDC x402 / Key"; case .tempo: "Boundless · Tempo USDC.e"; case .zkapi: "Anon Inference · Unlinkable ETH"
        case .primeInference: "Prime Inference · API Key"; case .openRouter: "OpenRouter · API Key / PKCE"
        case .engy: "Engy (SN53) · API Key"; case .deepInfra: "DeepInfra · Direct API Key"
        case .akashMl: "AkashML · Direct API Key"; case .chutes: "Chutes (SN64) · API Key"
        case .orbioIncognito: "Orbio Incognito · Attested Private Text"; case .orbioGateway: "Orbio Gateway · Standard Cloud"
        case .openGradientPrivate: "OpenGradient Private · Confidential OHTTP"; case .openGradientVerified: "OpenGradient Verified · Base $OPG x402"
        case .phala: "Phala · Hardware TEE"
        } }
        public var usesSpendLedger: Bool { self != .local && self != .near }
    }

    public struct Parts: Sendable {
        let reword: @Sendable ([String]) async throws(RewriteStop) -> [String], queue: PayQueue, exchange: Exchange
        let wallet: @Sendable () async throws -> String?, key: Remote.Key, sealing: @Sendable () async throws -> SymmetricKey?
        let macRoute: @Sendable () -> MacRoute, routeAllowed: @Sendable (MacRoute) -> String?
        let localModels, nearModels, veniceModels, surplusModels, phalaModels: @Sendable () async throws -> Data
        let localComplete, localEmbeddings, nearComplete, phalaComplete: @Sendable (Data) async throws -> Data
        let veniceComplete, surplusComplete: @Sendable (Data, String) async throws -> Data
        let compatModels: @Sendable (MacRoute) async throws -> Data
        let compatComplete: @Sendable (MacRoute, Data, String) async throws -> Data
        let decisionServerURL, preferredVeniceModel, preferredSurplusModel, forcedModel: @Sendable () -> String?
        let venicePays: @Sendable () -> VeniceChat.Pays, preferredModel: @Sendable (Payment) -> String?
        let spendLedger: SpendLedger, spendPolicy: @Sendable () -> SpendPolicy, requestMaxMicroUSD: @Sendable (Payment) -> UInt64
        let privacyPolicy: @Sendable () -> PrivacyShieldPolicy, privacyPolicyForProject: @Sendable (UUID?) -> (policy: PrivacyShieldPolicy, projectName: String?)
        let routeTransportDescription: @Sendable (MacRoute) -> String, boundlessAttribution: @Sendable () -> Bool
        let neuralDetector: NeuralSpanDetector?, autoFailoverRoutes: @Sendable (MacRoute) -> [MacRoute]
        let onRailOutcome: @Sendable (MacRoute, String?, Bool, String?, Bool) -> Void, contextProvider: @Sendable (UUID?) -> LocalContextSnapshot
        let remoteMCPPolicy: @Sendable () -> (dataDir: String, securityProfile: String, offlineEnforced: Bool)
        let taskmarketDataDir: @Sendable () -> String?

        public init(
            reword: @escaping @Sendable ([String]) async throws(RewriteStop) -> [String], queue: PayQueue,
            exchange: @escaping Exchange, wallet: @escaping @Sendable () async throws -> String?, key: @escaping Remote.Key,
            sealing: @escaping @Sendable () async throws -> SymmetricKey?, macPayment: @escaping @Sendable () -> Payment = { .zkapi },
            macRoute: (@Sendable () -> MacRoute)? = nil, routeAllowed: @escaping @Sendable (MacRoute) -> String? = { _ in nil },
            localModels: @escaping @Sendable () async throws -> Data = { Data(#"{"object":"list","data":[{"id":"cloak-local"}]}"#.utf8) },
            localComplete: (@Sendable (Data) async throws -> Data)? = nil, localEmbeddings: (@Sendable (Data) async throws -> Data)? = nil,
            decisionServerURL: @escaping @Sendable () -> String? = { nil },
            nearModels: @escaping @Sendable () async throws -> Data = { Data(#"{"object":"list","data":[{"id":"Qwen/Qwen3.8-27B","object":"model","owned_by":"near-ai"}]}"#.utf8) },
            nearComplete: (@Sendable (Data) async throws -> Data)? = nil, veniceModels: (@Sendable () async throws -> Data)? = nil,
            veniceComplete: (@Sendable (Data, String) async throws -> Data)? = nil, venicePays: @escaping @Sendable () -> VeniceChat.Pays = { .wallet },
            preferredVeniceModel: @escaping @Sendable () -> String? = { nil }, surplusModels: (@Sendable () async throws -> Data)? = nil,
            surplusComplete: (@Sendable (Data, String) async throws -> Data)? = nil, preferredSurplusModel: @escaping @Sendable () -> String? = { nil },
            compatModels: (@Sendable (MacRoute) async throws -> Data)? = nil,
            compatComplete: (@Sendable (MacRoute, Data, String) async throws -> Data)? = nil,
            phalaModels: (@Sendable () async throws -> Data)? = nil, phalaComplete: (@Sendable (Data) async throws -> Data)? = nil,
            preferredModel: @escaping @Sendable (Payment) -> String? = { _ in nil }, forcedModel: @escaping @Sendable () -> String? = { nil },
            spendLedger: SpendLedger = SpendLedger(), spendPolicy: @escaping @Sendable () -> SpendPolicy = { .disabled },
            requestMaxMicroUSD: @escaping @Sendable (Payment) -> UInt64 = { _ in 50_000 },
            privacyPolicy: @escaping @Sendable () -> PrivacyShieldPolicy = { .disabled },
            privacyPolicyForProject: (@Sendable (UUID?) -> (policy: PrivacyShieldPolicy, projectName: String?))? = nil,
            routeTransportDescription: (@Sendable (MacRoute) -> String)? = nil, boundlessAttribution: @escaping @Sendable () -> Bool = { false },
            neuralDetector: NeuralSpanDetector? = nil, autoFailoverRoutes: @escaping @Sendable (MacRoute) -> [MacRoute] = { _ in [] },
            onRailOutcome: @escaping @Sendable (MacRoute, String?, Bool, String?, Bool) -> Void = { _, _, _, _, _ in },
            contextProvider: @escaping @Sendable (UUID?) -> LocalContextSnapshot = { _ in .empty },
            remoteMCPPolicy: (@Sendable () -> (dataDir: String, securityProfile: String, offlineEnforced: Bool))? = nil,
            taskmarketDataDir: @escaping @Sendable () -> String? = { nil }
        ) {
            self.reword = reword; self.queue = queue; self.exchange = exchange; self.wallet = wallet; self.key = key; self.sealing = sealing
            self.macRoute = macRoute ?? { switch macPayment() { case .zkapi: .zkapi; case .tempo: .tempo; case .venice: .venice } }
            self.routeAllowed = routeAllowed; self.localModels = localModels; self.decisionServerURL = decisionServerURL; self.nearModels = nearModels
            self.localComplete = localComplete ?? { _ in throw Failure(503, "local_unavailable", "Local inference is not configured for Connected Apps.") }
            self.localEmbeddings = localEmbeddings ?? { _ in throw Failure(503, "local_embeddings_unavailable", "No local embedding model or server is configured.") }
            self.nearComplete = nearComplete ?? { _ in throw Failure(503, "near_unavailable", "NEAR AI is not set up for Connected Apps.") }
            self.veniceModels = veniceModels ?? { throw Failure(503, "venice_unavailable", "Venice AI is not configured for Connected Apps.") }
            self.veniceComplete = veniceComplete ?? { _, _ in throw Failure(503, "venice_unavailable", "Venice AI is not configured for Connected Apps.") }
            self.venicePays = venicePays; self.preferredVeniceModel = preferredVeniceModel
            self.surplusModels = surplusModels ?? { throw Failure(503, "surplus_unavailable", "Surplus Intelligence is not configured for Connected Apps.") }
            self.surplusComplete = surplusComplete ?? { _, _ in throw Failure(503, "surplus_unavailable", "Surplus Intelligence is not configured for Connected Apps.") }
            self.compatModels = compatModels ?? { r in throw Failure(503, "provider_unavailable", "\(r.providerName) is not configured for Connected Apps.") }
            self.compatComplete = compatComplete ?? { r, _, _ in throw Failure(503, "provider_unavailable", "\(r.providerName) is not configured for Connected Apps.") }
            self.phalaModels = phalaModels ?? { throw Failure(503, "phala_unavailable", "Phala is not set up for Connected Apps.") }
            self.phalaComplete = phalaComplete ?? { _ in throw Failure(503, "phala_unavailable", "Phala is not set up for Connected Apps.") }
            self.preferredSurplusModel = preferredSurplusModel; self.preferredModel = preferredModel; self.forcedModel = forcedModel
            self.spendLedger = spendLedger; self.spendPolicy = spendPolicy; self.requestMaxMicroUSD = requestMaxMicroUSD
            self.privacyPolicy = privacyPolicy; self.privacyPolicyForProject = privacyPolicyForProject ?? { _ in (privacyPolicy(), nil) }
            self.routeTransportDescription = routeTransportDescription ?? { switch $0 {
            case .local: "On this Mac"; case .near: "Hardware-attested NEAR enclave · \(Near.encryptionLabel)"; case .venice: "Venice AI"
            case .surplus: "Surplus Intelligence"; case .tempo: "Tor · Boundless (Tempo USDC.e)"; case .zkapi: "Tor · fresh circuit · unlinkable zkAPI"
            case .primeInference: "Direct HTTPS · Prime Inference"; case .openRouter: "Direct HTTPS · OpenRouter"; case .engy: "Direct HTTPS · Engy (SN53)"
            case .deepInfra: "Direct HTTPS · DeepInfra"; case .akashMl: "Direct HTTPS · AkashML"; case .chutes: "Standard HTTPS · Chutes (SN64)"
            case .orbioIncognito: "Attested E2EE · Orbio Incognito"; case .orbioGateway: "Standard HTTPS · Orbio Gateway"
            case .openGradientPrivate: "Confidential OHTTP · OpenGradient TEE"; case .openGradientVerified: "Pinned TLS + Base $OPG x402 · OpenGradient TEE"
            case .phala: "Hardware-checked Phala gateway"
            } }
            self.boundlessAttribution = boundlessAttribution; self.neuralDetector = neuralDetector
            self.autoFailoverRoutes = autoFailoverRoutes; self.onRailOutcome = onRailOutcome; self.contextProvider = contextProvider
            self.remoteMCPPolicy = remoteMCPPolicy ?? { ("", "privateCloud", false) }
            self.taskmarketDataDir = taskmarketDataDir
        }
    }

    public struct ConnectionCheck: Equatable, Sendable {
        public let ok: Bool, summary: String, modelCount: Int, latencyMs: Int?
        public init(ok: Bool, summary: String, modelCount: Int = 0, latencyMs: Int? = nil) { self.ok = ok; self.summary = summary; self.modelCount = modelCount; self.latencyMs = latencyMs }
    }

    public private(set) var state = State.closed; public private(set) var apps: [AgentApp] = []; public private(set) var problem: String?
    public private(set) var requests: [AgentRequest] = []; public private(set) var spendSnapshot: SpendSnapshot = .empty; public private(set) var isPaused = false
    public static let latest = 20; public let permissionCenter: PermissionCenter

    private enum Access { case unread, loading(Task<Void, Never>), read(SymmetricKey?), failed }
    private enum Side { case mac, guest }
    private enum Routing { case preparing, dropped, sending, unread, answered }
    private enum Routed: Sendable { case answer(HTTPResponse), stopped(AgentRequest.ID, Failure), ready(Ready), sent(AgentRequest.ID, Result<HTTPResponse, Failure>), ended }
    private struct ModelPricing: Sendable, Equatable { let protocolCapMicroUSD: UInt64?, inputPerMillionUSD, outputPerMillionUSD: Double? }
    private struct SessionKey: Hashable, Sendable { let app: UUID; let session: String? }
    private struct Ready: Sendable {
        enum Way: Sendable {
            case payer, wallet(DepositStore), local, near, venice(VeniceChat.Pays), surplus, phala, compat(MacRoute)
            var route: MacRoute { switch self { case .payer: .zkapi; case .wallet: .tempo; case .local: .local; case .near: .near; case .venice: .venice; case .surplus: .surplus; case .phala: .phala; case .compat(let r): r } }
        }
        enum WireFormat: Sendable { case chatCompletions, anthropic(model: String), responses(model: String) }
        let app: UUID, sessionKey: SessionKey, listed: AgentRequest.ID, body: Data, identity: String, streaming: Bool, wire: WireFormat
        let reservationID, permissionHoldID: UUID?, estimatedMaxMicroUSD: UInt64, pricing: ModelPricing?, restoreMap: RedactionMap?, degradedPrivacyReason: String?, way: Way
        let declaredTools: [String], scanSecretsOnHeal: Bool
        let taskID, appName: String?
        let economyDecision, economyReason: String?
    }
    private enum RequestWire: Sendable { case chatCompletions, anthropic, responses }
    private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ s: URLSession, task: URLSessionTask, willPerformHTTPRedirection r: HTTPURLResponse, newRequest req: URLRequest) async -> URLRequest? { nil }
    }

    private var opened: UInt16?; private var serving: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var access = Access.unread; @ObservationIgnored private var listener: NWListener?; @ObservationIgnored private var openWaiters: [CheckedContinuation<Void, Never>] = []
    @ObservationIgnored private var openingTask: Task<Void, Never>?; @ObservationIgnored private var openingPort: UInt16?; @ObservationIgnored private var openGeneration: UInt64 = 0
    @ObservationIgnored private let file: URL; @ObservationIgnored private let walletFolder: URL; @ObservationIgnored private let parts: Parts; @ObservationIgnored private let chosen: () -> UInt16; @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "door")
    @ObservationIgnored private var preparingCancels: [UUID: (app: UUID, isMacUserApp: Bool, cancel: (Bool) -> Void, blockCloud: () -> Void)] = [:]
    @ObservationIgnored private var memories: [SessionKey: Memory] = [:]; @ObservationIgnored private var memorySessionOrder: [SessionKey] = []
    @ObservationIgnored private var redactionMaps: [SessionKey: RedactionMap] = [:]; @ObservationIgnored private var redactionSessionOrder: [SessionKey] = []; @ObservationIgnored private var probeFingerprints: Set<Data> = []
    @ObservationIgnored private var memoryTurns: [SessionKey: Task<Void, Never>] = [:]; @ObservationIgnored private var appFlush: Task<Void, Never>?; @ObservationIgnored private var modelsCache: [MacRoute: (data: Data, at: Date)] = [:]
    @ObservationIgnored private var boxes: [UUID: (pass: String, fingerprint: Data, payment: Payment)] = [:]

    private static let probeAppID = UUID(uuidString: "00000000-0000-0000-0000-000000000001")!, modelsCacheTTL: TimeInterval = 60, maxSessionScopes = 64
    private static let cloudSwitchedOff = Failure(403, "private_cloud_off", "Private cloud was switched off for this app before sending. Try the request again.")
    private static let unreadable = Failure(502, "invalid_upstream_response", "The provider's answer did not read.")
    private nonisolated static let fallbackInputPerMillionUSD = 5.0, fallbackOutputPerMillionUSD = 15.0, defaultUnboundedOutputTokens = 4_096, minAllowedOutputTokens = 64

    public init(file: URL, wallet: URL, parts: Parts, permissionCenter: PermissionCenter? = nil, port: @escaping () -> UInt16) {
        self.file = file; self.walletFolder = wallet; self.parts = parts; self.permissionCenter = permissionCenter ?? PermissionCenter(); self.chosen = port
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
    /// Active Context API grants that can actually be exercised right now (Door unpaused and owning app unpaused).
    public var liveActiveGrants: [PermissionGrant] {
        guard !isPaused else { return [] }
        let activeAppIDs = Set(apps.filter { !$0.policy.isPaused }.map(\.id))
        return permissionCenter.activeGrants.filter { activeAppIDs.contains($0.appID) }
    }

    public func setPaused(_ paused: Bool) {
        guard isPaused != paused else { return }; isPaused = paused
        if paused {
            let pending = preparingCancels.filter { $0.value.isMacUserApp }; pending.keys.forEach { preparingCancels.removeValue(forKey: $0) }; pending.values.forEach { $0.cancel(false) }
            logger.notice("connected apps paused; cancelled \(pending.count, privacy: .public) queued request(s)")
        } else { logger.notice("connected apps resumed") }
    }

    public func effectiveRoute(for app: AgentApp) -> MacRoute { app.policy.localOnly ? .local : (app.policy.route ?? parts.macRoute()) }
    public func configuredCloudRoute(for app: AgentApp) -> MacRoute? { configuredRoutes(primary: app.policy.route ?? parts.macRoute(), policy: app.policy).first { $0.isCloud && parts.routeAllowed($0) == nil } }

    @discardableResult
    public func updateAppPolicy(_ id: UUID, _ mutate: (inout AgentAppPolicy) -> Void) -> Bool {
        guard case .read(let key?) = access, let index = apps.firstIndex(where: { $0.id == id }) else { return false }
        var updated = apps, policy = updated[index].policy; let previous = policy; mutate(&policy)
        if let m = policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) { policy.modelOverride = m.isEmpty ? nil : m }
        var seen: Set<MacRoute> = []; policy.allowedAlternatives = policy.allowedAlternatives.filter { $0 != policy.route && seen.insert($0).inserted }
        updated[index].policy = policy; guard keep(updated, key: key) else { return false }
        if policy.localOnly && !previous.localOnly { for p in preparingCancels.values where p.isMacUserApp && p.app == id { p.blockCloud() } }
        if !previous.isPaused && policy.isPaused {
            let keys = preparingCancels.compactMap { $0.value.isMacUserApp && $0.value.app == id ? $0.key : nil }
            keys.forEach { preparingCancels.removeValue(forKey: $0)?.cancel(false) }
            logger.notice("paused app \(updated[index].name, privacy: .public); cancelled \(keys.count, privacy: .public) queued request(s)")
        }
        return true
    }

    @discardableResult public func setAppPaused(_ id: UUID, paused: Bool) -> Bool { updateAppPolicy(id) { $0.isPaused = paused } }
    public func refreshSpendSnapshot() async { spendSnapshot = await parts.spendLedger.snapshot() }
    public func allSpendReceipts() async -> [SpendReceipt] { await parts.spendLedger.allReceipts() }
    public func clearSpendReceipts() async { await parts.spendLedger.clearHistory(); spendSnapshot = await parts.spendLedger.snapshot() }
    @discardableResult public func recoverCorruptSpendLedger(carryForwardMicroUSD: UInt64 = 0) async -> URL? {
        let q = await parts.spendLedger.acknowledgeAndResetCorruptLedger(carryForwardSpentTodayMicroUSD: carryForwardMicroUSD)
        spendSnapshot = await parts.spendLedger.snapshot(); return q
    }

    public func load() async {
        spendSnapshot = await parts.spendLedger.snapshot()
        switch access { case .read: return; case .loading(let t): await t.value; return; case .unread, .failed: break }
        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                guard FileManager.default.fileExists(atPath: self.file.path) else { self.access = .read(nil); return }
                guard let key = try await self.parts.sealing() else { throw CocoaError(.fileReadNoPermission) }
                self.apps = try AgentStore(file: self.file, key: key).load(); self.access = .read(key); self.problem = nil
            } catch {
                self.logger.error("cannot read the apps: \(String(describing: error), privacy: .public)")
                self.access = .failed; self.problem = "Cloak couldn't read your apps."
            }
        }
        access = .loading(task); await task.value
    }

    public func add(_ name: String) async -> String? {
        let name = String(name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(AgentApp.maxNameLength)); guard !name.isEmpty else { return nil }; await load()
        let key: SymmetricKey
        switch access {
        case .read(let found?): key = found
        case .read(nil):
            do { guard let made = try await parts.sealing() else { throw CocoaError(.fileReadNoPermission) }; key = made; access = .read(made) }
            catch { logger.error("cannot get the key for the apps: \(String(describing: error), privacy: .public)"); problem = "Cloak couldn't keep the app."; return nil }
        case .unread, .loading, .failed: return nil
        }
        guard !Task.isCancelled else { return nil }; let pass = Pass.make()
        return keep(apps + [AgentApp(id: UUID(), name: name, added: .now, fingerprint: Pass.fingerprint(pass))], key: key) ? pass : nil
    }

    public func remove(_ id: UUID) {
        guard case .read(let key?) = access, keep(apps.filter { $0.id != id }, key: key) else { return }
        memories = memories.filter { $0.key.app != id }; memorySessionOrder.removeAll { $0.app == id }
        redactionMaps = redactionMaps.filter { $0.key.app != id }; redactionSessionOrder.removeAll { $0.app == id }
        permissionCenter.revokeAll(for: id)
    }

    private func keep(_ apps: [AgentApp], key: SymmetricKey) -> Bool {
        appFlush?.cancel(); appFlush = nil
        do { try AgentStore(file: file, key: key).save(apps); self.apps = apps; problem = nil; return true }
        catch { logger.error("cannot keep the apps: \(String(describing: error), privacy: .public)"); problem = "Cloak couldn't keep the change to your apps."; return false }
    }

    private func scheduleKeep(key: SymmetricKey) {
        appFlush?.cancel(); let store = AgentStore(file: file, key: key)
        appFlush = Task { try? await Task.sleep(for: .milliseconds(500)); guard !Task.isCancelled else { return }; do { try store.save(apps) } catch { logger.error("cannot keep the apps: \(String(describing: error), privacy: .public)") } }
    }

    public func open() async {
        let targetPort = chosen()
        if let activeOpen = openingTask, openingPort == targetPort { await activeOpen.value; return }
        if listener != nil && opened == targetPort {
            if state == .closed { await withCheckedContinuation { openWaiters.append($0) } }
            return
        }
        openingTask?.cancel(); openGeneration &+= 1; let gen = openGeneration
        openingPort = targetPort
        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            defer { if self.openGeneration == gen { self.openingTask = nil; self.openingPort = nil } }
            self.listener?.cancel(); self.listener = nil; self.resumeOpenWaiters()
            await self.load()
            guard self.openGeneration == gen, !Task.isCancelled else { return }
            guard case .read = self.access else { self.state = .refused(.appsUnread); return }
            let port = self.chosen()
            guard let ep = NWEndpoint.Port(rawValue: port) else { self.opened = nil; self.state = .refused(.address); return }
            self.opened = port; self.state = .closed
            let params = NWParameters.tcp; params.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: ep); params.allowLocalEndpointReuse = false; params.acceptLocalOnly = true
            let listener: NWListener
            do { listener = try NWListener(using: params) } catch {
                self.logger.error("door cannot listen: \(String(describing: error), privacy: .public)")
                self.opened = nil; self.state = .refused(.address); return
            }
            listener.stateUpdateHandler = { [weak self, weak listener] change in MainActor.assumeIsolated { guard let self, let listener, self.listener === listener else { return }; self.changed(change) } }
            listener.newConnectionHandler = { [weak self] conn in MainActor.assumeIsolated { guard let self else { return conn.cancel() }; conn.start(queue: .main); self.accept(conn, from: .mac) } }
            self.listener = listener; listener.start(queue: .main)
            if self.listener === listener && self.state == .closed { await withCheckedContinuation { self.openWaiters.append($0) } }
        }
        openingTask = task
        await task.value
    }

    private func resumeOpenWaiters() { let w = openWaiters; openWaiters = []; w.forEach { $0.resume() } }

    private func changed(_ change: NWListener.State) {
        switch change {
        case .ready:
            if opened == 0, let bound = listener?.port?.rawValue { opened = bound }
            logger.info("door open on 127.0.0.1:\(self.port, privacy: .public)"); state = .open; resumeOpenWaiters()
        case .failed(let error), .waiting(let error):
            let attempted = port; logger.error("door refused: \(String(describing: error), privacy: .public)")
            listener?.cancel(); listener = nil; opened = nil; state = .refused(error == .posix(.EADDRINUSE) ? .portTaken(attempted) : .address); resumeOpenWaiters()
        case .cancelled: resumeOpenWaiters()
        default: break
        }
    }

    public func close() async {
        openGeneration &+= 1; openingTask?.cancel(); openingTask = nil; openingPort = nil
        listener?.cancel(); listener = nil; if state == .open { logger.info("door closed") }
        state = .closed; opened = nil; resumeOpenWaiters()
        let pending = Array(preparingCancels.values); preparingCancels.removeAll(); pending.forEach { $0.cancel(true) }
        let active = Array(serving.values); active.forEach { $0.cancel() }; for t in active { await t.value }
        for c in boxes.keys {
            memories = memories.filter { $0.key.app != c }; memorySessionOrder.removeAll { $0.app == c }
            memoryTurns = memoryTurns.filter { $0.key.app != c }
        }
        redactionMaps = [:]; redactionSessionOrder = []; probeFingerprints.removeAll(); boxes = [:]
        if let pending = appFlush { pending.cancel(); appFlush = nil; if case .read(let key?) = access { try? AgentStore(file: file, key: key).save(apps) } }
    }

    private static func sanitizedSessionID(from headers: [String: String]) -> String? {
        guard let raw = headers["x-cloak-session-id"]?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return nil }
        let clean = String(raw.unicodeScalars.filter { $0.isASCII && $0.value >= 0x21 && $0.value <= 0x7E }.prefix(128))
        return clean.isEmpty ? nil : clean
    }

    private static func sanitizedTaskID(from headers: [String: String]) -> String? {
        guard let raw = headers["x-cloak-task-id"]?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return nil }
        let clean = String(raw.unicodeScalars.filter { $0.isASCII && (CharacterSet.alphanumerics.contains($0) || $0 == "-" || $0 == "_") }.prefix(96))
        return clean.isEmpty ? nil : clean
    }

    private static func requestsLocalOnly(headers: [String: String], model: String) -> Bool {
        let hdr = headers["x-cloak-route"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "local"
        let lower = model.lowercased()
        return hdr || lower == "cloak-local-only" || lower == "cloak/cloak-local-only"
    }

    private static func requestsEconomyAuto(headers: [String: String], model: String) -> Bool {
        let hdr = headers["x-cloak-route"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let lower = model.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return hdr == "economy" || hdr == "auto-economy" || lower == "cloak-auto-economy" || lower == "cloak/cloak-auto-economy" || lower == "auto-economy"
    }

    private func touchRedactionSession(_ key: SessionKey) {
        guard key.session != nil else { return }
        redactionSessionOrder.removeAll { $0 == key }; redactionSessionOrder.append(key)
        while redactionSessionOrder.count > Self.maxSessionScopes { redactionMaps.removeValue(forKey: redactionSessionOrder.removeFirst()) }
    }

    private func touchMemorySession(_ key: SessionKey) {
        guard key.session != nil else { return }
        memorySessionOrder.removeAll { $0 == key }; memorySessionOrder.append(key)
        while memorySessionOrder.count > Self.maxSessionScopes { memories.removeValue(forKey: memorySessionOrder.removeFirst()) }
    }

    private func rewriteInOrder(for sessionKey: SessionKey, asked: Asked) async throws(Failure) -> (identity: String, messages: [[UInt8]]) {
        let prev = memoryTurns[sessionKey], (done, release) = AsyncStream<Void>.makeStream(), marker = Task { for await _ in done {} }
        memoryTurns[sessionKey] = marker; defer { release.finish(); if memoryTurns[sessionKey] == marker { memoryTurns[sessionKey] = nil } }
        if let prev { await prev.value }; guard !Task.isCancelled else { throw Failure(503, "cloak_stopped", "Cloak was paused or stopped.") }
        var memory = memories[sessionKey] ?? Memory(); let identity = memory.identity(for: asked.messages)
        let (messages, transcript) = try await memory.rewrite(asked, reword: parts.reword); memory.transcript = transcript
        if apps.contains(where: { $0.id == sessionKey.app }) || boxes[sessionKey.app] != nil { memories[sessionKey] = memory; touchMemorySession(sessionKey) }
        return (identity, messages)
    }

    public func pass(for conversation: UUID, paying payment: Payment) -> String? {
        guard state == .open else { return nil }; if let b = boxes[conversation] { return b.pass }
        let p = Pass.make(); boxes[conversation] = (p, Pass.fingerprint(p), payment); return p
    }
    public func reworded(for conversation: UUID) -> String? {
        guard boxes[conversation] != nil, let user = memories[SessionKey(app: conversation, session: nil)]?.transcript.last(where: { $0.user != nil })?.user else { return nil }
        return Self.text(ofUser: user)
    }
    private nonisolated static func text(ofUser message: [UInt8]) -> String? {
        guard let content = (try? GoJSON.read(message))?.members?["content"] else { return nil }
        switch content.value {
        case .string(let text): return text
        case .array(let parts):
            let ts = parts.compactMap { p -> String? in guard let m = p.members, (try? m["type"]?.string()) == "text", case .string(let t)? = m["text"]?.value, !Asked.isBlank(t) else { return nil }; return t }
            return ts.isEmpty ? nil : ts.joined(separator: "\n")
        default: return nil
        }
    }
    public func accept(guest socket: Int32) { guard state == .open else { Darwin.close(socket); return }; if let link = GuestLink.take(socket) { accept(link, from: .guest) } }

    public func verifyConnection(using apiKey: String? = nil) async -> ConnectionCheck {
        guard state == .open else { return ConnectionCheck(ok: false, summary: "Cloak Incognito is closed. Start Cloak to open 127.0.0.1:\(port).") }
        let usedProbe = apiKey?.isEmpty ?? true, pass = usedProbe ? Pass.make() : apiKey!, currentPort = port
        let probeFP: Data? = usedProbe ? Pass.fingerprint(pass) : nil
        if let probeFP { probeFingerprints.insert(probeFP) }
        defer { if let probeFP { probeFingerprints.remove(probeFP) } }
        guard let url = URL(string: "http://127.0.0.1:\(currentPort)/v1/models"), url.user == nil, url.password == nil, url.host()?.lowercased() == "127.0.0.1" else {
            return ConnectionCheck(ok: false, summary: "Invalid local Cloak Incognito address.")
        }
        var req = URLRequest(url: url); req.httpMethod = "GET"; req.timeoutInterval = 15; req.setValue("Bearer \(pass)", forHTTPHeaderField: "Authorization"); req.setValue("1", forHTTPHeaderField: "X-Cloak-Health-Check")
        let cfg = URLSessionConfiguration.ephemeral; cfg.connectionProxyDictionary = [:]; cfg.httpCookieStorage = nil; cfg.httpShouldSetCookies = false; cfg.urlCache = nil
        let session = URLSession(configuration: cfg, delegate: NoRedirectDelegate(), delegateQueue: nil); defer { session.invalidateAndCancel() }
        let started = ContinuousClock.now
        do {
            let (data, res) = try await session.data(for: req), elapsed = started.duration(to: .now)
            let ms = max(1, Int(elapsed.components.seconds * 1000 + elapsed.components.attoseconds / 1_000_000_000_000_000))
            guard let http = res as? HTTPURLResponse else { return ConnectionCheck(ok: false, summary: "Cloak Incognito returned a non-HTTP response.", latencyMs: ms) }
            if http.statusCode == 200, let ids = Self.orderedIDs(data) {
                return ConnectionCheck(ok: true, summary: "Connected on 127.0.0.1:\(currentPort) · \(ids.count) \(ids.count == 1 ? "model" : "models") ready", modelCount: ids.count, latencyMs: ms)
            }
            if let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any], let msg = (root["error"] as? [String: Any])?["message"] as? String, !msg.isEmpty {
                return ConnectionCheck(ok: false, summary: msg, latencyMs: ms)
            }
            return ConnectionCheck(ok: false, summary: "Cloak Incognito answered HTTP \(http.statusCode).", latencyMs: ms)
        } catch { return ConnectionCheck(ok: false, summary: error.localizedDescription) }
    }

    private func accept(_ connection: some Link, from side: Side) { let id = UUID(); serving[id] = Task { await serve(connection, from: side); serving[id] = nil } }

    private func serve(_ connection: some Link, from side: Side) async {
        let started = ContinuousClock.now, limit = Task { try? await Task.sleep(for: HTTPRequest.readLimit); if !Task.isCancelled { connection.cancel() } }
        var isAnthropic = false
        do {
            let (req, after) = try await HTTPRequest.head(connection); isAnthropic = req.path.hasPrefix("/v1/messages")
            if side == .mac, let remote = try admitRemoteMCPBridge(req) {
                let body = try await req.body(after: after, from: connection); limit.cancel()
                let pol = parts.remoteMCPPolicy()
                let dataDir = pol.dataDir.isEmpty ? file.deletingLastPathComponent().path : pol.dataDir
                let resp = await LocalContextAPI.handleRemoteBridge(req, body: body, lease: remote, dataDir: dataDir, permissionCenter: permissionCenter, snapshot: parts.contextProvider(nil))
                await answer(resp, on: connection, since: started)
                return
            }
            let (app, route) = try admit(req, from: side), body = try await req.body(after: after, from: connection); limit.cancel()
            await routing(req, body: body, for: app, route: route, from: side, on: connection, since: started)
        } catch let f as Failure { limit.cancel(); await answer(f.response(anthropic: isAnthropic), on: connection, since: started) }
        catch { limit.cancel(); connection.cancel() }
    }

    private func answer(_ response: HTTPResponse, on connection: some Link, since started: ContinuousClock.Instant) async {
        await connection.write(response.bytes, final: true); connection.cancel()
        logger.info("door answered \(response.status, privacy: .public) after \(started.duration(to: .now), privacy: .public)")
    }

    private func routing(_ request: HTTPRequest, body: [UInt8], for app: UUID, route: MacRoute, from side: Side, on connection: some Link, since started: ContinuousClock.Instant) async {
        let isAnthropic = request.path.hasPrefix("/v1/messages"), preparingID = UUID()
        func finish(_ response: HTTPResponse, at stage: inout Routing) async { guard stage == .preparing || stage == .sending else { return }; await answer(response, on: connection, since: started); stage = .answered }
        var pausedWhilePreparing = false, stoppedWhilePreparing = false, cloudBlockedWhilePreparing = false; defer { preparingCancels.removeValue(forKey: preparingID) }
        await withTaskGroup(of: Routed.self) { group in
            group.addTask { await connection.ended(); return .ended }
            let routeTask = Task { await self.route(request, body: body, for: app, route: route, from: side) }
            if app != Self.probeAppID {
                preparingCancels[preparingID] = (app: app, isMacUserApp: side == .mac, cancel: { closing in if closing { stoppedWhilePreparing = true } else { pausedWhilePreparing = true }; routeTask.cancel(); connection.cancel() }, blockCloud: { cloudBlockedWhilePreparing = true })
            }
            group.addTask {
                await withTaskCancellationHandler { await routeTask.value } onCancel: { routeTask.cancel() }
            }
            var stage = Routing.preparing, activeSendTask: Task<Routed, Never>?, activeSendIsLocal = false, activeSessionKey = SessionKey(app: app, session: nil)
            while let routed = await group.next() {
                switch routed {
                case .ended:
                    preparingCancels.removeValue(forKey: preparingID)
                    switch stage {
                    case .preparing: stage = .dropped; routeTask.cancel(); group.cancelAll()
                    case .sending: if activeSendIsLocal { stage = .dropped; activeSendTask?.cancel(); group.cancelAll() } else { stage = .unread }
                    case .dropped, .unread, .answered: continue
                    }
                    connection.cancel(); logger.info("door request's app left after \(started.duration(to: .now), privacy: .public)")
                case .answer(let res): preparingCancels.removeValue(forKey: preparingID); await finish(res, at: &stage)
                case .stopped(let listed, let f):
                    preparingCancels.removeValue(forKey: preparingID)
                    if stoppedWhilePreparing { note(listed) { $0.end(.stopped("Cloak stopped before send.")) }; await finish(Failure.stopped.response(anthropic: isAnthropic), at: &stage) }
                    else if pausedWhilePreparing {
                        let appOnly = apps.first(where: { $0.id == app })?.policy.isPaused == true && !isPaused
                        note(listed) { $0.end(.stopped(appOnly ? "App paused before send." : "Connected apps paused before send.")) }
                        await finish(Failure(503, appOnly ? "app_paused" : "connected_apps_paused", appOnly ? "This app is paused in Cloak. Resume it in Connected Apps to send new requests." : "Connected apps are paused in Cloak.").response(anthropic: isAnthropic), at: &stage)
                    } else {
                        note(listed) { $0.end(stage == .dropped ? .left(paid: false) : .stopped(f.message)) }
                        await finish(f.response(anthropic: isAnthropic), at: &stage)
                    }
                case .ready(let ready):
                    preparingCancels.removeValue(forKey: preparingID)
                    let appPaused = side == .mac && app != Self.probeAppID && (apps.first(where: { $0.id == app })?.policy.isPaused == true)
                    let refusal: Failure? = if stoppedWhilePreparing || state != .open || Task.isCancelled {
                        Failure.stopped
                    } else if side == .mac && app != Self.probeAppID && (isPaused || appPaused || pausedWhilePreparing) {
                        appPaused && !isPaused ? Failure(503, "app_paused", "This app is paused in Cloak. Resume it in Connected Apps to send new requests.") : Failure(503, "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to send new requests.")
                    } else if let r = parts.routeAllowed(ready.way.route) { Failure(403, "security_profile_blocked", r) }
                    else if cloudBlockedWhilePreparing, ready.way.route.isCloud { Self.cloudSwitchedOff } else { nil }
                    if let refusal { await releaseBeforeSend(ready, endStage: .stopped(refusal.message), clearReceipt: true); await finish(refusal.response(anthropic: isAnthropic), at: &stage); continue }
                    guard stage == .preparing else { await releaseBeforeSend(ready, endStage: .left(paid: false), clearReceipt: false); continue }
                    stage = .sending; activeSendIsLocal = (ready.way.route == .local); activeSessionKey = ready.sessionKey; note(ready.listed) { $0.stage = .sending }
                    let sendTask = Task { await self.send(ready) }; activeSendTask = sendTask
                    group.addTask {
                        await withTaskCancellationHandler { await sendTask.value } onCancel: { sendTask.cancel() }
                    }
                case .sent(let listed, .success(let res)):
                    activeSendTask = nil; note(listed) { $0.end(stage == .unread ? .left(paid: true) : (stage == .dropped ? .left(paid: false) : .answered)) }; await finish(res, at: &stage)
                case .sent(let listed, .failure(let f)):
                    activeSendTask = nil; if ["tor_down", "tor_exit_blocked", "failed", "timed_out"].contains(f.code) { memories[activeSessionKey]?.rotateIdentity() }
                    note(listed) { $0.end(stage == .dropped ? .left(paid: false) : .stopped(f.message)) }; await finish(f.response(anthropic: isAnthropic), at: &stage)
                }
            }
        }
    }

    private func releaseBeforeSend(_ ready: Ready, endStage: AgentRequest.Stage, clearReceipt: Bool) async {
        if let h = ready.permissionHoldID { permissionCenter.releaseInferenceBudgetHold(h) }
        if let r = ready.reservationID { await parts.spendLedger.release(reservationID: r, failed: false); spendSnapshot = await parts.spendLedger.snapshot() }
        note(ready.listed) { e in e.spendStatus = ready.reservationID != nil ? .released : e.spendStatus; if clearReceipt { e.sentReceipt = nil }; e.end(endStage) }
    }

    private func admitRemoteMCPBridge(_ request: HTTPRequest) throws(Failure) -> HermesRemoteMcpValidatedDTO? {
        let rawPass: Substring
        if let h = request.headers["authorization"], h.hasPrefix("Bearer ") { rawPass = h.dropFirst(7) }
        else if let k = request.headers["x-api-key"], !k.isEmpty { rawPass = Substring(k) } else { return nil }
        guard rawPass.hasPrefix("cloak-rmcp-") else { return nil }
        guard request.headers["origin"] == nil, request.headers["sec-fetch-site"] != "cross-site" else { throw .origin }
        guard request.path == "/v1/context/mcp" || request.path == "/v1/context/capabilities" else {
            throw Failure(403, "remote_mcp_scope_violation", "Remote MCP Bridge tokens are restricted to /v1/context/mcp and cannot call LLM or billing endpoints.")
        }
        if isPaused { throw Failure(503, "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to allow Remote MCP requests.") }
        let pol = parts.remoteMCPPolicy()
        let dataDir = pol.dataDir.isEmpty ? file.deletingLastPathComponent().path : pol.dataDir
        guard let validated = try? CloakFFI.validateHermesRemoteMCPToken(
            dataDir: dataDir, token: String(rawPass), securityProfile: pol.securityProfile, offlineSessionEnforced: pol.offlineEnforced
        ) else { throw .pass }
        return validated
    }

    private func admit(_ request: HTTPRequest, from side: Side) throws(Failure) -> (UUID, MacRoute) {
        guard request.headers["origin"] == nil, request.headers["sec-fetch-site"] != "cross-site" else { throw .origin }
        let rawPass: Substring
        if let h = request.headers["authorization"], h.hasPrefix("Bearer ") { rawPass = h.dropFirst(7) }
        else if let k = request.headers["x-api-key"], !k.isEmpty { rawPass = Substring(k) } else { throw .pass }
        let presented = Pass.fingerprint(rawPass)
        if case .guest = side {
            var found: (UUID, MacRoute)?
            for (c, b) in boxes where Pass.same(b.fingerprint, presented) {
                let r: MacRoute = switch b.payment { case .zkapi: .zkapi; case .tempo: .tempo; case .venice: .venice }
                found = (c, r)
            }
            guard let found else { throw .pass }; return found
        }
        if probeFingerprints.contains(where: { Pass.same($0, presented) }) {
            guard request.method == "GET", request.path == "/v1/models" else { throw .pass }; return (Self.probeAppID, parts.macRoute())
        }
        if isPaused { throw Failure(503, "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to allow new requests.") }
        var found: Int?; for (i, a) in apps.enumerated() where Pass.same(a.fingerprint, presented) { found = i }
        guard let found, case .read(let key?) = access else { throw .pass }
        if apps[found].policy.isPaused { throw Failure(503, "app_paused", "Connected app ‘\(apps[found].name)’ is paused in Cloak. Resume it in Connected Apps to allow new requests.") }
        let isHealthCheck = request.method == "GET" && request.path == "/v1/models" && request.headers["x-cloak-health-check"] == "1"
        if !isHealthCheck { apps[found].requests += 1; apps[found].lastUsed = .now; scheduleKeep(key: key) }
        return (apps[found].id, effectiveRoute(for: apps[found]))
    }

    private func candidateRoutes(primary: MacRoute, for app: UUID, from side: Side) -> [MacRoute] {
        guard side == .mac, app != Self.probeAppID, let rec = apps.first(where: { $0.id == app }) else { return [primary] }
        return rec.policy.localOnly ? [.local] : configuredRoutes(primary: primary, policy: rec.policy)
    }
    private func configuredRoutes(primary: MacRoute, policy: AgentAppPolicy) -> [MacRoute] {
        // Orbio Incognito must fail closed and never silently downgrade to non-attested routes.
        if primary == .orbioIncognito { return [.orbioIncognito] }
        var seen: Set<MacRoute> = [primary], list = [primary]
        for alt in policy.allowedAlternatives where seen.insert(alt).inserted { list.append(alt) }
        if primary.isCloud { for a in parts.autoFailoverRoutes(primary) where a.isCloud && seen.insert(a).inserted { list.append(a) } }
        return list
    }

    private func resolveRouteAndModels(primary: MacRoute, for app: UUID, from side: Side, forceLocalOnly: Bool = false, preferLocalFirst: Bool = false) async throws(Failure) -> (route: MacRoute, modelList: Data, ordered: [String]) {
        var candidates = forceLocalOnly ? [.local] : candidateRoutes(primary: primary, for: app, from: side)
        if !forceLocalOnly && preferLocalFirst {
            candidates = [.local] + candidates.filter { $0 != .local }
        }
        var firstRefusal: String?, firstFailure: Failure?
        for c in candidates {
            if c.isCloud, side == .mac, apps.first(where: { $0.id == app })?.policy.localOnly == true { continue }
            if let r = parts.routeAllowed(c) { firstRefusal = firstRefusal ?? r; continue }
            do throws(Failure) {
                let list = try await models(route: c)
                if c.isCloud, side == .mac, apps.first(where: { $0.id == app })?.policy.localOnly == true { throw Self.cloudSwitchedOff }
                guard let ordered = Self.orderedIDs(list) else { throw Self.unreadable }
                if ordered.isEmpty, c != candidates.last { firstFailure = firstFailure ?? Failure(503, "\(c.rawValue)_unavailable", "\(c.providerName) lists no models right now."); continue }
                return (c, list, ordered)
            } catch { firstFailure = firstFailure ?? error }
        }
        if let firstFailure { throw firstFailure }
        if let firstRefusal { throw Failure(403, "security_profile_blocked", firstRefusal) }
        throw Failure(503, "route_unavailable", "No configured route is available for this app.")
    }

    private func route(_ request: HTTPRequest, body: [UInt8], for app: UUID, route: MacRoute, from side: Side) async -> Routed {
        let path = request.path
        if path.hasPrefix("/v1/context") {
            guard side == .mac, let rec = apps.first(where: { $0.id == app }) else { return .answer(Failure.pass.response(anthropic: false)) }
            return .answer(await LocalContextAPI.handle(request, body: body, app: rec, permissionCenter: permissionCenter, snapshot: parts.contextProvider(rec.policy.projectID)))
        }
        let isAnthropic = path.hasPrefix("/v1/messages")
        do throws(Failure) {
            if candidateRoutes(primary: route, for: app, from: side).allSatisfy({ parts.routeAllowed($0) != nil }) {
                let isCompletion = request.method == "POST" && (path == "/v1/chat/completions" || path == "/v1/messages" || path == "/v1/responses")
                let peekModel = isCompletion ? ((try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any])?["model"] as? String ?? "") : ""
                let allowLocalOrEconomy = isCompletion && parts.routeAllowed(.local) == nil && (Self.requestsLocalOnly(headers: request.headers, model: peekModel) || Self.requestsEconomyAuto(headers: request.headers, model: peekModel))
                if !allowLocalOrEconomy {
                    throw Failure(403, "security_profile_blocked", parts.routeAllowed(route) ?? "Route is blocked by Allowed connections.")
                }
            }
            switch (request.method, path) {
            case ("GET", "/v1/models"):
                let resolved = try await resolveRouteAndModels(primary: route, for: app, from: side)
                guard (try? GoJSON.read([UInt8](resolved.modelList)))?.members != nil else { throw Self.unreadable }
                return .answer(HTTPResponse(status: 200, body: resolved.modelList))
            case ("POST", "/v1/messages/count_tokens"):
                try Asked.check(type: request.headers["content-type"]); return .answer(try Anthropic.countTokens(body))
            case ("POST", "/v1/decisions"), ("POST", "/v1/systemone"):
                try Asked.check(type: request.headers["content-type"])
                if let r = parts.routeAllowed(.local) { throw Failure(403, "security_profile_blocked", r) }
                do { return .answer(HTTPResponse(status: 200, body: try Self.evaluateDecisionJSON(body: Data(body), systemOne: path == "/v1/systemone", localURL: parts.decisionServerURL()))) }
                catch let f as Failure { throw f } catch { throw Failure(500, "decision_error", error.localizedDescription) }
            case ("POST", "/v1/embeddings"):
                try Asked.check(type: request.headers["content-type"])
                if let r = parts.routeAllowed(.local) { throw Failure(403, "security_profile_blocked", r) }
                let (policy, _) = parts.privacyPolicyForProject(side == .mac ? apps.first(where: { $0.id == app })?.policy.projectID : nil)
                if policy.blockSecrets {
                    let hits = PrivacyShield.scanRequestJSONForSecrets(Data(body))
                    if !hits.isEmpty { throw Failure(400, "secret_blocked", CloudRequestInspector.secretBlockedMessage(kinds: hits.map(\.kind))) }
                }
                do { return .answer(HTTPResponse(status: 200, body: try await parts.localEmbeddings(Data(body)))) }
                catch let f as Failure { throw f } catch { throw Failure(503, "local_embeddings_unavailable", error.localizedDescription) }
            case ("POST", "/v1/chat/completions"), ("POST", "/v1/messages"), ("POST", "/v1/responses"):
                let name = side == .mac ? (app == Self.probeAppID ? "Connection test" : (apps.first { $0.id == app }?.name ?? "Connected app")) : "Cloak agent"
                var listed = AgentRequest(sender: side == .mac ? .app(app) : .agent, senderName: name); listed.route = route
                requests.insert(listed, at: 0); if requests.count > 200 { requests.removeLast() }; if requests.count > Self.latest { requests[Self.latest].messages = [] }
                let wire: RequestWire = path == "/v1/messages" ? .anthropic : (path == "/v1/responses" ? .responses : .chatCompletions)
                do throws(Failure) { return .ready(try await prepare(request, body: body, for: app, primaryRoute: route, from: side, wire: wire, listed: listed.id)) }
                catch { return .stopped(listed.id, error) }
            case (_, "/v1/models"), (_, "/v1/chat/completions"), (_, "/v1/messages"), (_, "/v1/messages/count_tokens"), (_, "/v1/responses"),
                 (_, "/v1/decisions"), (_, "/v1/systemone"), (_, "/v1/embeddings"):
                throw Failure(405, "method_not_allowed", "Method not allowed.")
            default:
                throw Failure(404, "not_found", "Cloak answers /v1/chat/completions, /v1/responses, /v1/messages, /v1/decisions, /v1/systemone, /v1/embeddings, and /v1/models only.")
            }
        } catch { return .answer(error.response(anthropic: isAnthropic)) }
    }

    private func models(route: MacRoute) async throws(Failure) -> Data {
        if route != .local, let c = modelsCache[route], Date.now.timeIntervalSince(c.at) < Self.modelsCacheTTL { return c.data }
        func fetch(_ code: String, _ call: () async throws -> Data) async throws(Failure) -> Data {
            do { return try await call() } catch let f as Failure { throw f } catch { throw Failure(503, code, error.localizedDescription) }
        }
        let fresh: Data
        switch route {
        case .zkapi: do { fresh = try await parts.queue.call("GET", "/v1/models") } catch { throw Failure(error) }
        case .tempo: do { fresh = try await Remote.models(exchange: parts.exchange) } catch { throw Failure(error) }
        case .local: fresh = try await fetch("local_unavailable", parts.localModels)
        case .near: fresh = try await fetch("near_unavailable", parts.nearModels)
        case .venice: fresh = try await fetch("venice_unavailable", parts.veniceModels)
        case .surplus: fresh = try await fetch("surplus_unavailable", parts.surplusModels)
        case .phala: fresh = try await fetch("phala_unavailable", parts.phalaModels)
        case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified:
            fresh = try await fetch("provider_unavailable") { try await parts.compatModels(route) }
        }
        if route != .local { modelsCache[route] = (fresh, .now) }; return fresh
    }

    private func resolveModel(route: MacRoute, askedModel: String, ordered: [String], forced: String?, side: Side, anthropic: Bool) throws(Failure) -> String {
        let ids = Set(ordered)
        switch route {
        case .local, .near, .venice, .surplus, .phala, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified:
            let pref: String? = route == .venice ? parts.preferredVeniceModel() : (route == .surplus ? parts.preferredSurplusModel() : nil)
            if let forced, ids.contains(forced) { return forced }; if ids.contains(askedModel) { return askedModel }
            if let pref, ids.contains(pref) { return pref }; if let first = ordered.first { return first }
            let msg: (String, String) = switch route {
            case .local: ("local_unavailable", "No local model is ready on this Mac. Download one in Settings → Local Models.")
            case .near: ("near_unavailable", "NEAR AI lists no models right now.")
            case .venice: ("venice_unavailable", "Venice lists no private models right now.")
            case .surplus: ("surplus_unavailable", "Surplus Intelligence lists no models right now.")
            default: ("provider_unavailable", "\(route.providerName) lists no models right now.")
            }
            throw Failure(503, msg.0, msg.1)
        case .tempo, .zkapi:
            if side == .mac, let forced, ids.contains(forced) { return forced }; if ids.contains(askedModel) { return askedModel }
            guard anthropic else { throw Failure(404, "model_not_found", "The provider has no model \(askedModel).") }
            if let pref = parts.preferredModel(route == .tempo ? .tempo : .zkapi), ids.contains(pref) { return pref }
            if let first = ordered.first { return first }; throw Failure(404, "model_not_found", "The provider lists no models right now.")
        }
    }

    private func prepare(_ request: HTTPRequest, body: [UInt8], for app: UUID, primaryRoute: MacRoute, from side: Side, wire: RequestWire, listed: AgentRequest.ID) async throws(Failure) -> Ready {
        try Asked.check(type: request.headers["content-type"])
        var openAIBytes: [UInt8]; let requestedModel: String
        switch wire {
        case .anthropic: let t = try Anthropic.translateRequest(body); openAIBytes = t.openAIBytes; requestedModel = t.requestedModel
        case .responses: let t = try Responses.translateRequest(body); openAIBytes = t.openAIBytes; requestedModel = t.requestedModel
        case .chatCompletions: openAIBytes = body; requestedModel = ""
        }
        var asked = try await Asked.read(openAIBytes); let clientModel = wire == .chatCompletions ? asked.model : requestedModel
        let appRecord = side == .mac ? apps.first(where: { $0.id == app }) : nil, (policy, projectName) = parts.privacyPolicyForProject(appRecord?.policy.projectID)
        note(listed) { $0.model = clientModel; $0.projectName = projectName }

        var effectivePrimary = primaryRoute, scrubbedCount = 0, reroutedLocal = false
        let forceLocalAux = Self.requestsLocalOnly(headers: request.headers, model: clientModel)
        let wantsEconomy = !forceLocalAux && Self.requestsEconomyAuto(headers: request.headers, model: clientModel)
        let sessionKey = SessionKey(app: app, session: Self.sanitizedSessionID(from: request.headers))
        let taskID = Self.sanitizedTaskID(from: request.headers)
        if forceLocalAux { effectivePrimary = .local }
        var economyDecisionHeader: String? = nil, economyReasonHeader: String? = nil, economyPreferLocal = false, economyLockLocal = false
        if wantsEconomy, let reqJSON = String(data: Data(openAIBytes), encoding: .utf8) {
            let localOk = !((try? await parts.localModels()).flatMap { Self.orderedIDs($0) } ?? []).isEmpty
            let allCands = candidateRoutes(primary: primaryRoute, for: app, from: side)
            let cloudOk = allCands.contains(where: { $0.isCloud && parts.routeAllowed($0) == nil })
            let appLocalOnly = side == .mac && (appRecord?.policy.localOnly == true)
            let profileStr = parts.routeAllowed(.near) == nil ? "privateCloud" : (parts.routeAllowed(.zkapi) == nil ? "anonCloud" : "localOnly")
            let retryRaw = request.headers["x-cloak-retry-count"] ?? request.headers["x-cloak-local-retry"]
            let retryCnt = UInt32(retryRaw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "") ?? 0
            var marginOk = true
            let tmDir = parts.taskmarketDataDir() ?? parts.contextProvider(appRecord?.policy.projectID).taskmarketDataDir
            if let tid = taskID, let tmDir, !tmDir.isEmpty,
               let chk = try? CloakFFI.checkTaskMarginBudget(dataDir: tmDir, taskID: tid, estimatedMicroUSD: 1), !chk.allowed {
                marginOk = false
            }
            if let dec = try? CloakFFI.classifyEconomyRoute(requestJSON: reqJSON, securityProfile: profileStr, offlineEnforced: false, appLocalOnly: appLocalOnly, localAvailable: localOk, cloudAvailable: cloudOk, priorLocalFailures: retryCnt, taskMarginAllowsCloud: marginOk) {
                economyDecisionHeader = dec.headerValue
                economyReasonHeader = dec.reason
                economyPreferLocal = dec.preferLocalFirst
                economyLockLocal = (dec.decision == "localFallbackCloudBlocked" || !marginOk)
                if dec.preferLocalFirst { effectivePrimary = .local }
            }
        }
        if policy.blockSecrets {
            var findings = PrivacyShield.scanRequestJSONForSecrets(Data(openAIBytes))
            if wire != .chatCompletions { let seen = Set(findings.map(\.kind)); findings += PrivacyShield.scanRequestJSONForSecrets(Data(body)).filter { !seen.contains($0.kind) } }
            if !findings.isEmpty {
                let kinds = findings.map(\.kind), summary = kinds.joined(separator: ", ")
                func block() throws(Failure) -> Never { note(listed) { $0.blockedSecret = summary }; throw Failure(400, "secret_blocked", CloudRequestInspector.secretBlockedMessage(kinds: kinds)) }
                let hasLocal: Bool, decision: TripwireDecision
                if side == .mac, primaryRoute != .local, let hook = onSecretTripwire {
                    hasLocal = !((try? await parts.localModels()).flatMap { Self.orderedIDs($0) } ?? []).isEmpty
                    decision = await hook(TripwirePrompt(appName: appRecord?.name ?? "Connected App", destination: primaryRoute.providerName, secretKinds: kinds, canRerouteLocal: hasLocal))
                } else { hasLocal = false; decision = .block }
                switch decision {
                case .block: try block()
                case .scrubAndSend:
                    guard let s = PrivacyShield.scrubSecretsInRequestJSON(Data(openAIBytes)) else { try block() }
                    openAIBytes = Array(s.data); asked = try await Asked.read(openAIBytes); scrubbedCount = s.scrubbedCount
                    note(listed) { $0.shielded = ($0.shielded ?? 0) + s.scrubbedCount }
                case .rerouteLocal: guard hasLocal else { try block() }; effectivePrimary = .local; reroutedLocal = true
                }
            }
        }

        let resolved = try await resolveRouteAndModels(primary: effectivePrimary, for: app, from: side, forceLocalOnly: forceLocalAux || reroutedLocal || economyLockLocal, preferLocalFirst: economyPreferLocal), route = resolved.route; note(listed) { $0.route = route }
        if route == .orbioIncognito && asked.streaming {
            throw Failure(422, "capability_unsupported", "Orbio Incognito does not support streaming (`stream: true`). Select Orbio Gateway explicitly for streaming.")
        }
        let appForced = appRecord?.policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines), globalForced = parts.forcedModel()?.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawForced = (appForced?.isEmpty == false ? appForced : nil) ?? (globalForced?.isEmpty == false ? globalForced : nil)
        let forced = ((forceLocalAux || economyPreferLocal) && primaryRoute.isCloud && route == .local) ? nil : rawForced
        let effectiveModel = try resolveModel(route: route, askedModel: asked.model, ordered: resolved.ordered, forced: forced, side: side, anthropic: wire == .anthropic)
        let destination = "\(route.providerName) · \(effectiveModel.split(separator: "/").last.map(String.init) ?? effectiveModel)"
        note(listed) { $0.destination = destination; if effectiveModel != clientModel { $0.model = "\(clientModel) → \(effectiveModel)" } }

        let identity: String, messages: [[UInt8]], rewrittenLocally: Bool
        if route == .local || route == .near || route == .orbioIncognito || route == .openGradientPrivate {
            identity = route == .local ? "local" : (route == .orbioIncognito ? "orbio-incognito" : (route == .openGradientPrivate ? "opengradient-ohttp" : "near")); messages = asked.messages.map { Array(asked.bytes[$0.value.span]) }; rewrittenLocally = false; note(listed) { $0.reworded = 0 }
        } else {
            (identity, messages) = try await rewriteInOrder(for: sessionKey, asked: asked); let count = asked.messages.count { $0.draft != nil }; rewrittenLocally = count > 0; note(listed) { $0.reworded = count }
        }
        let pairs = await Self.pairs(asked, sent: messages); if let idx = requests.firstIndex(where: { $0.id == listed }), idx < Self.latest { requests[idx].messages = pairs }

        let way: Ready.Way
        switch route {
        case .local: way = .local; case .near: way = .near; case .venice: way = .venice(parts.venicePays()); case .surplus: way = .surplus; case .zkapi: way = .payer; case .phala: way = .phala
        case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified: way = .compat(route)
        case .tempo:
            let key = try await sealing()
            do { guard try await parts.wallet() != nil else { throw Failure(402, "no_wallet", "Cloak has no wallet yet. Create one in Chat, under Funds.") } }
            catch let f as Failure { throw f } catch { logger.error("cannot read the wallet: \(String(describing: error), privacy: .public)"); throw Failure(502, "failed", "Cloak couldn't read the wallet.") }
            way = .wallet(DepositStore(folder: walletFolder, key: key))
        }

        var outboundBody = asked.body(messages, modelOverride: effectiveModel == asked.model ? nil : effectiveModel)
        let headerLean = ["1", "true", "yes", "on"].contains((request.headers["x-cloak-lean"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
        let headerBudget = (request.headers["x-cloak-thinking-budget"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : Int((request.headers["x-cloak-thinking-budget"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines))
        let effBudget = headerBudget ?? appRecord?.policy.thinkingBudgetTokens
        if route == .local, (appRecord?.policy.leanLocalMode == true || headerLean),
           let rawReqStr = String(data: outboundBody, encoding: .utf8),
           let pruned = try? CloakFFI.pruneLeanLocalRequest(requestJSON: rawReqStr),
           pruned.estimatedTokensSaved > 0 {
            outboundBody = Data(pruned.dataUtf8.utf8)
            note(listed) { $0.leanTokensSaved = pruned.estimatedTokensSaved }
        }
        if route == .local, let b = effBudget, b >= 0,
           let rawReqStr = String(data: outboundBody, encoding: .utf8),
           let capped = try? CloakFFI.applyThinkingBudget(requestJSON: rawReqStr, budgetTokens: UInt32(b)), capped.applied {
            outboundBody = Data(capped.dataUtf8.utf8)
        }
        let declaredTools: [String] = route == .local ? Self.extractDeclaredToolNames(from: outboundBody) : []
        var restoreMap: RedactionMap?, effectivePolicy = policy, degradedReason: String?, appliedMap = RedactionMap(), maskedCount = 0
        if route == .local { effectivePolicy.neuralPII = false; if reroutedLocal { effectivePolicy.blockSecrets = false } }
        if effectivePolicy.isActive {
            var map = redactionMaps[sessionKey] ?? RedactionMap()
            let prot: PrivacyShield.RequestProtection
            do throws(Failure) { prot = try PrivacyShield.protectRequestJSONWithPolicy(outboundBody, map: &map, policy: effectivePolicy, neuralDetector: effectivePolicy.neuralPII ? parts.neuralDetector : nil) }
            catch { if error.code == "secret_blocked" { note(listed) { $0.blockedSecret = error.message } } else if error.code == "neural_pii_unavailable" { note(listed) { $0.privacyDegraded = error.message } }; throw error }
            outboundBody = prot.data; degradedReason = prot.degradedNeuralReason; maskedCount = prot.maskedCount; appliedMap = map
            if let degradedReason { note(listed) { $0.privacyDegraded = degradedReason } }
            if effectivePolicy.maskEntities {
                if !map.isEmpty { redactionMaps[sessionKey] = map; touchRedactionSession(sessionKey); restoreMap = map }
                if prot.maskedCount > 0 {
                    let snapMap = map, totalShielded = scrubbedCount + prot.maskedCount
                    note(listed) { e in e.shielded = totalShielded; e.messages = e.messages.map { AgentRequest.Message(written: $0.written, sent: snapMap.applyExistingAliases(to: $0.sent)) } }
                }
            }
        }
        guard !Task.isCancelled, state == .open else { throw .stopped }

        var pricing = Self.modelPricing(in: resolved.modelList, for: effectiveModel)
        if route == .near && pricing == nil, let fb = NearModel.defaultCatalog.first(where: { $0.id == effectiveModel }), let i = fb.inputPricePerMillion, let o = fb.outputPricePerMillion {
            pricing = ModelPricing(protocolCapMicroUSD: nil, inputPerMillionUSD: i, outputPerMillionUSD: o)
        }
        let (estMax, resID, holdID, spendMethod, spendDetail) = try await authorizeSpendIfCloud(
            route: route, way: way, outboundBody: &outboundBody, pricing: pricing, app: app, side: side, appRecord: appRecord, listed: listed, effectivePolicy: effectivePolicy, taskID: taskID)
        if route.isCloud {
            let wireMsgs = Self.extractWireMessages(from: outboundBody)
            let outText = wireMsgs.last(where: { $0.role == "user" })?.content ?? wireMsgs.last?.content ?? pairs.last?.sent ?? ""
            let reps = CloudRequestReplacement.extract(from: appliedMap.aliases, in: wireMsgs)
            let prepared = PreparedCloudRequest(
                conversationID: app, turnID: listed, providerName: route.providerName, modelName: effectiveModel, destination: destination, transport: parts.routeTransportDescription(route),
                outgoingText: outText, wireMessages: wireMsgs, replacements: reps, replacementCount: max(maskedCount, reps.count),
                includedContext: CloudIncludedContext(priorTurnCount: max(0, wireMsgs.count - 1), projectName: projectName, privateTermsCount: effectivePolicy.privateTerms.count,
                                                      localContextExcludedNote: "Sent by \(appRecord?.name ?? "Connected App") through Cloak. Cloak applied the Firewall before sending."),
                spending: CloudSpendingSummary(method: spendMethod, detail: spendDetail), rewrittenLocally: rewrittenLocally, restoresInReply: restoreMap != nil, degradedNotice: degradedReason)
            note(listed) { $0.sentReceipt = SentCloudReceipt(from: prepared, sentAt: .now) }
        }
        let readyWire: Ready.WireFormat = switch wire { case .chatCompletions: .chatCompletions; case .anthropic: .anthropic(model: clientModel); case .responses: .responses(model: clientModel) }
        return Ready(app: app, sessionKey: sessionKey, listed: listed, body: outboundBody, identity: identity, streaming: asked.streaming, wire: readyWire, reservationID: resID, permissionHoldID: holdID,
                     estimatedMaxMicroUSD: estMax, pricing: pricing, restoreMap: restoreMap, degradedPrivacyReason: degradedReason, way: way,
                     declaredTools: declaredTools, scanSecretsOnHeal: policy.blockSecrets, taskID: taskID, appName: appRecord?.name,
                     economyDecision: economyDecisionHeader, economyReason: economyReasonHeader)
    }

    private func authorizeSpendIfCloud(route: MacRoute, way: Ready.Way, outboundBody: inout Data, pricing: ModelPricing?, app: UUID, side: Side, appRecord: AgentApp?, listed: AgentRequest.ID, effectivePolicy: PrivacyShieldPolicy, taskID: String? = nil) async throws(Failure) -> (UInt64, UUID?, UUID?, String, String) {
        guard route.isCloud else { return (0, nil, nil, "Free", "Runs on this Mac ($0).") }
        let sp = parts.spendPolicy(), snap = await parts.spendLedger.snapshot()
        let appD = appRecord?.policy.dailyLimitMicroUSD, appM = appRecord?.policy.monthlyLimitMicroUSD, appP = appRecord?.policy.perRequestLimitMicroUSD
        let globalComm = snap.spentTodayMicroUSD.saturatingAdd(snap.reservedMicroUSD)
        let globalRemD: UInt64 = snap.corruption == nil && sp.dailyLimitMicroUSD > globalComm ? sp.dailyLimitMicroUSD - globalComm : 0
        let appSum = snap.spendSummary(for: app), grantBudget = side == .mac ? permissionCenter.activeInferenceBudgetRemainingMicroUSD(for: app) : nil
        if let grantBudget, grantBudget == 0 { throw Failure(403, "permission_budget_exhausted", "This app reached its temporary inference spend budget in Cloak Permissions.") }
        var caps: [UInt64] = []
        if sp.enabled { caps += [sp.perCallLimitMicroUSD, globalRemD]; if let m = sp.monthlyLimitMicroUSD { caps.append(snap.remainingThisMonthMicroUSD(limit: m)) } }
        if let v = appP { caps.append(v) }; if let v = appD { caps.append(snap.corruption != nil ? 0 : appSum.remainingTodayMicroUSD(limit: v)) }
        if let v = appM { caps.append(snap.corruption != nil ? 0 : appSum.remainingThisMonthMicroUSD(limit: v)) }; if let v = grantBudget { caps.append(v) }

        let plan = Self.planSpendAndCapOutput(body: outboundBody, pricing: pricing, fallbackMinMicroUSD: route == .near ? 1_000 : parts.requestMaxMicroUSD(route == .zkapi ? .zkapi : .tempo), policyEnabled: !caps.isEmpty, effectiveCapMicroUSD: caps.min() ?? .max)
        outboundBody = plan.body; let est = plan.estimatedMaxMicroUSD, estStr = ArcUSDC(microUnits: est).formattedUSD
        if let tid = taskID, let tmDir = parts.taskmarketDataDir(), !tmDir.isEmpty,
           let check = try? CloakFFI.checkTaskMarginBudget(dataDir: tmDir, taskID: tid, estimatedMicroUSD: est), !check.allowed {
            throw Failure(402, "task_margin_budget_exhausted", check.reason ?? "Task '\(tid)' cloud inference margin cap reached; switch to Local AI ($0).")
        }
        let venicePays: VeniceChat.Pays? = if case .venice(let p) = way { p } else { nil }
        let funding: SpendFundingKind = (route == .near || route == .phala || route == .openGradientPrivate || (route.isCompatCloud && route != .openGradientVerified) || venicePays == .key) ? .accountCredit : .walletPayment
        let netID: PaymentNetwork.ID? = switch route { case .zkapi: .ethereum; case .venice: venicePays == .key ? nil : .base; case .surplus, .openGradientVerified: .base; case .near, .phala, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate: nil; case .tempo, .local: .tempo }
        let spec = netID.map(PaymentNetwork.network(for:))
        let (slug, asset, method, detail): (String, String, String, String) = switch route {
        case .zkapi: ("zkapi", "ETH", "Ethereum ETH deposit (zkAPI)", "Reserved up to \(estStr) (pending settlement).")
        case .venice: ("venice", venicePays == .key ? "Venice credits" : (spec?.stableAsset ?? "USDC"), venicePays == .key ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)",
                       funding == .accountCredit ? "Reserved up to \(estStr) compute budget (Venice account credits)." : "Reserved up to \(estStr) (pending settlement).")
        case .surplus: ("surplus", spec?.stableAsset ?? "USDC", "Surplus · Base USDC x402 / API key", "Reserved up to \(estStr) (Surplus Base USDC x402 / API key).")
        case .near: ("near", "NEAR credits", "NEAR AI account (API key)", "Reserved up to \(estStr) compute budget (NEAR AI account · \(Near.encryptionLabel)).")
        case .phala: ("phala", "Phala credits", "Phala account (API key)", "Reserved up to \(estStr) local spend budget (Phala account).")
        case .orbioIncognito:
            ("orbio_incognito", "Orbio credits", "Orbio account (OAuth · Incognito attested)", "Reserved up to \(estStr) local spend budget (Orbio Incognito attested private text).")
        case .orbioGateway:
            ("orbio_gateway", "Orbio credits", "Orbio account (OAuth · Standard Gateway)", "Reserved up to \(estStr) local spend budget (Orbio Standard Gateway).")
        case .openGradientPrivate: ("opengradient_private", "OpenGradient account", "OpenGradient Private (OHTTP · no wallet)", "Reserved up to \(estStr) local spend budget (OpenGradient OHTTP).")
        case .openGradientVerified: ("opengradient_verified", "OPG", "OpenGradient Verified (Base $OPG x402)", "Reserved up to \(estStr) local spend budget (OpenGradient Base $OPG Permit2).")
        case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes:
            (route.rawValue, "\(route.providerName) credits", "\(route.providerName) account (API key)", "Reserved up to \(estStr) local spend budget (\(route.providerName) account).")
        case .tempo, .local: ("boundless", spec?.stableAsset ?? "USDC.e", "Tempo USDC.e wallet (Boundless)", "Reserved up to \(estStr) (pending settlement).")
        }
        let leaves = (route == .near || route == .orbioIncognito || route == .openGradientPrivate) ? (effectivePolicy.maskEntities ? "Encrypted & alias-shielded prompt" : (route == .orbioIncognito ? "E2EE attested prompt (Orbio Incognito)" : (route == .openGradientPrivate ? "OHTTP HPKE-sealed prompt (OpenGradient TEE)" : "E2EE prompt (\(Near.encryptionLabel))"))) : (effectivePolicy.maskEntities ? "Rewritten & alias-shielded prompt" : "Rewritten prompt only")
        let quote = SpendQuote(idempotencyKey: listed.uuidString, appID: side == .mac ? app : nil, service: "Connected App · \(appRecord?.name ?? "Connected App")",
                               provider: slug, network: netID, expectedChainID: spec?.chainID, asset: asset, maxMicroUSD: est, leavesThisMac: leaves, fundingKind: funding)
        let holdID: UUID?
        if side == .mac {
            switch permissionCenter.reserveInferenceBudget(for: app, maxMicroUSD: est) {
            case .notRequired: holdID = nil; case .reserved(let h, _): holdID = h
            case .exhausted: throw Failure(403, "permission_budget_exhausted", "This app reached its temporary inference spend budget in Cloak Permissions.")
            }
        } else { holdID = nil }
        let decision = await parts.spendLedger.authorize(quote, policy: sp, appDailyLimitMicroUSD: appD, appMonthlyLimitMicroUSD: appM, appPerCallLimitMicroUSD: [appP, grantBudget].compactMap { $0 }.min())
        spendSnapshot = await parts.spendLedger.snapshot()
        switch decision {
        case .approved(let id): note(listed) { $0.reservedMicroUSD = est; $0.spendStatus = .reserved }; return (est, id, holdID, method, detail)
        case .idempotentReplay: if let holdID { permissionCenter.releaseInferenceBudgetHold(holdID) }; throw Failure(409, "duplicate_request", "This payment authorization was already settled.")
        case .rejected(let r):
            if let holdID { permissionCenter.releaseInferenceBudgetHold(holdID) }
            switch r { case .ledgerCorrupted: throw Failure(503, "spend_ledger_corrupted", r.message); case .clockRollback: throw Failure(503, "spend_clock_rollback", r.message); case .persistenceFailed: throw Failure(503, "spend_ledger_persistence_failed", r.message); default: throw Failure(402, "budget_limit_exceeded", r.message) }
        }
    }

    private nonisolated static func extractWireMessages(from body: Data) -> [CloudWireMessage] {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any], let msgs = root["messages"] as? [[String: Any]] else { return [] }
        return msgs.enumerated().compactMap { idx, m in
            let text: String
            if let s = m["content"] as? String { text = s }
            else if let parts = m["content"] as? [[String: Any]] { text = parts.compactMap { ($0["text"] as? String) ?? (($0["type"] as? String) == "image_url" ? "[image]" : nil) }.joined(separator: "\n") }
            else if let calls = m["tool_calls"] as? [[String: Any]], !calls.isEmpty { text = "[tool_calls: \(calls.compactMap { ($0["function"] as? [String: Any])?["name"] as? String }.joined(separator: ", "))]" }
            else { return nil }
            return CloudWireMessage(index: idx, role: (m["role"] as? String) ?? "user", content: text)
        }
    }

    private func send(_ ready: Ready) async -> Routed {
        var providerResponded = false, dispatchedPaid = false, definitePreCharge = false, tempoDelta: UInt64?
        do throws(Failure) {
            guard !Task.isCancelled else { throw .stopped }
            let completion: Data
            switch ready.way {
            case .payer:
                dispatchedPaid = true
                do { completion = try await parts.queue.complete(ready.body, identity: ready.identity, rank: .door) }
                catch {
                    if [.unreachable, .noDeposit, .withdrawing, .busy, .modelUnavailable, .depositTooLow, .torDown, .refused, .heldTooLong, .cancelled].contains(error.code) { definitePreCharge = true }
                    logger.error("door payment stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .private)"); throw Failure(error)
                }
            case .wallet(let deposits):
                dispatchedPaid = true
                do {
                    let r = try await Remote.completeWithReceipt(ready.body, identity: ready.identity, key: parts.key, deposits: deposits, exchange: parts.exchange, attributeCloak: parts.boundlessAttribution())
                    completion = r.completion; tempoDelta = r.voucherDeltaMicroUSD
                } catch {
                    if [.noFunds, .walletRefused, .rootKeyRetired, .modelUnavailable, .torDown, .torExitBlocked, .unreachable].contains(error.code) { definitePreCharge = true }
                    logger.error("door send stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .private)"); throw Failure(error)
                }
            case .local:
                do { completion = try await parts.localComplete(ready.body) }
                catch let f as Failure { throw f }
                catch let err as LocalServerDiscovery.DiscoveryError {
                    if case .clientError(let s, let d) = err { throw Failure(s, "local_client_error", d) }
                    logger.error("door local completion failed: \(String(describing: err), privacy: .private)"); throw Failure(503, "local_failed", err.localizedDescription)
                } catch { logger.error("door local completion failed: \(String(describing: error), privacy: .private)"); throw Failure(503, "local_failed", error.localizedDescription) }
            case .near:
                dispatchedPaid = true
                do { completion = try await parts.nearComplete(ready.body) }
                catch let s as NearStop {
                    if !s.sent { definitePreCharge = true }; logger.error("door NEAR stopped: \(s.kind.rawValue, privacy: .public) \(s.text, privacy: .private)")
                    throw s.kind == .key ? Failure(401, "near_auth_failed", "NEAR AI rejected the configured API key.") : Failure(s.sent ? 502 : 503, "near_\(s.kind.rawValue)", s.text)
                } catch let f as Failure { if f.code == "near_unavailable" { definitePreCharge = true }; throw f }
                catch { logger.error("door NEAR completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "near_failed", error.localizedDescription) }
            case .phala:
                dispatchedPaid = true
                do { completion = try await parts.phalaComplete(ready.body) }
                catch let s as NearStop {
                    if !s.sent { definitePreCharge = true }; logger.error("door Phala stopped: \(s.kind.rawValue, privacy: .public) \(s.text, privacy: .private)")
                    throw switch s.kind {
                    case .key: Failure(401, "phala_auth_failed", "Cloak couldn't read the Phala API key.")
                    case .receipt: Failure(502, "phala_receipt_failed", s.text)
                    default: Failure(s.sent ? 502 : 503, "phala_\(s.kind.rawValue)", s.text)
                    }
                } catch let f as Failure { if f.code == "phala_unavailable" { definitePreCharge = true }; throw f }
                catch { logger.error("door Phala completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "phala_failed", error.localizedDescription) }
            case .venice:
                dispatchedPaid = true
                do { completion = try await parts.veniceComplete(ready.body, ready.identity) }
                catch let s as VeniceStop {
                    if !s.sent { definitePreCharge = true }; logger.error("door Venice stopped: \(s.kind.rawValue, privacy: .public) \(s.text, privacy: .private)")
                    if s.kind == .key || s.kind == .signIn { throw Failure(401, "venice_auth_failed", s.kind.words) }
                    if s.kind == .noBalance { throw Failure(402, "no_balance", s.kind.words) }
                    throw Failure(s.sent ? 502 : 503, "venice_\(s.kind.rawValue)", s.kind.words)
                } catch let f as Failure { if f.code == "venice_unavailable" { definitePreCharge = true }; throw f }
                catch { logger.error("door Venice completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "venice_failed", error.localizedDescription) }
            case .surplus:
                dispatchedPaid = true
                do { completion = try await parts.surplusComplete(ready.body, ready.identity) }
                catch let s as SurplusStop {
                    if !s.sent { definitePreCharge = true }; logger.error("door Surplus stopped: \(s.kind.rawValue, privacy: .public) \(s.text, privacy: .private)")
                    if s.kind == .badKey { throw Failure(401, "surplus_auth_failed", s.text) }
                    if [.noFunds, .exceedsTurnSpendCap, .networkNotAllowed, .permit2AllowanceRequired].contains(s.kind) { throw Failure(402, "surplus_\(s.kind.rawValue)", s.text) }
                    throw Failure(s.sent ? 502 : 503, "surplus_\(s.kind.rawValue)", s.text)
                } catch let f as Failure { if f.code == "surplus_unavailable" { definitePreCharge = true }; throw f }
                catch { logger.error("door Surplus completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "surplus_failed", error.localizedDescription) }
            case .compat(let r):
                dispatchedPaid = true
                do { completion = try await parts.compatComplete(r, ready.body, ready.identity) }
                catch let f as Failure { if f.code == "provider_unavailable" || f.code == "engy_no_eligible_worker" || f.code == "chutes_attestation_failed" || Self.isDefinitePreChargeFailure(f) { definitePreCharge = true }; throw f }
                catch { logger.error("door \(r.rawValue, privacy: .public) failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "provider_failed", error.localizedDescription) }
            }
            providerResponded = true; var completionData = completion
            if ready.way.route == .local, !ready.declaredTools.isEmpty,
               let compStr = String(data: completionData, encoding: .utf8),
               let healed = try? CloakFFI.healLocalToolCalls(completionJSON: compStr, declaredTools: ready.declaredTools, scanSecrets: ready.scanSecretsOnHeal),
               healed.healedCount > 0 || healed.strippedMarkupCount > 0 {
                completionData = Data(healed.dataUtf8.utf8)
                if healed.healedCount > 0 { note(ready.listed) { $0.healedToolCalls = healed.healedCount } }
            }
            if ready.way.route == .local,
               let compStr = String(data: completionData, encoding: .utf8),
               let guarded = try? CloakFFI.guardCompletionLoops(completionJSON: compStr), guarded.trimmedTokens > 0 {
                completionData = Data(guarded.dataUtf8.utf8)
                note(ready.listed) { $0.loopTrimmedTokens = guarded.trimmedTokens }
            }
            if let map = ready.restoreMap ?? redactionMaps[ready.sessionKey], !map.isEmpty {
                let (restored, count) = PrivacyShield.restoreCompletionJSON(completionData, map: map); completionData = restored
                if count > 0 { note(ready.listed) { $0.restoredPlaceholderCount = count; $0.sentReceipt?.restoredPlaceholderCount = count } }
            }
            let parsedUsage = Self.parseTokenUsage(from: completionData)
            if let u = parsedUsage {
                note(ready.listed) { e in
                    e.promptTokens = u.prompt; e.completionTokens = u.completion
                    e.cachedPromptTokens = u.cached; e.cacheWriteTokens = u.cacheWrite; e.cacheHitPercent = u.hitPct
                    if let existing = e.sentReceipt?.usage {
                        e.sentReceipt?.usage = existing.withTokens(prompt: u.prompt, completion: u.completion, cachedInput: u.cached, cacheWrite: u.cacheWrite, cachedIncluded: u.cachedIncluded)
                    }
                }
            }
            var response = switch ready.wire {
            case .anthropic(let m): try Anthropic.answer(completionData, requestedModel: m, streaming: ready.streaming)
            case .responses(let m): try Responses.answer(completionData, requestedModel: m, streaming: ready.streaming)
            case .chatCompletions: try Asked.answer(completionData, streaming: ready.streaming)
            }
            if let pct = parsedUsage?.hitPct { response.headers.append(("X-Cloak-Prompt-Cache-Hit-Pct", String(pct))) }
            if let ed = ready.economyDecision { response.headers.append(("X-Cloak-Economy-Decision", ed)) }
            if let er = ready.economyReason { response.headers.append(("X-Cloak-Economy-Reason", er)) }
            if ready.degradedPrivacyReason != nil { response.headers.append(("X-Cloak-Privacy-Mode", "degraded-regex-only")) }
            if let resID = ready.reservationID { await settleReservation(ready: ready, reservationID: resID, completion: completion, tempoVoucherDeltaMicroUSD: tempoDelta) }
            let targetModel = (try? JSONSerialization.jsonObject(with: ready.body) as? [String: Any])?["model"] as? String
            parts.onRailOutcome(ready.way.route, targetModel, true, nil, false); return .sent(ready.listed, .success(response))
        } catch {
            let targetModel = (try? JSONSerialization.jsonObject(with: ready.body) as? [String: Any])?["model"] as? String
            let acceptedUncertain = dispatchedPaid && !definitePreCharge && !Self.isDefinitePreChargeFailure(error)
            parts.onRailOutcome(ready.way.route, targetModel, false, error.code, acceptedUncertain)
            if let resID = ready.reservationID { await settleFailedReservation(ready: ready, reservationID: resID, providerResponded: providerResponded, dispatchedPaidRequest: dispatchedPaid, definitePreChargeStop: definitePreCharge, error: error) }
            return .sent(ready.listed, .failure(error))
        }
    }

    private func settleReservation(ready: Ready, reservationID: UUID, completion: Data, tempoVoucherDeltaMicroUSD: UInt64?) async {
        let resStr = ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD
        func commitSettled(_ amount: UInt64, source: SpendCostSource, diem: UInt64? = nil, usd: UInt64? = nil, receipt: CloudUsageReceipt, detail: String) async {
            await parts.spendLedger.settle(reservationID: reservationID, actualMicroUSD: amount, costSource: source, diemCreditsMicroUSD: diem, usdCreditsMicroUSD: usd)
            spendSnapshot = await parts.spendLedger.snapshot()
            let u = Self.parseTokenUsage(from: completion)
            let enriched = u.map { receipt.withTokens(prompt: $0.prompt, completion: $0.completion, cachedInput: $0.cached, cacheWrite: $0.cacheWrite, cachedIncluded: $0.cachedIncluded) } ?? receipt
            note(ready.listed) { e in e.chargedMicroUSD = amount; e.spendStatus = .settled; e.sentReceipt?.usage = enriched; e.sentReceipt?.spending = CloudSpendingSummary(method: enriched.spendingSummaryMethod, detail: detail) }
        }
        func commitAmbiguous(_ receipt: CloudUsageReceipt, detail: String) async {
            await parts.spendLedger.markAmbiguous(reservationID: reservationID); spendSnapshot = await parts.spendLedger.snapshot()
            note(ready.listed) { e in e.chargedMicroUSD = ready.estimatedMaxMicroUSD; e.spendStatus = .ambiguous; e.sentReceipt?.usage = receipt; e.sentReceipt?.spending = CloudSpendingSummary(method: receipt.spendingSummaryMethod, detail: detail) }
        }
        let estimated = Self.estimatedMicroUSDFromUsage(from: completion, pricing: ready.pricing)
        func commitEstOrUnres(_ funding: SpendFundingKind, rail: String?, noteFn: (String) -> String, detailFn: (String) -> String, unres: CloudUsageReceipt, unresDetail: String) async {
            if let est = estimated {
                let s = ArcUSDC(microUnits: est).formattedUSD
                await commitSettled(est, source: .estimated, receipt: CloudUsageReceipt(fundingKind: funding, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: rail, note: noteFn(s)), detail: detailFn(s))
            } else { await commitAmbiguous(unres, detail: unresDetail) }
        }
        switch ready.way {
        case .venice(let pays):
            if let rep = VeniceCost.parse(fromCompletionJSON: completion) {
                await commitSettled(rep.totalComputeMicroUSD ?? 0, source: .reported, diem: rep.diemMicroUnits, usd: rep.usdMicroUnits, receipt: .forVeniceCompletion(pays: pays, usageCost: rep, promptTokens: nil, answerTokens: nil), detail: "\(rep.formattedSummary) (reserved up to \(resStr)).")
            } else {
                await commitEstOrUnres(pays == .key ? .accountCredit : .walletPayment, rail: nil, noteFn: { "Estimated \($0) compute value from token counts (Venice omitted cost)." }, detailFn: { "Estimated \($0) compute usage (Venice omitted cost; reserved up to \(resStr))." },
                                       unres: .unresolvedVenice(pays: pays, reason: "provider omitted cost and token counts"), unresDetail: "Usage unknown — Venice omitted cost and token counts (conservatively counted up to \(resStr)).")
            }
        case .wallet:
            if let d = tempoVoucherDeltaMicroUSD, d > 0 {
                await commitSettled(d, source: .reported, receipt: .forBoundlessCompletion(voucherDeltaMicroUSD: d, promptTokens: nil, answerTokens: nil), detail: "Channel voucher: \(ArcUSDC(microUnits: d).formattedUSD) USDC.e (reserved up to \(resStr)).")
            } else {
                await commitEstOrUnres(.walletPayment, rail: "Tempo USDC.e wallet (Boundless)", noteFn: { "Estimated \($0) USDC.e from token counts on Tempo." }, detailFn: { "Estimated \($0) USDC.e (reserved up to \(resStr))." },
                                       unres: .unresolvedBoundless(reason: "provider omitted voucher delta and token counts"), unresDetail: "Usage unknown — Boundless omitted voucher delta and token counts (conservatively counted up to \(resStr)).")
            }
        case .near:
            await commitEstOrUnres(.accountCredit, rail: "NEAR AI account (API key)", noteFn: { "Estimated \($0) compute value from NEAR token counts (no wallet transfer)." }, detailFn: { "Estimated \($0) compute usage on your NEAR AI account (reserved up to \(resStr))." },
                                   unres: .unresolvedNear(reason: "provider omitted token counts"), unresDetail: "Usage unknown — NEAR omitted token counts (conservatively counted up to \(resStr)).")
        case .phala:
            await commitEstOrUnres(.accountCredit, rail: "Phala account (API key)", noteFn: { "Estimated \($0) compute value from Phala token counts (no wallet transfer)." }, detailFn: { "Estimated \($0) compute usage on your Phala account (reserved up to \(resStr))." },
                                   unres: .unresolvedProvider(rail: "Phala account (API key)", reason: "provider omitted token counts"), unresDetail: "Usage unknown — Phala omitted token counts (conservatively counted up to \(resStr)).")
        case .surplus:
            await commitEstOrUnres(.walletPayment, rail: "Surplus · Base USDC x402 / Key", noteFn: { "Estimated \($0) compute value from Surplus token counts." }, detailFn: { "Estimated \($0) compute usage on Surplus (reserved up to \(resStr))." },
                                   unres: .unresolvedSurplus(reason: "provider omitted token counts"), unresDetail: "Usage unknown — Surplus omitted token counts (conservatively counted up to \(resStr)).")
        case .payer, .local:
            await commitEstOrUnres(.walletPayment, rail: "Ethereum ETH deposit (zkAPI)", noteFn: { "Estimated \($0) compute value from token counts (settled in ETH from your zkAPI deposit)." }, detailFn: { "Estimated \($0) compute usage from zkAPI ETH deposit (reserved up to \(resStr))." },
                                   unres: .unresolvedZkAPI(reason: "provider omitted token counts"), unresDetail: "Usage unknown — Anon Inference omitted token counts (conservatively counted up to \(resStr)).")
        case .compat(let r):
            let isWallet = r == .openGradientVerified
            let rail = isWallet ? "OpenGradient · Base $OPG x402" : "\(r.providerName) account (API key)"
            let funding: SpendFundingKind = isWallet ? .walletPayment : .accountCredit
            await commitEstOrUnres(funding, rail: rail, noteFn: { "Estimated \($0) compute value from \(r.providerName) token counts\(isWallet ? " (Base $OPG x402)" : " (no wallet transfer)")." }, detailFn: { "Estimated \($0) compute usage on \(r.providerName) (reserved up to \(resStr))." },
                                   unres: .unresolvedProvider(rail: rail, reason: "provider omitted cost or token counts"), unresDetail: "Usage unknown — \(r.providerName) omitted cost/tokens (conservatively counted up to \(resStr)).")
        }
        let entry = requests.first(where: { $0.id == ready.listed })
        if let holdID = ready.permissionHoldID {
            if entry?.spendStatus == .ambiguous { permissionCenter.chargeAmbiguousInferenceBudgetHold(holdID) }
            else { permissionCenter.settleInferenceBudgetHold(holdID, actualMicroUSD: entry?.chargedMicroUSD ?? 0) }
        } else if let charged = entry?.chargedMicroUSD, charged > 0 { permissionCenter.recordInferenceSpend(for: ready.app, microUSD: charged) }
        if let tid = ready.taskID, let tmDir = parts.taskmarketDataDir(), !tmDir.isEmpty,
           let charged = entry?.chargedMicroUSD, charged > 0 {
            try? CloakFFI.recordTaskCloudSpend(dataDir: tmDir, taskID: tid, spentMicroUSD: charged, harnessID: ready.appName)
        }
    }

    private func settleFailedReservation(ready: Ready, reservationID: UUID, providerResponded: Bool, dispatchedPaidRequest: Bool, definitePreChargeStop: Bool, error: Failure) async {
        let isAmbiguous = providerResponded || (dispatchedPaidRequest && !definitePreChargeStop && !Self.isDefinitePreChargeFailure(error))
        if isAmbiguous { await parts.spendLedger.markAmbiguous(reservationID: reservationID) } else { await parts.spendLedger.release(reservationID: reservationID, failed: true) }
        let finalStatus: SpendReceipt.Status = isAmbiguous ? .ambiguous : .failed; spendSnapshot = await parts.spendLedger.snapshot()
        if let holdID = ready.permissionHoldID {
            if isAmbiguous { permissionCenter.chargeAmbiguousInferenceBudgetHold(holdID) } else { permissionCenter.releaseInferenceBudgetHold(holdID) }
        } else if isAmbiguous && ready.estimatedMaxMicroUSD > 0 { permissionCenter.recordInferenceSpend(for: ready.app, microUSD: ready.estimatedMaxMicroUSD) }
        if isAmbiguous, let tid = ready.taskID, let tmDir = parts.taskmarketDataDir(), !tmDir.isEmpty, ready.estimatedMaxMicroUSD > 0 {
            try? CloakFFI.recordTaskCloudSpend(dataDir: tmDir, taskID: tid, spentMicroUSD: ready.estimatedMaxMicroUSD, harnessID: ready.appName)
        }
        note(ready.listed) { e in
            e.spendStatus = finalStatus
            if isAmbiguous {
                e.chargedMicroUSD = ready.estimatedMaxMicroUSD
                switch ready.way {
                case .venice(let p): e.sentReceipt?.usage = .unresolvedVenice(pays: p); case .surplus: e.sentReceipt?.usage = .unresolvedSurplus()
                case .wallet: e.sentReceipt?.usage = .unresolvedBoundless(); case .near: e.sentReceipt?.usage = .unresolvedNear(); case .phala: e.sentReceipt?.usage = .unresolvedProvider(rail: "Phala account (API key)")
                case .payer: e.sentReceipt?.usage = .unresolvedZkAPI(); case .compat(let r): e.sentReceipt?.usage = .unresolvedProvider(rail: r == .openGradientVerified ? "OpenGradient · Base $OPG x402" : "\(r.providerName) account (API key)"); case .local: break
                }
            }
            if let existing = e.sentReceipt?.spending {
                let d = switch finalStatus {
                case .ambiguous: "Ambiguous charge (conservatively counted up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD))."
                case .failed, .released: "No charge (reservation released after pre-charge stop)."; case .settled, .reserved: existing.detail
                }
                e.sentReceipt?.spending = CloudSpendingSummary(method: existing.method, detail: d)
            }
        }
    }

    internal nonisolated static func isDefinitePreChargeFailure(_ error: Failure) -> Bool {
        [400, 401, 402, 403, 404, 422, 429].contains(error.status) || [
            "no_funds", "no_wallet", "model_not_found", "model_unavailable", "capability_unsupported",
            "orbio_tor_not_qualified", "orbio_worker_unavailable", "orbio_trust_policy_outdated",
            "orbio_broker_blocked", "orbio_not_connected", "orbio_scope_required", "orbio_profile_blocked",
            "orbio_incognito_unavailable", "orbio_gateway_unavailable",
            "opengradient_not_configured", "opengradient_tor_not_qualified",
            "opengradient_profile_blocked", "opengradient_wallet_missing",
            "opengradient_payment_pending", "opengradient_budget_rejected",
            "opengradient_disallowed_url", "opengradient_unsupported",
        ].contains(error.code)
    }
    private nonisolated static func safeMicroUSD(tokens: Int, ratePerMillion: Double) -> UInt64 {
        guard tokens > 0, ratePerMillion.isFinite, ratePerMillion > 0 else { return 0 }
        let p = ceil(Double(tokens) * ratePerMillion); return (!p.isFinite || p >= Double(UInt64.max)) ? .max : UInt64(p)
    }
    private nonisolated static func planSpendAndCapOutput(body: Data, pricing: ModelPricing?, fallbackMinMicroUSD: UInt64, policyEnabled: Bool, effectiveCapMicroUSD: UInt64) -> (body: Data, estimatedMaxMicroUSD: UInt64) {
        let inRate = pricing?.inputPerMillionUSD ?? fallbackInputPerMillionUSD, outRate = pricing?.outputPerMillionUSD ?? fallbackOutputPerMillionUSD
        let inCost = safeMicroUSD(tokens: max(1, (body.count + 2) / 3), ratePerMillion: inRate), protoCap = pricing?.protocolCapMicroUSD ?? 0
        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            return (body, max(fallbackMinMicroUSD, protoCap, inCost.saturatingAdd(safeMicroUSD(tokens: defaultUnboundedOutputTokens, ratePerMillion: outRate))))
        }
        if let maxOut = (root["max_completion_tokens"] as? Int) ?? (root["max_tokens"] as? Int), maxOut > 0 {
            return (body, max(fallbackMinMicroUSD, protoCap, inCost.saturatingAdd(safeMicroUSD(tokens: maxOut, ratePerMillion: outRate))))
        }
        if policyEnabled {
            if inCost < effectiveCapMicroUSD {
                let raw = floor(Double(effectiveCapMicroUSD - inCost) / max(0.01, outRate)), aff = raw >= 16_384 ? 16_384 : Int(max(0, raw))
                if aff >= minAllowedOutputTokens {
                    let capped = min(aff, 16_384); root["max_tokens"] = capped
                    let cb = (try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes])) ?? body
                    return (cb, max(fallbackMinMicroUSD, protoCap, inCost.saturatingAdd(safeMicroUSD(tokens: capped, ratePerMillion: outRate))))
                }
            }
            return (body, max(fallbackMinMicroUSD, protoCap, inCost.saturatingAdd(UInt64(ceil(Double(minAllowedOutputTokens) * outRate))), effectiveCapMicroUSD.saturatingAdd(1)))
        }
        return (body, max(fallbackMinMicroUSD, protoCap, inCost.saturatingAdd(UInt64(ceil(Double(defaultUnboundedOutputTokens) * outRate)))))
    }
    private struct ParsedTokenUsage: Sendable {
        let prompt, completion, cached, cacheWrite, hitPct: Int?
        let cachedIncluded: Bool
    }
    private nonisolated static func parseTokenUsage(from completion: Data) -> ParsedTokenUsage? {
        guard let u = (try? JSONSerialization.jsonObject(with: completion) as? [String: Any])?["usage"] as? [String: Any] else { return nil }
        let prompt = (u["prompt_tokens"] as? Int) ?? (u["input_tokens"] as? Int)
        let comp = (u["completion_tokens"] as? Int) ?? (u["output_tokens"] as? Int)
        let details = u["prompt_tokens_details"] as? [String: Any]
        let cached = (details?["cached_tokens"] as? Int) ?? (u["cache_read_input_tokens"] as? Int)
        let write = (u["cache_creation_input_tokens"] as? Int) ?? (details?["cache_write_tokens"] as? Int)
        guard prompt != nil || comp != nil || cached != nil else { return nil }
        let cachedIncluded = (u["cache_read_input_tokens"] == nil)
        let hitPct: Int? = {
            guard let c = cached, c > 0 else { return nil }
            let denom = cachedIncluded ? max(prompt ?? 0, c) : (prompt ?? 0) + c + (write ?? 0)
            return denom > 0 ? min(100, (c * 100) / denom) : nil
        }()
        return ParsedTokenUsage(prompt: prompt, completion: comp, cached: cached, cacheWrite: write, hitPct: hitPct, cachedIncluded: cachedIncluded)
    }
    private nonisolated static func estimatedMicroUSDFromUsage(from completion: Data, pricing: ModelPricing?) -> UInt64? {
        guard let u = (try? JSONSerialization.jsonObject(with: completion) as? [String: Any])?["usage"] as? [String: Any] else { return nil }
        let inp = (u["prompt_tokens"] as? Int) ?? (u["input_tokens"] as? Int) ?? 0, out = (u["completion_tokens"] as? Int) ?? (u["output_tokens"] as? Int) ?? 0
        guard inp > 0 || out > 0 else { return nil }
        return max(1, UInt64(ceil((Double(inp) * (pricing?.inputPerMillionUSD ?? fallbackInputPerMillionUSD)) + (Double(out) * (pricing?.outputPerMillionUSD ?? fallbackOutputPerMillionUSD)))))
    }
    private nonisolated static func modelPricing(in list: Data, for modelID: String) -> ModelPricing? {
        guard let m = ((try? JSONSerialization.jsonObject(with: list) as? [String: Any])?["data"] as? [[String: Any]])?.first(where: { ($0["id"] as? String) == modelID }) else { return nil }
        let cap: UInt64? = (m["oaRequestLimitMicroUsd"] as? UInt64) ?? (m["oaRequestLimitMicroUsd"] as? Int).flatMap { $0 > 0 ? UInt64($0) : nil } ?? (m["oaRequestLimitMicroUsd"] as? String).flatMap(UInt64.init)
        var inp: Double?, out: Double?
        if let p = m["pricing"] as? [String: Any] {
            if let v = doubleValue(p["input"]), v >= 0 { inp = v }; if let v = doubleValue(p["output"]), v >= 0 { out = v }
            if inp == nil, let v = doubleValue(p["prompt"]), v >= 0 { inp = v * 1_000_000.0 }; if out == nil, let v = doubleValue(p["completion"]), v >= 0 { out = v * 1_000_000.0 }
        }
        return (cap != nil || inp != nil || out != nil) ? ModelPricing(protocolCapMicroUSD: cap, inputPerMillionUSD: inp, outputPerMillionUSD: out) : nil
    }
    private nonisolated static func doubleValue(_ raw: Any?) -> Double? { (raw as? Double) ?? (raw as? Int).map(Double.init) ?? (raw as? String).flatMap(Double.init) }
    @concurrent private static func pairs(_ asked: Asked, sent: [[UInt8]]) async -> [AgentRequest.Message] {
        zip(asked.messages, sent).compactMap { msg, s in guard let d = msg.draft, let t = text(ofUser: s) else { return nil }; return AgentRequest.Message(written: d.texts.joined(separator: "\n"), sent: t) }
    }
    private func note(_ id: AgentRequest.ID, _ change: (inout AgentRequest) -> Void) { if let i = requests.firstIndex(where: { $0.id == id }) { change(&requests[i]) } }
    private func sealing() async throws(Failure) -> SymmetricKey {
        if case .loading(let t) = access { await t.value }
        switch access {
        case .read(let k?): return k
        case .read(nil):
            do { guard let k = try await parts.sealing() else { throw CocoaError(.fileReadNoPermission) }; access = .read(k); return k }
            catch { logger.error("cannot get the key for the deposit: \(String(describing: error), privacy: .public)"); throw Failure(502, "failed", "Cloak couldn't read its key.") }
        case .unread, .loading, .failed: throw .stopped
        }
    }

    public nonisolated static func evaluateDecisionJSON(body: Data, systemOne: Bool, localURL: String? = nil) throws -> Data {
        guard var reqObj = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else { throw Failure(400, "invalid_json", "Decision request must be a JSON object.") }
        if let localURL, !localURL.isEmpty { reqObj["localUrl"] = localURL }
        guard let reqData = try? JSONSerialization.data(withJSONObject: reqObj, options: [.withoutEscapingSlashes]), let reqStr = String(data: reqData, encoding: .utf8) else {
            throw Failure(400, "invalid_json", "Could not encode decision request.")
        }
        let raw = try CloakFFI.invokeRawJSONData("decisions.evaluate", rawParamsJSON: reqStr)
        guard systemOne else { return raw }
        guard let d = try? JSONSerialization.jsonObject(with: raw) as? [String: Any] else { throw Failure(500, "decision_error", "Invalid decision payload.") }
        let kind = (d["kind"] as? String) ?? ""
        var out: [String: Any] = ["id": d["id"] ?? "", "object": "systemone.decision", "model": d["model"] ?? "", "probability": d["confidence"] ?? 0.5, "probabilities": d["probabilities"] ?? [:], "backend": d["backend"] ?? "heuristic_fallback", "latencyMs": d["latencyMs"] ?? 0]
        if kind == "predicate" { out["noul"] = (d["result"] as? Bool) ?? false }
        else if kind == "choice" { out["choice"] = (d["result"] as? String) ?? "" }
        else if kind == "score" { out["score"] = d["result"] ?? d["confidence"] ?? 0.5 }
        return try JSONSerialization.data(withJSONObject: out, options: [.withoutEscapingSlashes])
    }

    private static func orderedIDs(_ list: Data) -> [String]? {
        guard let data = try? GoJSON.read([UInt8](list)).members?["data"], case .array(let models) = data.value else { return nil }
        return models.compactMap { if case .string(let id)? = $0.members?["id"]?.value { id } else { nil } }
    }
    private nonisolated static func extractDeclaredToolNames(from body: Data) -> [String] {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
              let tools = root["tools"] as? [[String: Any]] else { return [] }
        return tools.compactMap { (($0["function"] as? [String: Any])?["name"] as? String) ?? ($0["name"] as? String) }
    }
}

private extension UInt64 {
    func saturatingAdd(_ other: UInt64) -> UInt64 { let (sum, ov) = addingReportingOverflow(other); return ov ? .max : sum }
}
