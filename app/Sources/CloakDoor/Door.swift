import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import CryptoKit
import Foundation
import Network
import Observation
import os

/// Three-tier gateway permission posture governing provider-billed extras and
/// adaptive local-to-cloud spill. Never relaxes Local Only, Offline Session,
/// secret blocking, enclave attestation, or owner wallet signing.
public enum DoorGatewayPolicy: String, Codable, CaseIterable, Identifiable, Equatable, Hashable, Sendable {
    case requestReview = "request_review"
    case auto = "auto"
    case turbo = "turbo"

    public var id: Self { self }
    public var title: String {
        switch self {
        case .requestReview: "Request Review"
        case .auto: "Auto"
        case .turbo: "Turbo"
        }
    }
    public var subtitle: String {
        switch self {
        case .requestReview: "Hold elevated provider features and cloud spill until you approve."
        case .auto: "Allow standard agent tools and bounded routing within Spend Guardrails."
        case .turbo: "Pass through provider extras like server tools and beta flags without extra stops."
        }
    }
}

/// Per-app routing, project, pause, and deterministic spending rules persisted in Cloak's sealed `agents` file.
public struct AgentAppPolicy: Codable, Sendable, Equatable {
    public var route: Door.MacRoute? = nil, modelOverride: String? = nil, allowedAlternatives: [Door.MacRoute] = []
    public var dailyLimitMicroUSD: UInt64? = nil, monthlyLimitMicroUSD: UInt64? = nil, perRequestLimitMicroUSD: UInt64? = nil
    public var projectID: UUID? = nil, isPaused = false, pinnedToMenuBar = false, localOnly = false, leanLocalMode = false
    public var thinkingBudgetTokens: Int? = nil, repetitionGuardEnabled = true
    public var gatewayPermissionOverride: DoorGatewayPolicy? = nil
    public struct TempoAllowance: Codable, Sendable, Equatable {
        public let id: UUID
        public let limit: UInt64
        public internal(set) var remaining: UInt64

        public init(microUSD: UInt64) {
            id = UUID()
            limit = microUSD
            remaining = microUSD
        }
    }
    public var tempoAllowance: TempoAllowance?
    public static let `default` = AgentAppPolicy()
}

public extension AgentAppPolicy {
    init(from decoder: any Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        self.init(route: try v.decodeIfPresent(Door.MacRoute.self, forKey: .route), modelOverride: try v.decodeIfPresent(String.self, forKey: .modelOverride),
                  allowedAlternatives: try v.decode([Door.MacRoute].self, forKey: .allowedAlternatives), dailyLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .dailyLimitMicroUSD),
                  monthlyLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .monthlyLimitMicroUSD), perRequestLimitMicroUSD: try v.decodeIfPresent(UInt64.self, forKey: .perRequestLimitMicroUSD),
                  projectID: try v.decodeIfPresent(UUID.self, forKey: .projectID), isPaused: try v.decode(Bool.self, forKey: .isPaused),
                  pinnedToMenuBar: try v.decodeIfPresent(Bool.self, forKey: .pinnedToMenuBar) ?? false,
                  localOnly: try v.decodeIfPresent(Bool.self, forKey: .localOnly) ?? false,
                  leanLocalMode: try v.decodeIfPresent(Bool.self, forKey: .leanLocalMode) ?? false,
                  thinkingBudgetTokens: try v.decodeIfPresent(Int.self, forKey: .thinkingBudgetTokens),
                  repetitionGuardEnabled: try v.decodeIfPresent(Bool.self, forKey: .repetitionGuardEnabled) ?? true,
                  gatewayPermissionOverride: try v.decodeIfPresent(DoorGatewayPolicy.self, forKey: .gatewayPermissionOverride),
                  tempoAllowance: try v.decodeIfPresent(TempoAllowance.self, forKey: .tempoAllowance))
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
        case local, near, venice, surplus, tempo, boundlessX402 = "boundless_x402", boundlessKey = "boundless_key", zkapi
        case primeInference = "prime_inference", openRouter = "openrouter", engy, deepInfra = "deepinfra"
        case akashMl = "akashml", malibu, antseed, chutes
        case orbioIncognito = "orbio_incognito", orbioGateway = "orbio_gateway"
        case openGradientPrivate = "opengradient_private", openGradientVerified = "opengradient_verified", phala, pearl
        case blackthorn
        case gray
        public var id: Self { self }; public var isCloud: Bool { self != .local }
        public var isCompatCloud: Bool {
            switch self {
            case .primeInference, .openRouter, .engy, .boundlessKey, .deepInfra, .akashMl, .malibu, .antseed, .chutes,
                 .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified, .pearl, .blackthorn, .gray:
                true
            default:
                false
            }
        }
        public var providerName: String { switch self {
        case .boundlessKey: "Boundless"
        case .boundlessX402: "Boundless on Base"
        case .local: "Local"; case .near: "NEAR AI"; case .venice: "Venice"; case .surplus: "Surplus"; case .tempo: "Boundless"; case .zkapi: "Anon Inference"
        case .primeInference: "Prime Inference"
        case .openRouter: "OpenRouter"
        case .engy: "Engy"
        case .deepInfra: "DeepInfra"
        case .akashMl: "AkashML"
        case .malibu: "Malibu"
        case .gray: "MegaETH Gray.ai"
        case .antseed: "Antseed"
        case .chutes: "Chutes"
        case .orbioIncognito: "Orbio Incognito"; case .orbioGateway: "Orbio Gateway"
        case .openGradientPrivate: "OpenGradient Private"
        case .openGradientVerified: "OpenGradient Verified"
        case .phala: "Phala"
        case .pearl: "Pearl"
        case .blackthorn: "Arcium Blackthorn"
        } }
        public var title: String { switch self {
        case .boundlessKey: "Boundless · API key"
        case .boundlessX402: "Boundless · Base USDC per request"
        case .local: "Local · Free"; case .near: "NEAR AI"; case .venice: "Venice · DIEM / Credits or Base USDC"
        case .surplus: "Surplus · Base USDC x402 / Key"; case .tempo: "Boundless · Tempo USDC.e"; case .zkapi: "Anon Inference · Unlinkable ETH"
        case .primeInference: "Prime Inference · API Key"; case .openRouter: "OpenRouter · API Key"
        case .engy: "Engy (SN53) · API Key"; case .deepInfra: "DeepInfra · Direct API Key"
        case .akashMl: "AkashML · Direct API Key"
        case .malibu: "Malibu · Apple Silicon Pool"
        case .gray: "MegaETH Gray.ai · TDX Gateway Market"
        case .antseed: "Antseed · Local P2P Buyer (Base USDC)"
        case .chutes: "Chutes (SN64) · API Key"
        case .orbioIncognito: "Orbio Incognito · Attested Private Text"; case .orbioGateway: "Orbio Gateway · Standard Cloud"
        case .openGradientPrivate: "OpenGradient Private · Confidential OHTTP"; case .openGradientVerified: "OpenGradient Verified · Base $OPG x402"
        case .phala: "Phala · Hardware TEE"
        case .pearl: "Pearl Inference · Prepaid USD Key"
        case .blackthorn: "Arcium Blackthorn · GPU-Only MPC & CC"
        } }
        public var isBoundless: Bool { self == .tempo || self == .boundlessX402 || self == .boundlessKey }
        package var isPinnedBoundless: Bool { self == .boundlessX402 || self == .boundlessKey }
        public var usesSpendLedger: Bool { self != .local && self != .near }
        public func allowsBackup(_ route: MacRoute) -> Bool {
            !isPinnedBoundless && !route.isPinnedBoundless && route != self
        }
        /// Hardware-attested / encrypted enclave routes that must fail closed and never silently downgrade.
        public var requiresStrictPrivacyBoundary: Bool {
            switch self {
            case .near, .phala, .orbioIncognito, .openGradientPrivate, .openGradientVerified, .blackthorn:
                true
            default:
                false
            }
        }
        /// Matches `cloak_core::DoorRoute` camelCase serde wire name.
        public var rustWireName: String {
            switch self {
            case .local: "local"
            case .near: "near"
            case .venice: "venice"
            case .surplus: "surplus"
            case .tempo: "tempo"
            case .boundlessX402: "boundlessX402"
            case .boundlessKey: "boundlessKey"
            case .zkapi: "zkapi"
            case .primeInference: "primeInference"
            case .openRouter: "openRouter"
            case .engy: "engy"
            case .deepInfra: "deepInfra"
            case .akashMl: "akashMl"
            case .malibu: "malibu"
            case .antseed: "antseed"
            case .chutes: "chutes"
            case .orbioIncognito: "orbioIncognito"
            case .orbioGateway: "orbioGateway"
            case .openGradientPrivate: "openGradientPrivate"
            case .openGradientVerified: "openGradientVerified"
            case .phala: "phala"
            case .pearl: "pearl"
            case .blackthorn: "blackthorn"
            case .gray: "gray"
            }
        }
        public init?(rustWireName: String) {
            if let match = Self.allCases.first(where: { $0.rustWireName == rustWireName || $0.rawValue == rustWireName }) {
                self = match
            } else {
                return nil
            }
        }
    }

    public struct WaterfallPolicy: Sendable, Equatable {
        public enum Strategy: String, Sendable, Equatable {
            case fillFirst, roundRobin, weightedRoundRobin
        }
        public let tiers: [[MacRoute]]
        public let disabled: Set<MacRoute>
        public let weights: [MacRoute: Int]
        public let strategy: Strategy
        public let localFallback: Bool
        public let affinityEnabled: Bool
        public let affinityTTLSeconds: TimeInterval
        public let configEpoch: Int
        public let gatewayPolicy: DoorGatewayPolicy
        public let routingBudgetAlphaPct: Int
        public let nimbusLocalOffload: Bool

        public init(
            tiers: [[MacRoute]] = [],
            disabled: Set<MacRoute> = [],
            weights: [MacRoute: Int] = [:],
            strategy: Strategy = .fillFirst,
            localFallback: Bool = false,
            affinityEnabled: Bool = false,
            affinityTTLSeconds: TimeInterval = 3600,
            configEpoch: Int = 0,
            gatewayPolicy: DoorGatewayPolicy = .auto,
            routingBudgetAlphaPct: Int = 25,
            nimbusLocalOffload: Bool = true
        ) {
            self.tiers = tiers
            self.disabled = disabled
            self.weights = weights
            self.strategy = strategy
            self.localFallback = localFallback
            self.affinityEnabled = affinityEnabled
            self.affinityTTLSeconds = affinityTTLSeconds
            self.configEpoch = configEpoch
            self.gatewayPolicy = gatewayPolicy
            self.routingBudgetAlphaPct = min(max(routingBudgetAlphaPct, 0), 100)
            self.nimbusLocalOffload = nimbusLocalOffload
        }
    }

    public struct ParanoidDoorPolicy: Sendable {
        public let enabled: Bool
        public let offlineSessionEnforced: Bool
        public let securityProfile: String
        public let localModelReady: Bool
        public let installedModelLabel: String?
        public let torReady: Bool
        public let coverRequired: Bool
        public let coverState: String
        public let zkapiReady: Bool
        public let rewriterReady: Bool
        public let hostRamGb: UInt64

        public init(
            enabled: Bool = false,
            offlineSessionEnforced: Bool = false,
            securityProfile: String = "privateCloud",
            localModelReady: Bool = false,
            installedModelLabel: String? = nil,
            torReady: Bool = false,
            coverRequired: Bool = false,
            coverState: String = "off",
            zkapiReady: Bool = false,
            rewriterReady: Bool = false,
            hostRamGb: UInt64 = max(1, UInt64(ProcessInfo.processInfo.physicalMemory / 1_073_741_824))
        ) {
            self.enabled = enabled
            self.offlineSessionEnforced = offlineSessionEnforced
            self.securityProfile = securityProfile
            self.localModelReady = localModelReady
            self.installedModelLabel = installedModelLabel
            self.torReady = torReady
            self.coverRequired = coverRequired
            self.coverState = coverState
            self.zkapiReady = zkapiReady
            self.rewriterReady = rewriterReady
            self.hostRamGb = hostRamGb
        }
    }

    public struct Parts: Sendable {
        public typealias LocalStreamHandler = @Sendable (
            _ body: Data,
            _ onPartial: (@Sendable (String) -> Void)?
        ) async throws -> Data
        public typealias NearCompleteHandler = @Sendable (Data) async throws -> (
            reply: Data, proof: NearProof, signature: NearResponseSignature?
        )
        public typealias NearStreamHandler = @Sendable (
            _ body: Data,
            _ onChunk: @escaping @Sendable (Data) async throws -> Void
        ) async throws -> (proof: NearProof, signature: NearResponseSignature?)
        public typealias VeniceStreamHandler = @Sendable (
            _ body: Data,
            _ identity: String,
            _ onHeaders: @escaping @Sendable ([String: String], Bool) async -> Void,
            _ onChunk: @escaping @Sendable (Data) async throws -> Void
        ) async throws -> [String: String]
        public typealias SurplusStreamHandler = @Sendable (
            _ body: Data,
            _ identity: String,
            _ reserved: UInt64,
            _ onHeaders: @escaping @Sendable (SurplusTurnReceipt, Bool) async -> Void,
            _ onChunk: @escaping @Sendable (Data) async throws -> Void,
            _ onEOF: @escaping @Sendable () async throws -> Void
        ) async throws -> SurplusTurnReceipt
        public typealias BoundlessRequestHandler = @Sendable (
            _ request: BoundlessRequest,
            _ onChunk: @escaping @Sendable (Data) async throws -> Void
        ) async throws -> BoundlessResult
        let reword: @Sendable ([String]) async throws(RewriteStop) -> [String], queue: PayQueue, exchange: Exchange
        let wallet: @Sendable () async throws -> String?, key: Remote.Key, sealing: @Sendable () async throws -> SymmetricKey?
        let macRoute: @Sendable () -> MacRoute, routeAllowed: @Sendable (MacRoute) -> String?
        let localModels, nearModels, veniceModels, surplusModels, phalaModels: @Sendable () async throws -> Data
        let localComplete, localEmbeddings, nearComplete: @Sendable (Data) async throws -> Data
        let localStream: LocalStreamHandler?
        let nearCompleteVerified: NearCompleteHandler?
        let nearStream: NearStreamHandler?
        let phalaComplete: @Sendable (Data) async throws -> (reply: Data, evidence: PhalaEvidence?)
        let veniceComplete: @Sendable (Data, String) async throws -> Data
        let surplusComplete: @Sendable (Data, String, UInt64) async throws -> Data
        let veniceStream: VeniceStreamHandler?
        let surplusStream: SurplusStreamHandler?
        let boundlessModels: @Sendable (String?) async throws -> Data
        let boundlessRequest: BoundlessRequestHandler
        let compatModels: @Sendable (MacRoute) async throws -> Data
        let compatComplete: @Sendable (MacRoute, Data, String) async throws -> Data
        let decisionServerURL, preferredVeniceModel, preferredSurplusModel, forcedModel: @Sendable () -> String?
        let venicePays: @Sendable () -> VeniceChat.Pays, preferredModel: @Sendable (Payment) -> String?
        let spendLedger: SpendLedger, spendPolicy: @Sendable () -> SpendPolicy, requestMaxMicroUSD: @Sendable (Payment) -> UInt64
        let privacyPolicy: @Sendable () -> PrivacyShieldPolicy, privacyPolicyForProject: @Sendable (UUID?) -> (policy: PrivacyShieldPolicy, projectName: String?)
        let routeTransportDescription: @Sendable (MacRoute) -> String, boundlessAttribution: @Sendable () -> Bool
        let neuralDetector: NeuralSpanDetector?, autoFailoverRoutes: @Sendable (MacRoute) -> [MacRoute]
        let waterfallPolicy: @Sendable () -> WaterfallPolicy
        let onRailOutcome: @Sendable (MacRoute, String?, Bool, String?, Bool) -> Void, contextProvider: @Sendable (UUID?) -> LocalContextSnapshot
        let remoteMCPPolicy: @Sendable () -> (dataDir: String, securityProfile: String, offlineEnforced: Bool)
        let taskmarketDataDir: @Sendable () -> String?
        let paranoidPolicy: @MainActor @Sendable () -> ParanoidDoorPolicy

        public init(
            reword: @escaping @Sendable ([String]) async throws(RewriteStop) -> [String], queue: PayQueue,
            exchange: @escaping Exchange, wallet: @escaping @Sendable () async throws -> String?, key: @escaping Remote.Key,
            sealing: @escaping @Sendable () async throws -> SymmetricKey?, macPayment: @escaping @Sendable () -> Payment = { .zkapi },
            macRoute: (@Sendable () -> MacRoute)? = nil, routeAllowed: @escaping @Sendable (MacRoute) -> String? = { _ in nil },
            localModels: @escaping @Sendable () async throws -> Data = { Data(#"{"object":"list","data":[{"id":"cloak-local"}]}"#.utf8) },
            localComplete: (@Sendable (Data) async throws -> Data)? = nil,
            localStream: LocalStreamHandler? = nil,
            localEmbeddings: (@Sendable (Data) async throws -> Data)? = nil,
            decisionServerURL: @escaping @Sendable () -> String? = { nil },
            nearModels: @escaping @Sendable () async throws -> Data = { Data(#"{"object":"list","data":[{"id":"Qwen/Qwen3.8-27B","object":"model","owned_by":"near-ai"}]}"#.utf8) },
            nearComplete: (@Sendable (Data) async throws -> Data)? = nil,
            nearCompleteVerified: NearCompleteHandler? = nil,
            nearStream: NearStreamHandler? = nil,
            veniceModels: (@Sendable () async throws -> Data)? = nil,
            veniceComplete: (@Sendable (Data, String) async throws -> Data)? = nil,
            veniceStream: VeniceStreamHandler? = nil,
            venicePays: @escaping @Sendable () -> VeniceChat.Pays = { .wallet },
            preferredVeniceModel: @escaping @Sendable () -> String? = { nil }, surplusModels: (@Sendable () async throws -> Data)? = nil,
            surplusComplete: (@Sendable (Data, String, UInt64) async throws -> Data)? = nil,
            surplusStream: SurplusStreamHandler? = nil, preferredSurplusModel: @escaping @Sendable () -> String? = { nil },
            boundlessModels: (@Sendable (String?) async throws -> Data)? = nil, boundlessRequest: BoundlessRequestHandler? = nil,
            compatModels: (@Sendable (MacRoute) async throws -> Data)? = nil,
            compatComplete: (@Sendable (MacRoute, Data, String) async throws -> Data)? = nil,
            phalaModels: (@Sendable () async throws -> Data)? = nil, phalaComplete: (@Sendable (Data) async throws -> (reply: Data, evidence: PhalaEvidence?))? = nil,
            preferredModel: @escaping @Sendable (Payment) -> String? = { _ in nil }, forcedModel: @escaping @Sendable () -> String? = { nil },
            spendLedger: SpendLedger = SpendLedger(), spendPolicy: @escaping @Sendable () -> SpendPolicy = { .disabled },
            requestMaxMicroUSD: @escaping @Sendable (Payment) -> UInt64 = { _ in 50_000 },
            privacyPolicy: @escaping @Sendable () -> PrivacyShieldPolicy = { .disabled },
            privacyPolicyForProject: (@Sendable (UUID?) -> (policy: PrivacyShieldPolicy, projectName: String?))? = nil,
            routeTransportDescription: (@Sendable (MacRoute) -> String)? = nil, boundlessAttribution: @escaping @Sendable () -> Bool = { false },
            neuralDetector: NeuralSpanDetector? = nil, autoFailoverRoutes: @escaping @Sendable (MacRoute) -> [MacRoute] = { _ in [] },
            waterfallPolicy: @escaping @Sendable () -> WaterfallPolicy = { WaterfallPolicy() },
            onRailOutcome: @escaping @Sendable (MacRoute, String?, Bool, String?, Bool) -> Void = { _, _, _, _, _ in },
            contextProvider: @escaping @Sendable (UUID?) -> LocalContextSnapshot = { _ in .empty },
            remoteMCPPolicy: (@Sendable () -> (dataDir: String, securityProfile: String, offlineEnforced: Bool))? = nil,
            taskmarketDataDir: @escaping @Sendable () -> String? = { nil },
            paranoidPolicy: @escaping @MainActor @Sendable () -> ParanoidDoorPolicy = { ParanoidDoorPolicy() }
        ) {
            self.reword = reword; self.queue = queue; self.exchange = exchange; self.wallet = wallet; self.key = key; self.sealing = sealing
            self.macRoute = macRoute ?? { switch macPayment() { case .zkapi: .zkapi; case .tempo: .tempo; case .venice: .venice } }
            self.routeAllowed = routeAllowed; self.localModels = localModels; self.decisionServerURL = decisionServerURL; self.nearModels = nearModels
            self.localComplete = localComplete ?? { _ in throw Failure(503, "local_unavailable", "Local inference is not configured for Connected Apps.") }
            self.localStream = localStream
            self.localEmbeddings = localEmbeddings ?? { _ in throw Failure(503, "local_embeddings_unavailable", "No local embedding model or server is configured.") }
            self.nearComplete = nearComplete ?? { _ in throw Failure(503, "near_unavailable", "NEAR AI is not set up for Connected Apps.") }
            self.nearCompleteVerified = nearCompleteVerified
            self.nearStream = nearStream
            self.veniceModels = veniceModels ?? { throw Failure(503, "venice_unavailable", "Venice AI is not configured for Connected Apps.") }
            self.veniceComplete = veniceComplete ?? { _, _ in throw Failure(503, "venice_unavailable", "Venice AI is not configured for Connected Apps.") }
            self.veniceStream = veniceStream
            self.venicePays = venicePays; self.preferredVeniceModel = preferredVeniceModel
            self.surplusModels = surplusModels ?? { throw Failure(503, "surplus_unavailable", "Surplus Intelligence is not configured for Connected Apps.") }
            self.surplusComplete =
                surplusComplete ?? { _, _, _ in
                    throw Failure(503, "surplus_unavailable", "Surplus Intelligence is not configured for Connected Apps.")
                }
            self.surplusStream = surplusStream
            self.boundlessModels =
                boundlessModels ?? { _ in throw Failure(503, "boundless_unavailable", "Boundless on Base is unavailable.") }
            self.boundlessRequest =
                boundlessRequest ?? { _, _ in throw Failure(503, "boundless_unavailable", "Boundless on Base is unavailable.") }
            self.compatModels = compatModels ?? { r in throw Failure(503, "provider_unavailable", "\(r.providerName) is not configured for Connected Apps.") }
            self.compatComplete = compatComplete ?? { r, _, _ in throw Failure(503, "provider_unavailable", "\(r.providerName) is not configured for Connected Apps.") }
            self.phalaModels = phalaModels ?? { throw Failure(503, "phala_unavailable", "Phala is not set up for Connected Apps.") }
            self.phalaComplete = phalaComplete ?? { _ in throw Failure(503, "phala_unavailable", "Phala is not set up for Connected Apps.") }
            self.preferredSurplusModel = preferredSurplusModel; self.preferredModel = preferredModel; self.forcedModel = forcedModel
            self.spendLedger = spendLedger; self.spendPolicy = spendPolicy; self.requestMaxMicroUSD = requestMaxMicroUSD
            self.privacyPolicy = privacyPolicy; self.privacyPolicyForProject = privacyPolicyForProject ?? { _ in (privacyPolicy(), nil) }
            self.routeTransportDescription = routeTransportDescription ?? { switch $0 {
            case .boundlessX402: "Boundless on Base"
            case .local: "On this Mac"; case .near: "Hardware-attested NEAR enclave · \(Near.encryptionLabel)"; case .venice: "Venice AI"
            case .surplus: "Surplus Intelligence"; case .tempo: "Tor · Boundless (Tempo USDC.e)"; case .zkapi: "Tor · fresh circuit · unlinkable zkAPI"
            case .primeInference: "Direct HTTPS · Prime Inference"; case .openRouter: "Direct HTTPS · OpenRouter"; case .engy: "Direct HTTPS · Engy (SN53)"
            case .boundlessKey: "Boundless · API key"
            case .deepInfra: "Direct HTTPS · DeepInfra"
            case .akashMl: "Direct HTTPS · AkashML"
            case .malibu: "Direct HTTPS · Malibu"
            case .antseed: "Local P2P Buyer (127.0.0.1:8377) · Antseed"
            case .chutes: "Standard HTTPS · Chutes (SN64)"
            case .orbioIncognito: "Attested E2EE · Orbio Incognito"; case .orbioGateway: "Standard HTTPS · Orbio Gateway"
            case .openGradientPrivate: "Confidential OHTTP · OpenGradient TEE"; case .openGradientVerified: "Pinned TLS + Base $OPG x402 · OpenGradient TEE"
            case .phala: "Hardware-checked Phala gateway"
            case .pearl: "HTTPS · Pearl Inference"
            case .blackthorn: "Local GPU-CC sealing bridge (127.0.0.1:8000) · Arcium Blackthorn"
            case .gray: "HTTPS · MegaETH Gray.ai (Intel TDX gateway)"
            } }
            self.boundlessAttribution = boundlessAttribution; self.neuralDetector = neuralDetector
            self.autoFailoverRoutes = autoFailoverRoutes
            self.waterfallPolicy = waterfallPolicy
            self.onRailOutcome = onRailOutcome
            self.contextProvider = contextProvider
            self.remoteMCPPolicy = remoteMCPPolicy ?? { ("", "privateCloud", false) }
            self.taskmarketDataDir = taskmarketDataDir
            self.paranoidPolicy = paranoidPolicy
        }
    }

    public struct ConnectionCheck: Equatable, Sendable {
        public let ok: Bool, summary: String, modelCount: Int, latencyMs: Int?
        public init(ok: Bool, summary: String, modelCount: Int = 0, latencyMs: Int? = nil) { self.ok = ok; self.summary = summary; self.modelCount = modelCount; self.latencyMs = latencyMs }
    }

    public private(set) var state = State.closed; public private(set) var apps: [AgentApp] = []; public private(set) var problem: String?
    public private(set) var requests: [AgentRequest] = []; public private(set) var spendSnapshot: SpendSnapshot = .empty; public private(set) var isPaused = false
    public static let latest = 20; public let permissionCenter: PermissionCenter
    @ObservationIgnored package var endBoundlessSession: ((UUID?) -> Void)?

    private enum Access { case unread, loading(Task<Void, Never>), read(SymmetricKey?), failed }
    private enum Side { case mac, guest }
    private enum Routing { case preparing, dropped, sending, unread, answered }
    private enum Routed: Sendable { case answer(HTTPResponse), stopped(AgentRequest.ID, Failure), ready(Ready), sent(AgentRequest.ID, Result<HTTPResponse, Failure>), streamed(AgentRequest.ID, Failure?), ended }
    internal struct ModelPricing: Sendable, Equatable { let protocolCapMicroUSD: UInt64?, inputPerMillionUSD, outputPerMillionUSD: Double? }
    private struct SessionKey: Hashable, Sendable { let app: UUID; let session: String? }
    private struct Ready: Sendable {
        enum Way: Sendable {
            case payer, wallet(DepositStore), local, near, venice(VeniceChat.Pays), surplus, boundlessX402, phala, compat(MacRoute)
            var route: MacRoute {
                switch self {
                case .payer: .zkapi
                case .wallet: .tempo
                case .local: .local
                case .near: .near
                case .venice: .venice
                case .surplus: .surplus
                case .boundlessX402: .boundlessX402
                case .phala: .phala
                case .compat(let r): r
                }
            }
        }
        enum WireFormat: Sendable { case chatCompletions, legacyCompletions(model: String), anthropic(model: String), responses(model: String) }
        let app: UUID, sessionKey: SessionKey, affinityKey: SessionKey, listed: AgentRequest.ID
        let body: Data, identity: String, streaming: Bool, wire: WireFormat
        let reservationID, permissionHoldID: UUID?, estimatedMaxMicroUSD: UInt64, pricing: ModelPricing?, restoreMap: RedactionMap?, degradedPrivacyReason: String?, way: Way
        let declaredTools: [String], scanSecretsOnHeal: Bool, strictProjectAgent: Bool
        let taskID, appName: String?
        let tempoAllowanceID: UUID?
        let boundlessRequest: BoundlessRequest?
        let economyDecision, economyReason: String?
        let gatewayPolicy: DoorGatewayPolicy
        let turnKind: String
        let effectiveEffort: String?
        let keptLeanTools: [String]?
        let prefixHitTokens: Int
        let offloadReason: String?
        let effectiveModel: String
    }
    private enum RequestWire: Sendable { case chatCompletions, legacyCompletions, anthropic, responses }

    private var opened: UInt16?; private var serving: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var access = Access.unread; @ObservationIgnored private var listener: NWListener?; @ObservationIgnored private var openWaiters: [CheckedContinuation<Void, Never>] = []
    @ObservationIgnored private var openingTask: Task<Void, Never>?; @ObservationIgnored private var openingPort: UInt16?; @ObservationIgnored private var openGeneration: UInt64 = 0
    @ObservationIgnored private let file: URL; @ObservationIgnored private let walletFolder: URL; @ObservationIgnored private let parts: Parts; @ObservationIgnored private let chosen: () -> UInt16; @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "door")
    @ObservationIgnored private var preparingCancels: [UUID: (app: UUID, isMacUserApp: Bool, cancel: (Bool) -> Void, blockCloud: () -> Void)] = [:]
    @ObservationIgnored private var memories: [SessionKey: Memory] = [:]; @ObservationIgnored private var memorySessionOrder: [SessionKey] = []
    @ObservationIgnored private var redactionMaps: [SessionKey: RedactionMap] = [:]
    @ObservationIgnored private var redactionSessionOrder: [SessionKey] = []
    @ObservationIgnored private var probeFingerprints: Set<Data> = []
    @ObservationIgnored private var internalAgentFingerprints: [Data] = []
    @ObservationIgnored private var boundlessAgents: [UUID: BoundlessAgent] = [:]
    @ObservationIgnored private var memoryTurns: [SessionKey: Task<Void, Never>] = [:]; @ObservationIgnored private var appFlush: Task<Void, Never>?; @ObservationIgnored private var modelsCache: [MacRoute: (data: Data, at: Date)] = [:]
    @ObservationIgnored private var boxes: [UUID: (pass: String, fingerprint: Data, route: MacRoute)] = [:]
    @ObservationIgnored private var activePowerActivity: NSObjectProtocol?
    @ObservationIgnored private var lastWaterfallEpoch: Int = 0
    @ObservationIgnored private var tierCursors: [Int: UInt64] = [:]
    @ObservationIgnored private var tierSwrr: [Int: [MacRoute: Int]] = [:]
    @ObservationIgnored private var sessionAffinity: [SessionKey: (route: MacRoute, lastUsedAt: Date, epoch: Int)] = [:]
    @ObservationIgnored private var sessionAffinityOrder: [SessionKey] = []
    @ObservationIgnored private var routeCooldowns: [MacRoute: (until: Date, strikes: Int)] = [:]
    @ObservationIgnored private var activeLocalQueueTokens: Int = 0
    @ObservationIgnored private var activeLocalElephants: Int = 0

    private static let probeAppID = UUID(uuidString: "00000000-0000-0000-0000-000000000001")!
    private static let internalAgentAppID = UUID(uuidString: "00000000-0000-0000-0000-000000000002")!
    private static let modelsCacheTTL: TimeInterval = 60
    private static let maxSessionScopes = 64
    private static let cloudSwitchedOff = Failure(403, "private_cloud_off", "Private cloud was switched off for this app before sending. Try the request again.")
    private nonisolated static let unreadable = Failure(502, "invalid_upstream_response", "The provider's answer did not read.")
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
    /// Active Context API grants that can actually be exercised right now (Door unpaused and owning app unpaused).
    public var liveActiveGrants: [PermissionGrant] {
        guard !isPaused else { return [] }
        let activeAppIDs = Set(apps.filter { !$0.policy.isPaused }.map(\.id))
        return permissionCenter.activeGrants.filter { activeAppIDs.contains($0.appID) }
    }

    /// Registers an ephemeral in-memory bearer token usable exclusively for
    /// local `POST /v1/responses` calls with `X-Cloak-Agent-Policy: project_agent`.
    public func registerInternalProjectAgentToken() -> String {
        let token = "cloak-agent-\(UUID().uuidString.replacingOccurrences(of: "-", with: ""))"
        let fp = Pass.fingerprint(Substring(token))
        internalAgentFingerprints.append(fp)
        if internalAgentFingerprints.count > 8 {
            internalAgentFingerprints.removeFirst(internalAgentFingerprints.count - 8)
        }
        return token
    }

    package func beginBoundlessAgent(
        project: Bool, model: String, route: MacRoute,
        current: @escaping @MainActor () -> Bool,
        review: @escaping @MainActor (Data, UInt64) async -> BoundlessAgentDecision
    ) -> AgentPass? {
        guard state == .open, !isPaused, current(), route.isPinnedBoundless || route == .tempo,
              !model.isEmpty, parts.routeAllowed(route) == nil else { return nil }
        let pass = AgentPass(id: UUID(), token: Pass.make())
        var policy = AgentAppPolicy.default
        policy.route = route
        policy.modelOverride = model
        let app = AgentApp(id: pass.id, name: project ? "Nanocode" : "Cloud Agent", added: .now,
                           fingerprint: Pass.fingerprint(pass.token), policy: policy)
        boundlessAgents[pass.id] = BoundlessAgent(app: app, project: project, current: current, review: review)
        return pass
    }

    package func isBoundlessScopeActive(_ appID: UUID) -> Bool {
        if let agent = boundlessAgents[appID] { return agent.current() }
        return apps.contains { $0.id == appID }
    }

    package func endBoundlessAgent(_ id: UUID) {
        guard boundlessAgents.removeValue(forKey: id) != nil else { return }
        endBoundlessSession?(id)
        for entry in preparingCancels.values where entry.app == id { entry.cancel(false) }
        memories = memories.filter { $0.key.app != id }
        memoryTurns = memoryTurns.filter { $0.key.app != id }
        memorySessionOrder.removeAll { $0.app == id }
        redactionMaps = redactionMaps.filter { $0.key.app != id }
        redactionSessionOrder.removeAll { $0.app == id }
    }

    public func setPaused(_ paused: Bool) {
        guard isPaused != paused else { return }; isPaused = paused
        if paused {
            for id in Array(boundlessAgents.keys) { endBoundlessAgent(id) }
            endBoundlessSession?(nil)
            sessionAffinity.removeAll()
            sessionAffinityOrder.removeAll()
            let pending = preparingCancels.filter { $0.value.isMacUserApp }; pending.keys.forEach { preparingCancels.removeValue(forKey: $0) }; pending.values.forEach { $0.cancel(false) }
            logger.notice("connected apps paused; cancelled \(pending.count, privacy: .public) queued request(s)")
        } else { logger.notice("connected apps resumed") }
    }

    public func invalidateModelsCache(route: MacRoute? = nil) {
        if let route {
            modelsCache.removeValue(forKey: route)
        } else {
            modelsCache.removeAll()
        }
    }

    public func activeRouteCooldowns() -> [MacRoute: Date] {
        let now = Date.now
        var live: [MacRoute: Date] = [:]
        for (route, info) in routeCooldowns where info.until > now {
            live[route] = info.until
        }
        return live
    }

    public func clearRouteCooldowns() {
        routeCooldowns.removeAll()
        modelsCache.removeAll()
    }

    public func effectiveRoute(for app: AgentApp) -> MacRoute { app.policy.localOnly ? .local : (app.policy.route ?? parts.macRoute()) }
    public func configuredCloudRoute(for app: AgentApp) -> MacRoute? {
        if app.policy.route == nil {
            let wp = parts.waterfallPolicy()
            if let first = wp.tiers.flatMap({ $0 }).first(where: {
                $0.isCloud && !wp.disabled.contains($0) && parts.routeAllowed($0) == nil
            }) {
                return first
            }
        }
        return configuredRoutes(primary: app.policy.route ?? parts.macRoute(), policy: app.policy).first {
            $0.isCloud && parts.routeAllowed($0) == nil
        }
    }

    @discardableResult
    public func updateAppPolicy(_ id: UUID, _ mutate: (inout AgentAppPolicy) -> Void) -> Bool {
        guard case .read(let key?) = access, let index = apps.firstIndex(where: { $0.id == id }) else { return false }
        var updated = apps, policy = updated[index].policy; let previous = policy; mutate(&policy)
        if let m = policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) { policy.modelOverride = m.isEmpty ? nil : m }
        var seen: Set<MacRoute> = []
        policy.allowedAlternatives = policy.allowedAlternatives.filter {
            (policy.route?.allowsBackup($0) ?? (!$0.isPinnedBoundless)) && seen.insert($0).inserted
        }
        updated[index].policy = policy; guard keep(updated, key: key) else { return false }
        if policy.localOnly != previous.localOnly || policy.isPaused != previous.isPaused || policy.route != previous.route {
            clearSessionAffinity(for: id)
        }
        if policy.localOnly && !previous.localOnly || previous.route == .boundlessX402 && policy != previous {
            endBoundlessSession?(id)
            for p in preparingCancels.values where p.isMacUserApp && p.app == id { p.blockCloud() }
        }
        if !previous.isPaused && policy.isPaused {
            let keys = preparingCancels.compactMap { $0.value.isMacUserApp && $0.value.app == id ? $0.key : nil }
            keys.forEach { preparingCancels.removeValue(forKey: $0)?.cancel(false) }
            logger.notice("paused app \(updated[index].name, privacy: .public); cancelled \(keys.count, privacy: .public) queued request(s)")
        }
        return true
    }

    @discardableResult public func setAppPaused(_ id: UUID, paused: Bool) -> Bool { updateAppPolicy(id) { $0.isPaused = paused } }
    public func recordBoundlessPayment(_ id: UUID, usage: CloudUsageReceipt?) {
        note(id) { request in
            request.chargedMicroUSD = usage?.computeValueMicroUSD
            request.spendStatus = usage == nil ? .released : usage?.status == .settled ? .settled : .ambiguous
            request.sentReceipt?.usage = usage
            request.sentReceipt?.spending = CloudSpendingSummary(
                method: usage?.railLabel ?? MacRoute.boundlessX402.title,
                detail: usage?.note ?? "No payment sent."
            )
        }
    }

    public func stopBoundlessRequest(_ id: UUID) { preparingCancels[id]?.cancel(false) }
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

    public func add(_ name: String, policy: AgentAppPolicy = .default) async -> String? {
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
        let app = AgentApp(id: UUID(), name: name, added: .now, fingerprint: Pass.fingerprint(pass), policy: policy)
        return keep(apps + [app], key: key) ? pass : nil
    }

    public func remove(_ id: UUID) {
        guard case .read(let key?) = access, keep(apps.filter { $0.id != id }, key: key) else { return }
        endBoundlessSession?(id)
        for p in preparingCancels.values where p.isMacUserApp && p.app == id { p.blockCloud() }
        memories = memories.filter { $0.key.app != id }; memorySessionOrder.removeAll { $0.app == id }
        redactionMaps = redactionMaps.filter { $0.key.app != id }; redactionSessionOrder.removeAll { $0.app == id }
        sessionAffinity = sessionAffinity.filter { $0.key.app != id }
        sessionAffinityOrder.removeAll { $0.app == id }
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
        endBoundlessSession?(nil)
        openGeneration &+= 1; openingTask?.cancel(); openingTask = nil; openingPort = nil
        listener?.cancel(); listener = nil; if state == .open { logger.info("door closed") }
        state = .closed; opened = nil; resumeOpenWaiters()
        let pending = Array(preparingCancels.values); preparingCancels.removeAll(); pending.forEach { $0.cancel(true) }
        let active = Array(serving.values); active.forEach { $0.cancel() }; for t in active { await t.value }
        if let token = activePowerActivity {
            activePowerActivity = nil
            ProcessInfo.processInfo.endActivity(token)
        }
        for c in boxes.keys {
            memories = memories.filter { $0.key.app != c }; memorySessionOrder.removeAll { $0.app == c }
            memoryTurns = memoryTurns.filter { $0.key.app != c }
        }
        redactionMaps = [:]
        redactionSessionOrder = []
        sessionAffinity = [:]
        sessionAffinityOrder = []
        tierCursors = [:]
        tierSwrr = [:]
        routeCooldowns = [:]
        activeLocalQueueTokens = 0
        activeLocalElephants = 0
        CloakFFI.clearAdaptiveSessions()
        probeFingerprints.removeAll()
        internalAgentFingerprints.removeAll()
        boundlessAgents.removeAll()
        boxes = [:]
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

    private static func requestsProjectAgentPolicy(headers: [String: String]) -> Bool {
        headers["x-cloak-agent-policy"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "project_agent"
    }

    private static func requestsLocalOnly(headers: [String: String], model: String) -> Bool {
        let hdr = headers["x-cloak-route"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "local"
        let lower = model.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return hdr
            || lower == "cloak-local-only"
            || lower == "cloak/cloak-local-only"
            || lower == "cloak-local"
            || lower == "cloak/cloak-local"
    }

    private static func requestsEconomyAuto(headers: [String: String], model: String) -> Bool {
        let hdr = headers["x-cloak-route"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let lower = model.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return hdr == "economy" || hdr == "auto-economy" || lower == "cloak-auto-economy" || lower == "cloak/cloak-auto-economy" || lower == "auto-economy"
    }

    static func isVirtualModelAlias(_ model: String) -> Bool {
        let lower = model.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return lower == "cloak-auto-economy"
            || lower == "cloak/cloak-auto-economy"
            || lower == "auto-economy"
            || lower == "cloak-local-only"
            || lower == "cloak/cloak-local-only"
            || lower == "cloak-local"
            || lower == "cloak/cloak-local"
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
        let route: MacRoute = switch payment {
        case .zkapi: .zkapi
        case .tempo: .tempo
        case .venice: .venice
        }
        return pass(for: conversation, route: route)
    }
    public func pass(for conversation: UUID, route: MacRoute) -> String? {
        guard state == .open, !route.isPinnedBoundless else { return nil }
        if let b = boxes[conversation] { return b.route == route ? b.pass : nil }
        let p = Pass.make()
        boxes[conversation] = (p, Pass.fingerprint(p), route)
        return p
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
        let session = URLSession.cloakEphemeralNoRedirect(bypassProxies: true); defer { session.invalidateAndCancel() }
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

    /// Probes the actual configured route and security policy for a specific Connected App (zero spend).
    public func verifyAppRoute(_ appID: UUID) async -> ConnectionCheck {
        guard state == .open else {
            return ConnectionCheck(ok: false, summary: "Cloak Incognito is closed. Start Cloak to open 127.0.0.1:\(port).")
        }
        guard !isPaused else {
            return ConnectionCheck(ok: false, summary: "All Connected Apps are paused.")
        }
        guard let app = apps.first(where: { $0.id == appID }) else {
            return ConnectionCheck(ok: false, summary: "This app is no longer registered in Cloak.")
        }
        guard !app.policy.isPaused else {
            return ConnectionCheck(ok: false, summary: "Paused · requests blocked")
        }
        let started = ContinuousClock.now
        let primary = effectiveRoute(for: app)
        do {
            let resolved = try await resolveRouteAndModels(primary: primary, for: app.id, from: .mac)
            let elapsed = started.duration(to: .now)
            let ms = max(1, Int(elapsed.components.seconds * 1000 + elapsed.components.attoseconds / 1_000_000_000_000_000))
            let count = resolved.ordered.count
            return ConnectionCheck(
                ok: true,
                summary: "Connected on \(resolved.route.providerName) · \(count) \(count == 1 ? "model" : "models") ready",
                modelCount: count,
                latencyMs: ms
            )
        } catch {
            let elapsed = started.duration(to: .now)
            let ms = max(1, Int(elapsed.components.seconds * 1000 + elapsed.components.attoseconds / 1_000_000_000_000_000))
            return ConnectionCheck(ok: false, summary: error.message, latencyMs: ms)
        }
    }

    private func updatePowerActivity() {
        if !serving.isEmpty {
            if activePowerActivity == nil {
                activePowerActivity = ProcessInfo.processInfo.beginActivity(
                    options: [.userInitiated, .suddenTerminationDisabled, .automaticTerminationDisabled],
                    reason: "Cloak Incognito serving active inference requests"
                )
            }
        } else if let token = activePowerActivity {
            activePowerActivity = nil
            ProcessInfo.processInfo.endActivity(token)
        }
    }

    private func accept(_ connection: some Link, from side: Side) {
        let id = UUID()
        serving[id] = Task {
            defer {
                serving[id] = nil
                updatePowerActivity()
            }
            await serve(connection, from: side)
        }
        updatePowerActivity()
    }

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
            let isInternalApp = app == Self.probeAppID || app == Self.internalAgentAppID
            let agent = boundlessAgents[app]
            if !isInternalApp {
                preparingCancels[preparingID] = (
                    app: app,
                    isMacUserApp: side == .mac,
                    cancel: { closing in
                        if closing { stoppedWhilePreparing = true } else { pausedWhilePreparing = true }
                        routeTask.cancel()
                        connection.cancel()
                    },
                    blockCloud: { cloudBlockedWhilePreparing = true }
                )
            }
            group.addTask {
                await withTaskCancellationHandler { await routeTask.value } onCancel: { routeTask.cancel() }
            }
            var stage = Routing.preparing, activeSendTask: Task<Routed, Never>?, activeRoute = route,
                activeSessionKey = SessionKey(app: app, session: nil), activeAffinityKey = SessionKey(app: app, session: nil)
            while let routed = await group.next() {
                switch routed {
                case .ended:
                    preparingCancels.removeValue(forKey: preparingID)
                    switch stage {
                    case .preparing: stage = .dropped; routeTask.cancel(); group.cancelAll()
                    case .sending:
                        if activeRoute == .boundlessX402 || agent != nil {
                            stage = .unread
                            activeSendTask?.cancel()
                        } else if activeRoute == .local {
                            stage = .dropped
                            activeSendTask?.cancel()
                            group.cancelAll()
                        } else { stage = .unread }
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
                    let isInternal = app == Self.probeAppID || app == Self.internalAgentAppID
                    let appPaused = side == .mac
                        && !isInternal
                        && (apps.first(where: { $0.id == app })?.policy.isPaused == true)
                    let refusal: Failure? = if stoppedWhilePreparing || state != .open || Task.isCancelled {
                        Failure.stopped
                    } else if let agent, boundlessAgents[app] == nil || !agent.current() || isPaused {
                        Failure.stopped
                    } else if side == .mac && !isInternal && (isPaused || appPaused || pausedWhilePreparing) {
                        appPaused && !isPaused ? Failure(503, "app_paused", "This app is paused in Cloak. Resume it in Connected Apps to send new requests.") : Failure(503, "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to send new requests.")
                    } else if let r = parts.routeAllowed(ready.way.route) { Failure(403, "security_profile_blocked", r) }
                    else if cloudBlockedWhilePreparing, ready.way.route.isCloud { Self.cloudSwitchedOff } else { nil }
                    if let refusal { await releaseBeforeSend(ready, endStage: .stopped(refusal.message), clearReceipt: true); await finish(refusal.response(anthropic: isAnthropic), at: &stage); continue }
                    guard stage == .preparing else { await releaseBeforeSend(ready, endStage: .left(paid: false), clearReceipt: false); continue }
                    stage = .sending
                    activeRoute = ready.way.route
                    activeSessionKey = ready.sessionKey
                    activeAffinityKey = ready.affinityKey
                    note(ready.listed) { $0.stage = .sending }
                    let sendTask: Task<Routed, Never>
                    if let boundless = ready.boundlessRequest {
                        sendTask = Task {
                            defer { self.preparingCancels.removeValue(forKey: ready.listed) }
                            return await self.sendBoundless(ready, request: boundless, on: connection)
                        }
                        preparingCancels[ready.listed] = (
                            app: app, isMacUserApp: true,
                            cancel: { closing in
                                sendTask.cancel()
                                if closing { connection.cancel() }
                            },
                            blockCloud: { sendTask.cancel() }
                        )
                    } else if case .local = ready.way, ready.streaming {
                        sendTask = Task { await self.sendLocalStream(ready, on: connection, since: started) }
                    } else if case .surplus = ready.way, ready.streaming, case .chatCompletions = ready.wire,
                        let streamFn = parts.surplusStream
                    {
                        sendTask = Task { await self.sendSurplusStream(ready, via: streamFn, on: connection, since: started) }
                    } else if case .venice = ready.way, ready.streaming, case .chatCompletions = ready.wire,
                              let veniceStreamFn = parts.veniceStream {
                        sendTask = Task { await self.sendVeniceStream(ready, via: veniceStreamFn, on: connection, since: started) }
                    } else if case .near = ready.way, ready.streaming, case .chatCompletions = ready.wire, let nearStreamFn = parts.nearStream {
                        sendTask = Task { await self.sendNearStream(ready, via: nearStreamFn, on: connection, since: started) }
                    } else {
                        sendTask = Task { await self.send(ready) }
                    }
                    activeSendTask = sendTask
                    group.addTask {
                        await withTaskCancellationHandler { await sendTask.value } onCancel: { sendTask.cancel() }
                    }
                case .sent(let listed, .success(let res)):
                    activeSendTask = nil
                    recordRouteSuccess(activeRoute)
                    note(listed) { $0.end(stage == .unread ? .left(paid: true) : (stage == .dropped ? .left(paid: false) : .answered)) }
                    await finish(res, at: &stage)
                case .sent(let listed, .failure(let f)):
                    activeSendTask = nil
                    handleRouteSendFailure(activeRoute, failure: f, sessionKey: activeSessionKey, affinityKey: activeAffinityKey)
                    note(listed) { $0.end(stage == .dropped ? .left(paid: false) : .stopped(f.message)) }
                    await finish(f.response(anthropic: isAnthropic), at: &stage)
                case .streamed(let listed, let failure):
                    activeSendTask = nil
                    if let f = failure {
                        handleRouteSendFailure(activeRoute, failure: f, sessionKey: activeSessionKey, affinityKey: activeAffinityKey)
                        note(listed) { $0.end(stage == .dropped ? .left(paid: false) : .stopped(f.message)) }
                    } else {
                        recordRouteSuccess(activeRoute)
                        note(listed) { $0.end(stage == .unread ? .left(paid: true) : (stage == .dropped ? .left(paid: false) : .answered)) }
                    }
                    stage = .answered
                    connection.cancel()
                }
            }
        }
    }

    private func releaseBeforeSend(_ ready: Ready, endStage: AgentRequest.Stage, clearReceipt: Bool) async {
        reconcileTempoAllowance(ready, charged: 0)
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
        if let agent = boundlessAgents.values.first(where: { Pass.same($0.app.fingerprint, presented) }) {
            guard !isPaused, agent.current(), request.method == "POST", let route = agent.app.policy.route else { throw .pass }
            if agent.project {
                guard side == .mac, request.target == "/v1/responses",
                      Self.requestsProjectAgentPolicy(headers: request.headers),
                      request.headers["x-cloak-route"] == route.rawValue else { throw .pass }
            } else {
                guard side == .guest, request.target == "/v1/chat/completions" else { throw .pass }
            }
            return (agent.app.id, route)
        }
        if case .guest = side {
            var found: (UUID, MacRoute)?
            for (c, b) in boxes where Pass.same(b.fingerprint, presented) {
                found = (c, b.route)
            }
            guard let found else { throw .pass }; return found
        }
        if probeFingerprints.contains(where: { Pass.same($0, presented) }) {
            guard request.method == "GET", request.path == "/v1/models" else { throw .pass }
            return (Self.probeAppID, parts.macRoute())
        }
        if internalAgentFingerprints.contains(where: { Pass.same($0, presented) }) {
            guard request.method == "POST",
                  request.path == "/v1/responses",
                  Self.requestsProjectAgentPolicy(headers: request.headers)
            else { throw .pass }
            return (Self.internalAgentAppID, .local)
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
        guard side == .mac,
              app != Self.probeAppID,
              app != Self.internalAgentAppID,
              let rec = apps.first(where: { $0.id == app })
        else { return [primary] }
        return rec.policy.localOnly ? [.local] : configuredRoutes(primary: primary, policy: rec.policy)
    }
    private func configuredRoutes(primary: MacRoute, policy: AgentAppPolicy) -> [MacRoute] {
        // Strict hardware-attested/encrypted routes and Pearl (hard prepaid credit + residency lock) must fail closed.
        if primary.requiresStrictPrivacyBoundary || primary == .pearl || primary.isPinnedBoundless { return [primary] }
        var seen: Set<MacRoute> = [primary], list = [primary]
        for alt in policy.allowedAlternatives where primary.allowsBackup(alt) && seen.insert(alt).inserted { list.append(alt) }
        if primary.isCloud {
            for a in parts.autoFailoverRoutes(primary) where a.isCloud && primary.allowsBackup(a) && seen.insert(a).inserted {
                list.append(a)
            }
        }
        return list
    }

    private func clearSessionAffinity(for appID: UUID) {
        sessionAffinity = sessionAffinity.filter { $0.key.app != appID }
        sessionAffinityOrder.removeAll { $0.app == appID }
    }

    private func evictSessionAffinity(_ key: SessionKey) {
        sessionAffinity.removeValue(forKey: key)
        sessionAffinityOrder.removeAll { $0 == key }
    }

    private func syncWaterfallEpoch(_ policy: WaterfallPolicy) {
        if lastWaterfallEpoch != policy.configEpoch {
            lastWaterfallEpoch = policy.configEpoch
            tierCursors.removeAll()
            tierSwrr.removeAll()
            sessionAffinity.removeAll()
            sessionAffinityOrder.removeAll()
        } else if !policy.affinityEnabled && !sessionAffinity.isEmpty {
            sessionAffinity.removeAll()
            sessionAffinityOrder.removeAll()
        }
    }

    private func recordRouteSuccess(_ route: MacRoute) {
        guard route.isCloud else { return }
        routeCooldowns.removeValue(forKey: route)
    }

    private func handleRouteSendFailure(
        _ route: MacRoute,
        failure f: Failure,
        sessionKey: SessionKey,
        affinityKey: SessionKey
    ) {
        let transportCodes = [
            "tor_down", "tor_exit_blocked", "failed", "timed_out",
            "surplus_torExitBlocked", "surplus_unreachable",
        ]
        if transportCodes.contains(f.code) {
            memories[sessionKey]?.rotateIdentity()
        }
        guard route.isCloud else { return }
        let shouldCool = [402, 429, 500, 502, 503, 504].contains(f.status) || transportCodes.contains(f.code)
        guard shouldCool else { return }
        evictSessionAffinity(affinityKey)
        modelsCache.removeValue(forKey: route)
        let prevStrikes = routeCooldowns[route]?.strikes ?? 0
        let strikes = min(prevStrikes + 1, 5)
        let seconds: TimeInterval = switch strikes {
        case 1: 15
        case 2: 60
        default: 180
        }
        routeCooldowns[route] = (Date.now.addingTimeInterval(seconds), strikes)
    }

    private func recordSessionAffinity(_ key: SessionKey, route: MacRoute, epoch: Int) {
        sessionAffinity[key] = (route, Date.now, epoch)
        sessionAffinityOrder.removeAll { $0 == key }
        sessionAffinityOrder.append(key)
        while sessionAffinityOrder.count > Self.maxSessionScopes {
            sessionAffinity.removeValue(forKey: sessionAffinityOrder.removeFirst())
        }
    }

    private func pinnedRouteForTier(
        _ healthy: [MacRoute],
        affinityKey: SessionKey?,
        policy: WaterfallPolicy,
        now: Date
    ) -> MacRoute? {
        guard policy.affinityEnabled,
              policy.strategy != .fillFirst,
              let key = affinityKey,
              let entry = sessionAffinity[key],
              entry.epoch == policy.configEpoch,
              now.timeIntervalSince(entry.lastUsedAt) < policy.affinityTTLSeconds,
              healthy.contains(entry.route)
        else { return nil }
        return entry.route
    }

    private func orderTierRoutes(
        _ healthy: [MacRoute],
        tierIndex: Int,
        policy: WaterfallPolicy,
        affinityKey: SessionKey?,
        allowMutateScheduler: Bool,
        now: Date
    ) -> [MacRoute] {
        guard healthy.count > 1, allowMutateScheduler, policy.strategy != .fillFirst else {
            return healthy
        }
        let rotatable = healthy.filter { $0 != .boundlessX402 && parts.routeAllowed($0) == nil }
        guard rotatable.count > 1 else { return healthy }
        let remainder = healthy.filter { !rotatable.contains($0) }
        if let pinned = pinnedRouteForTier(rotatable, affinityKey: affinityKey, policy: policy, now: now) {
            return [pinned] + rotatable.filter { $0 != pinned } + remainder
        }
        switch policy.strategy {
        case .fillFirst:
            return healthy
        case .roundRobin:
            let cursor = tierCursors[tierIndex] ?? 0
            let offset = Int(cursor % UInt64(rotatable.count))
            tierCursors[tierIndex] = cursor &+ 1
            return Array(rotatable[offset...]) + Array(rotatable[..<offset]) + remainder
        case .weightedRoundRobin:
            var state = tierSwrr[tierIndex] ?? [:]
            var totalWeight = 0
            var bestRoute = rotatable[0]
            var bestScore = Int.min
            for route in rotatable {
                let w = min(max(policy.weights[route] ?? 1, 1), 100)
                totalWeight += w
                let next = (state[route] ?? 0) + w
                state[route] = next
                if next > bestScore {
                    bestScore = next
                    bestRoute = route
                }
            }
            state[bestRoute] = (state[bestRoute] ?? 0) - totalWeight
            tierSwrr[tierIndex] = state
            let rest = rotatable.filter { $0 != bestRoute }.sorted {
                (state[$0] ?? 0) > (state[$1] ?? 0)
            }
            return [bestRoute] + rest + remainder
        }
    }

    private func buildGlobalWaterfallCandidates(
        primary: MacRoute,
        policy appPolicy: AgentAppPolicy,
        waterfall: WaterfallPolicy,
        affinityKey: SessionKey?,
        allowMutateScheduler: Bool
    ) -> [MacRoute] {
        guard !waterfall.tiers.isEmpty else {
            return configuredRoutes(primary: primary, policy: appPolicy)
        }
        if allowMutateScheduler { syncWaterfallEpoch(waterfall) }
        let now = Date.now
        var seen = Set<MacRoute>()
        var ordered: [MacRoute] = []
        var coolingFallback: [(route: MacRoute, until: Date)] = []
        var scheduledFirstHealthyTier = false
        for (tierIndex, tier) in waterfall.tiers.enumerated() {
            let eligible = tier.filter { route in
                route.isCloud
                    && !waterfall.disabled.contains(route)
                    && (route != .boundlessX402 || route == primary)
                    && seen.insert(route).inserted
            }
            guard !eligible.isEmpty else { continue }
            var healthy: [MacRoute] = []
            for route in eligible {
                if let cool = routeCooldowns[route], cool.until > now {
                    coolingFallback.append((route, cool.until))
                } else {
                    if routeCooldowns[route] != nil { routeCooldowns.removeValue(forKey: route) }
                    healthy.append(route)
                }
            }
            guard !healthy.isEmpty else { continue }
            let mutateThisTier = allowMutateScheduler && !scheduledFirstHealthyTier
            let tierOrdered = orderTierRoutes(
                healthy,
                tierIndex: tierIndex,
                policy: waterfall,
                affinityKey: affinityKey,
                allowMutateScheduler: mutateThisTier,
                now: now
            )
            if mutateThisTier && tierOrdered.count > 1 { scheduledFirstHealthyTier = true }
            ordered.append(contentsOf: tierOrdered)
        }
        if !primary.requiresStrictPrivacyBoundary && primary != .pearl && primary != .boundlessX402 {
            for alt in appPolicy.allowedAlternatives where primary.allowsBackup(alt) && seen.insert(alt).inserted {
                ordered.append(alt)
            }
            for backup in parts.autoFailoverRoutes(primary)
                where backup.isCloud && primary.allowsBackup(backup) && !waterfall.disabled.contains(backup)
                    && seen.insert(backup).inserted
            {
                ordered.append(backup)
            }
        }
        if waterfall.localFallback, seen.insert(.local).inserted {
            ordered.append(.local)
        }
        for cooled in coolingFallback.sorted(by: { $0.until < $1.until }) {
            ordered.append(cooled.route)
        }
        return ordered.isEmpty ? [primary] : ordered
    }

    private func preflightCapFailure(
        for route: MacRoute,
        app: UUID,
        appRecord: AgentApp?,
        spendPolicy: SpendPolicy,
        spendSnap: SpendSnapshot
    ) -> Failure? {
        guard route.isCloud else { return nil }
        if let grantBudget = permissionCenter.activeInferenceBudgetRemainingMicroUSD(for: app), grantBudget == 0 {
            return Failure(403, "permission_budget_exhausted", "Temporary inference spend budget reached.")
        }
        if route == .tempo, let allowance = appRecord?.policy.tempoAllowance, allowance.remaining == 0 {
            return Failure(402, "tempo_allowance_exhausted", "This app’s Boundless Tempo budget is used up.")
        }
        guard route.usesSpendLedger else { return nil }
        if spendSnap.corruption != nil {
            return Failure(503, "spend_ledger_corrupt", "Spend ledger needs recovery before cloud spend.")
        }
        if spendPolicy.enabled {
            if spendPolicy.dailyLimitMicroUSD > 0,
               spendSnap.remainingTodayMicroUSD(limit: spendPolicy.dailyLimitMicroUSD) == 0
            {
                return Failure(402, "daily_spend_limit_reached", "Daily Spend Guard limit reached for \(route.providerName).")
            }
            if let monthly = spendPolicy.monthlyLimitMicroUSD,
               monthly > 0,
               spendSnap.remainingThisMonthMicroUSD(limit: monthly) == 0
            {
                return Failure(402, "monthly_spend_limit_reached", "Monthly Spend Guard limit reached for \(route.providerName).")
            }
        }
        let appSum = spendSnap.spendSummary(for: app)
        if let appDaily = appRecord?.policy.dailyLimitMicroUSD,
           appDaily > 0,
           appSum.remainingTodayMicroUSD(limit: appDaily) == 0
        {
            return Failure(402, "app_daily_limit_reached", "Daily app limit reached for \(route.providerName).")
        }
        if let appMonthly = appRecord?.policy.monthlyLimitMicroUSD,
           appMonthly > 0,
           appSum.remainingThisMonthMicroUSD(limit: appMonthly) == 0
        {
            return Failure(402, "app_monthly_limit_reached", "Monthly app limit reached for \(route.providerName).")
        }
        return nil
    }

    private func resolveRouteAndModels(
        primary: MacRoute, for app: UUID, from side: Side, forceLocalOnly: Bool = false, preferLocalFirst: Bool = false,
        boundlessNetwork: String? = nil,
        sessionKey: SessionKey? = nil,
        allowRoundRobin: Bool = false,
        promptJSON: String? = nil,
        effectiveGatewayPolicy: DoorGatewayPolicy? = nil,
        streaming: Bool = false,
        requestedModel: String? = nil
    ) async throws(Failure) -> (route: MacRoute, modelList: Data, ordered: [String], prefixHitTokens: Int, offloadReason: String?) {
        if primary.isPinnedBoundless {
            let agent = boundlessAgents[app]
            let record = agent?.app ?? apps.first(where: { $0.id == app })
            let followsDefault = record.map { $0.policy.route == nil && parts.macRoute() == primary } ?? false
            guard (side == .mac || agent != nil), !isPaused,
                  let record, (record.policy.route == primary || followsDefault),
                  !record.policy.isPaused, !record.policy.localOnly else {
                throw Failure(
                    403,
                    "boundless_not_permitted",
                    "Enable \(primary.providerName) in Cloak’s Cloud Waterfall or this app’s Rules."
                )
            }
        }
        let appRecord = side == .mac ? apps.first(where: { $0.id == app }) : nil
        let waterfall = parts.waterfallPolicy()
        let usesGlobalWaterfall = !forceLocalOnly
            && side == .mac
            && (primary.isCloud || preferLocalFirst)
            && app != Self.probeAppID
            && app != Self.internalAgentAppID
            && appRecord != nil
            && appRecord?.policy.localOnly == false
            && appRecord?.policy.route == nil
        var candidates: [MacRoute]
        if forceLocalOnly {
            candidates = [.local]
        } else if usesGlobalWaterfall, let appRecord {
            candidates = buildGlobalWaterfallCandidates(
                primary: primary,
                policy: appRecord.policy,
                waterfall: waterfall,
                affinityKey: sessionKey,
                allowMutateScheduler: allowRoundRobin
            )
        } else {
            candidates = candidateRoutes(primary: primary, for: app, from: side)
        }
        if !forceLocalOnly && preferLocalFirst {
            candidates = [.local] + candidates.filter { $0 != .local }
        }
        let checkCaps = allowRoundRobin && candidates.count > 1 && side == .mac
        let sp = checkCaps ? parts.spendPolicy() : .disabled
        let snap = checkCaps ? await parts.spendLedger.snapshot() : .empty
        var prefixHitTokens = 0
        var offloadReason: String? = nil
        let hasPinnedAffinity = sessionKey.flatMap { sessionAffinity[$0] }.map { $0.route == candidates.first } ?? false
        let allowHybridSelect = !hasPinnedAffinity || (candidates.first == .local && waterfall.nimbusLocalOffload)
        if allowRoundRobin,
           allowHybridSelect,
           !forceLocalOnly,
           candidates.count > 1,
           let promptJSON,
           appRecord?.policy.localOnly != true
        {
            let remotePol = parts.remoteMCPPolicy()
            let usedFrac: Double? = if sp.enabled && sp.dailyLimitMicroUSD > 0 {
                Double(snap.spentTodayMicroUSD.saturatingAdd(snap.reservedMicroUSD)) / Double(sp.dailyLimitMicroUSD)
            } else {
                nil
            }
            let gwPol = effectiveGatewayPolicy ?? appRecord?.policy.gatewayPermissionOverride ?? waterfall.gatewayPolicy
            let appForced = appRecord?.policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
            let globalForced = parts.forcedModel()?.trimmingCharacters(in: .whitespacesAndNewlines)
            let rawForced = (appForced?.isEmpty == false ? appForced : nil) ?? (globalForced?.isEmpty == false ? globalForced : nil)
            let askedClean = requestedModel?.trimmingCharacters(in: .whitespacesAndNewlines)
            let askedReal = askedClean.flatMap { !$0.isEmpty && !Self.isVirtualModelAlias($0) ? $0 : nil }
            var candModels: [String: String] = [:]
            for c in candidates {
                let pref: String? = switch c {
                case .venice: parts.preferredVeniceModel()
                case .surplus: parts.preferredSurplusModel()
                case .tempo: parts.preferredModel(.tempo)
                case .zkapi: parts.preferredModel(.zkapi)
                default: nil
                }
                let cachedFirst = modelsCache[c].flatMap { Self.orderedIDs($0.data)?.first }
                if let m = (c == .local ? nil : rawForced) ?? askedReal ?? pref ?? cachedFirst, !m.isEmpty {
                    candModels[c.rustWireName] = m
                }
            }
            if let sel = try? CloakFFI.selectHybridRoute(
                candidates: candidates.map(\.rustWireName),
                promptJSON: promptJSON,
                appID: app.uuidString,
                activeProfile: remotePol.securityProfile,
                offlineSessionEnforced: remotePol.offlineEnforced,
                appLocalOnly: appRecord?.policy.localOnly ?? false,
                streaming: streaming,
                gatewayPolicy: gwPol.rawValue,
                budgetAlphaPct: UInt8(clamping: waterfall.routingBudgetAlphaPct),
                dailyUsedFraction: usedFrac,
                localQueueTokens: activeLocalQueueTokens,
                activeLocalElephants: activeLocalElephants,
                nimbusEnabled: waterfall.nimbusLocalOffload,
                model: askedReal ?? askedClean,
                candidateModels: candModels.isEmpty ? nil : candModels
            ) {
                prefixHitTokens = sel.estimatedCachedTokens
                offloadReason = sel.offloadReason
                if let winName = sel.winnerRoute,
                   let winRoute = MacRoute(rustWireName: winName),
                   candidates.contains(winRoute),
                   candidates.first != winRoute,
                   (candidates.first != .local || sel.offloadReason != nil)
                {
                    candidates = [winRoute] + candidates.filter { $0 != winRoute }
                }
            }
        }
        var firstRefusal: String?, firstFailure: Failure?
        for c in candidates {
            if c.isCloud, side == .mac, apps.first(where: { $0.id == app })?.policy.localOnly == true { continue }
            if let r = parts.routeAllowed(c) { firstRefusal = firstRefusal ?? r; continue }
            if checkCaps, let capFail = preflightCapFailure(for: c, app: app, appRecord: appRecord, spendPolicy: sp, spendSnap: snap) {
                firstFailure = firstFailure ?? capFail
                continue
            }
            do throws(Failure) {
                let list = try await models(route: c, boundlessNetwork: boundlessNetwork)
                if c.isCloud, side == .mac, apps.first(where: { $0.id == app })?.policy.localOnly == true { throw Self.cloudSwitchedOff }
                guard let ordered = Self.orderedIDs(list) else { throw Self.unreadable }
                if ordered.isEmpty, c.isPinnedBoundless || c != candidates.last {
                    firstFailure =
                        firstFailure ?? Failure(503, "\(c.rawValue)_unavailable", "\(c.providerName) lists no models right now.")
                    continue
                }
                if allowRoundRobin,
                   waterfall.affinityEnabled,
                   waterfall.strategy != .fillFirst,
                   let sk = sessionKey,
                   c.isCloud,
                   c != .boundlessX402
                {
                    recordSessionAffinity(sk, route: c, epoch: waterfall.configEpoch)
                }
                return (c, list, ordered, prefixHitTokens, offloadReason)
            } catch { firstFailure = firstFailure ?? error }
        }
        if let firstFailure { throw firstFailure }
        if let firstRefusal { throw Failure(403, "security_profile_blocked", firstRefusal) }
        throw Failure(503, "route_unavailable", "No configured route is available for this app.")
    }

    private nonisolated static func conversationRootFingerprint(from asked: Asked) -> String? {
        guard let firstUser = asked.messages.first(where: \.isUser) ?? asked.messages.first else { return nil }
        var hasher = SHA256()
        if let first = asked.messages.first, !first.isUser { hasher.update(data: first.digest) }
        hasher.update(data: firstUser.digest)
        return hasher.finalize().prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    private nonisolated static func fresh64HexIdentity() -> String {
        SymmetricKey(size: .bits256).withUnsafeBytes { $0.map { String(format: "%02x", $0) }.joined() }
    }

    private func handleParanoidStatus(_ request: HTTPRequest) -> HTTPResponse {
        let pol = parts.paranoidPolicy()
        let sp = parts.spendPolicy()
        let remaining = sp.enabled ? spendSnapshot.remainingTodayMicroUSD(limit: sp.dailyLimitMicroUSD) : nil
        let effectiveProfile = pol.offlineSessionEnforced ? "localOnly" : pol.securityProfile
        let remoteRoute = effectiveProfile == "localOnly" ? "local" : "zkapi"
        let callerRequestedRemote = request.headers["x-cloak-paranoid-remote"]?.trimmingCharacters(in: .whitespacesAndNewlines) == "1"
        do {
            let status = try CloakFFI.paranoidStatus(.init(
                paranoidEnabled: pol.enabled,
                offlineSessionEnforced: pol.offlineSessionEnforced,
                localModelReady: pol.localModelReady,
                torReady: pol.torReady,
                coverRequired: pol.coverRequired,
                zkapiReady: pol.zkapiReady,
                rewriterReady: pol.rewriterReady,
                budgetEnforceable: sp.enabled,
                pendingQuestionReview: false,
                securityProfile: effectiveProfile,
                platform: "macos",
                remoteRoute: remoteRoute,
                coverState: pol.coverState,
                installedModelLabel: pol.installedModelLabel,
                hostRamGb: pol.hostRamGb,
                remainingBudgetMicroUsd: remaining,
                callerRequestedRemote: callerRequestedRemote
            ))
            let data = try JSONEncoder().encode(status)
            return HTTPResponse(status: 200, body: data)
        } catch {
            return Failure(500, "paranoid_status_error", error.localizedDescription).response(anthropic: false)
        }
    }

    private func route(_ request: HTTPRequest, body: [UInt8], for app: UUID, route: MacRoute, from side: Side) async -> Routed {
        let path = request.path
        if path.hasPrefix("/v1/context") {
            guard side == .mac, let rec = apps.first(where: { $0.id == app }) else { return .answer(Failure.pass.response(anthropic: false)) }
            return .answer(await LocalContextAPI.handle(request, body: body, app: rec, permissionCenter: permissionCenter, snapshot: parts.contextProvider(rec.policy.projectID)))
        }
        if path == "/v1/cloak/paranoid/status" {
            guard request.method == "GET" else {
                return .answer(Failure(405, "method_not_allowed", "Method not allowed.").response(anthropic: false))
            }
            return .answer(handleParanoidStatus(request))
        }
        let isAnthropic = path.hasPrefix("/v1/messages")
        do throws(Failure) {
            if let requested = request.headers["x-cloak-route"]?.lowercased() {
                let namesBoundless = requested.split(separator: ",").contains {
                    MacRoute(rawValue: $0.trimmingCharacters(in: .whitespaces))?.isPinnedBoundless == true
                }
                if route.isPinnedBoundless ? requested != route.rawValue : namesBoundless {
                    throw Failure(403, "boundless_route_mismatch", "Select the requested route in this app’s rules.")
                }
            }
            if request.headers["x-cloak-boundless-network"] != nil, route != .boundlessX402 {
                throw Failure(403, "boundless_route_mismatch", "Select Boundless on Base in this app’s rules.")
            }
            if route == .boundlessX402 {
                guard (request.method == "GET" && request.target == "/v1/models")
                    || (request.method == "POST" && request.target == "/v1/chat/completions")
                    || (boundlessAgents[app]?.project == true && request.target == "/v1/responses") else {
                    throw Failure(
                        422, "capability_unsupported",
                        "Boundless on Base supports /v1/models and text requests at /v1/chat/completions.")
                }
                switch request.boundlessNetwork {
                case "eip155:8453": break
                #if BOUNDLESS_PREVIEW
                case "eip155:84532": break
                #endif
                default: throw Failure(422, "boundless_network_unsupported", "Choose a Boundless network supported by this build.")
                }
            }
            if candidateRoutes(primary: route, for: app, from: side).allSatisfy({ parts.routeAllowed($0) != nil }) {
                let isCompletion = request.method == "POST" && (path == "/v1/chat/completions" || path == "/v1/completions" || path == "/v1/messages" || path == "/v1/responses")
                let peekModel = isCompletion ? ((try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any])?["model"] as? String ?? "") : ""
                let allowLocalOrEconomy = isCompletion
                    && parts.routeAllowed(.local) == nil
                    && (Self.requestsProjectAgentPolicy(headers: request.headers)
                        || Self.requestsLocalOnly(headers: request.headers, model: peekModel)
                        || Self.requestsEconomyAuto(headers: request.headers, model: peekModel))
                if !allowLocalOrEconomy {
                    throw Failure(403, "security_profile_blocked", parts.routeAllowed(route) ?? "Route is blocked by Allowed connections.")
                }
            }
            switch (request.method, path) {
            case ("GET", "/v1/models"):
                let resolved = try await resolveRouteAndModels(
                    primary: route, for: app, from: side, boundlessNetwork: request.boundlessNetwork)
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
                    let hits = try PrivacyShield.scanRequestJSONForSecretsStrict(Data(body))
                    if !hits.isEmpty { throw Failure(400, "secret_blocked", CloudRequestInspector.secretBlockedMessage(kinds: hits.map(\.kind))) }
                }
                do { return .answer(HTTPResponse(status: 200, body: try await parts.localEmbeddings(Data(body)))) }
                catch let f as Failure { throw f } catch { throw Failure(503, "local_embeddings_unavailable", error.localizedDescription) }
            case ("POST", "/v1/chat/completions"), ("POST", "/v1/completions"), ("POST", "/v1/messages"), ("POST", "/v1/responses"):
                let name: String = if side != .mac {
                    "Cloak agent"
                } else if app == Self.probeAppID {
                    "Connection test"
                } else if app == Self.internalAgentAppID {
                    "Cloak Agent"
                } else {
                    apps.first { $0.id == app }?.name ?? "Connected app"
                }
                var listed = AgentRequest(sender: side == .mac ? .app(app) : .agent, senderName: name); listed.route = route
                requests.insert(listed, at: 0); if requests.count > 200 { requests.removeLast() }; if requests.count > Self.latest { requests[Self.latest].messages = [] }
                let wire: RequestWire = switch path {
                case "/v1/messages": .anthropic
                case "/v1/responses": .responses
                case "/v1/completions": .legacyCompletions
                default: .chatCompletions
                }
                do throws(Failure) { return .ready(try await prepare(request, body: body, for: app, primaryRoute: route, from: side, wire: wire, listed: listed.id)) }
                catch { return .stopped(listed.id, error) }
            case (_, "/v1/models"), (_, "/v1/chat/completions"), (_, "/v1/completions"), (_, "/v1/messages"), (_, "/v1/messages/count_tokens"), (_, "/v1/responses"),
                 (_, "/v1/decisions"), (_, "/v1/systemone"), (_, "/v1/embeddings"):
                throw Failure(405, "method_not_allowed", "Method not allowed.")
            default:
                throw Failure(404, "not_found", "Cloak answers /v1/chat/completions, /v1/completions, /v1/responses, /v1/messages, /v1/decisions, /v1/systemone, /v1/embeddings, /v1/cloak/paranoid/status, and /v1/models only.")
            }
        } catch { return .answer(error.response(anthropic: isAnthropic)) }
    }

    private func models(route: MacRoute, boundlessNetwork: String? = nil) async throws(Failure) -> Data {
        let useCache = route != .local && route != .boundlessX402
        if useCache, let c = modelsCache[route], Date.now.timeIntervalSince(c.at) < Self.modelsCacheTTL { return c.data }
        func fetch(_ code: String, _ call: () async throws -> Data) async throws(Failure) -> Data {
            do { return try await call() } catch let f as Failure { throw f } catch { throw Failure(503, code, error.localizedDescription) }
        }
        let fresh: Data
        switch route {
        case .boundlessX402:
            do { fresh = try await parts.boundlessModels(boundlessNetwork) }
            catch let failure as Failure { throw failure }
            catch { throw Failure(503, "boundless_unavailable", "Couldn’t refresh Boundless models. Check the connection.") }
        case .zkapi: do { fresh = try await parts.queue.call("GET", "/v1/models") } catch { throw Failure(error) }
        case .tempo: do { fresh = try await Remote.models(exchange: parts.exchange) } catch { throw Failure(error) }
        case .local: fresh = try await fetch("local_unavailable", parts.localModels)
        case .near: fresh = try await fetch("near_unavailable", parts.nearModels)
        case .venice: fresh = try await fetch("venice_unavailable", parts.veniceModels)
        case .surplus: fresh = try await fetch("surplus_unavailable", parts.surplusModels)
        case .phala: fresh = try await fetch("phala_unavailable", parts.phalaModels)
        case .primeInference, .openRouter, .engy, .boundlessKey, .deepInfra, .akashMl, .malibu, .antseed, .chutes,
             .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified, .pearl, .blackthorn, .gray:
            fresh = try await fetch("provider_unavailable") { try await parts.compatModels(route) }
        }
        if useCache { modelsCache[route] = (fresh, .now) }
        return fresh
    }

    private func resolveModel(
        route: MacRoute,
        askedModel: String,
        ordered: [String],
        forced: String?,
        side: Side,
        anthropic: Bool,
        strictExactModel: Bool = false
    ) throws(Failure) -> String {
        let ids = Set(ordered)
        if strictExactModel {
            if ids.contains(askedModel) { return askedModel }
            if route.isCloud { throw Failure(404, "boundless_model_not_found", "Select an available Boundless model.") }
            throw Failure(
                404,
                "local_model_not_found",
                "Selected local model '\(askedModel)' is unavailable. Choose an installed model in Settings → Local Models."
            )
        }
        let isVirtualAlias = Self.isVirtualModelAlias(askedModel)
        switch route {
        case .boundlessX402, .boundlessKey:
            guard !isVirtualAlias, ids.contains(askedModel), forced == nil || forced == askedModel else {
                throw Failure(404, "boundless_model_not_found", "Choose an available Boundless model that matches this app’s rules.")
            }
            return askedModel
        case .pearl:
            if let forced, ids.contains(forced) { return forced }
            if ids.contains(askedModel) { return askedModel }
            if isVirtualAlias, let first = ordered.first { return first }
            throw Failure(404, "pearl_model_not_found", "Model '\(askedModel)' is not in Pearl's live /models catalog. Refresh models and choose an available model explicitly.")
        case .local, .near, .venice, .surplus, .phala, .primeInference, .openRouter, .engy, .deepInfra,
             .akashMl, .malibu, .antseed, .chutes, .orbioIncognito, .orbioGateway,
             .openGradientPrivate, .openGradientVerified, .blackthorn, .gray:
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
            guard anthropic || isVirtualAlias || askedModel == "cloak" || askedModel == "cloak/cloak" else {
                throw Failure(404, "model_not_found", "The provider has no model \(askedModel).")
            }
            if let pref = parts.preferredModel(route == .tempo ? .tempo : .zkapi), ids.contains(pref) { return pref }
            if let first = ordered.first { return first }; throw Failure(404, "model_not_found", "The provider lists no models right now.")
        }
    }

    private func prepare(_ request: HTTPRequest, body: [UInt8], for app: UUID, primaryRoute: MacRoute, from side: Side, wire: RequestWire, listed: AgentRequest.ID) async throws(Failure) -> Ready {
        try Asked.check(type: request.headers["content-type"])
        let agent = boundlessAgents[app]
        let appRecord = agent?.app ?? (side == .mac ? apps.first(where: { $0.id == app }) : nil)
        let effectiveGatewayPolicy = appRecord?.policy.gatewayPermissionOverride ?? parts.waterfallPolicy().gatewayPolicy
        var openAIBytes: [UInt8]; let requestedModel: String
        switch wire {
        case .anthropic:
            if let rawAnthropic = String(data: Data(body), encoding: .utf8) {
                let check: AnthropicFeatureCheckDTO
                do {
                    check = try CloakFFI.validateAnthropicFeatures(
                        bodyJSON: rawAnthropic,
                        betaHeader: request.headers["anthropic-beta"],
                        gatewayPolicy: effectiveGatewayPolicy.rawValue
                    )
                } catch {
                    throw Failure(
                        400,
                        "provider_feature_validation_failed",
                        "Could not verify Anthropic request features against Gateway Permissions."
                    )
                }
                if !check.allowed {
                    throw Failure(
                        check.statusCode ?? 400,
                        check.code ?? "provider_feature_blocked",
                        check.message ?? "Elevated provider feature blocked by Gateway Permissions."
                    )
                }
            }
            let t = try Anthropic.translateRequest(body)
            openAIBytes = t.openAIBytes
            requestedModel = t.requestedModel
        case .responses:
            let t = try Responses.translateRequest(body)
            openAIBytes = t.openAIBytes
            requestedModel = t.requestedModel
        case .legacyCompletions:
            let t = try Self.translateLegacyCompletionsRequest(body)
            openAIBytes = t.openAIBytes
            requestedModel = t.requestedModel
        case .chatCompletions:
            openAIBytes = body
            requestedModel = ""
        }
        var asked = try await Asked.read(openAIBytes); let clientModel = wire == .chatCompletions ? asked.model : requestedModel
        let (policy, projectName) = parts.privacyPolicyForProject(appRecord?.policy.projectID)
        if let agent {
            guard agent.current(), agent.app.policy.route == primaryRoute, agent.app.policy.modelOverride == asked.model else {
                throw Failure(409, "boundless_agent_changed", "Start a new task to change the model or payment method.")
            }
        }
        note(listed) { $0.model = clientModel; $0.projectName = projectName }

        var effectivePrimary = primaryRoute, scrubbedCount = 0, reroutedLocal = false
        let strictProjectAgent = Self.requestsProjectAgentPolicy(headers: request.headers)
        let forceLocalAux = agent == nil && (strictProjectAgent || Self.requestsLocalOnly(headers: request.headers, model: clientModel))
        let wantsEconomy = !forceLocalAux && !primaryRoute.isPinnedBoundless && agent == nil
            && Self.requestsEconomyAuto(headers: request.headers, model: clientModel)
        let explicitSession = Self.sanitizedSessionID(from: request.headers)
        let sessionKey = SessionKey(app: app, session: explicitSession)
        let affinityKey = SessionKey(app: app, session: explicitSession ?? Self.conversationRootFingerprint(from: asked))
        let taskID = Self.sanitizedTaskID(from: request.headers)
        if primaryRoute == .boundlessX402 && agent == nil {
            try Self.validateBoundlessRequest(request, asked: asked)
        }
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
            var marginReason: String? = nil
            let tmDir = parts.taskmarketDataDir() ?? parts.contextProvider(appRecord?.policy.projectID).taskmarketDataDir
            if let tid = taskID, let tmDir, !tmDir.isEmpty,
               let chk = try? CloakFFI.checkTaskMarginBudget(dataDir: tmDir, taskID: tid, estimatedMicroUSD: 1), !chk.allowed {
                marginOk = false
                marginReason = chk.reason
            }
            if !marginOk && !localOk {
                let fallback = "Task '\(taskID ?? "")' cloud inference margin cap reached and no local model is ready; "
                    + "install a local model ($0) or raise your margin cap."
                throw Failure(402, "task_margin_budget_exhausted", marginReason ?? fallback)
            }
            let offlineEnforced = parts.remoteMCPPolicy().offlineEnforced
            if let dec = try? CloakFFI.classifyEconomyRoute(requestJSON: reqJSON, securityProfile: profileStr, offlineEnforced: offlineEnforced, appLocalOnly: appLocalOnly, localAvailable: localOk, cloudAvailable: cloudOk, priorLocalFailures: retryCnt, taskMarginAllowsCloud: marginOk) {
                economyDecisionHeader = dec.headerValue
                economyReasonHeader = dec.reason
                economyPreferLocal = dec.preferLocalFirst
                economyLockLocal = (dec.decision == "localFallbackCloudBlocked" || !marginOk)
                if dec.preferLocalFirst { effectivePrimary = .local }
            }
        }
        if policy.blockSecrets {
            var findings = try PrivacyShield.scanRequestJSONForSecretsStrict(Data(openAIBytes))
            if wire != .chatCompletions {
                let seen = Set(findings.map(\.kind))
                findings += try PrivacyShield.scanRequestJSONForSecretsStrict(Data(body)).filter { !seen.contains($0.kind) }
            }
            if !findings.isEmpty {
                let kinds = findings.map(\.kind), summary = kinds.joined(separator: ", ")
                func block() throws(Failure) -> Never { note(listed) { $0.blockedSecret = summary }; throw Failure(400, "secret_blocked", CloudRequestInspector.secretBlockedMessage(kinds: kinds)) }
                let hasLocal: Bool, decision: TripwireDecision
                if side == .mac, effectivePrimary != .local, let hook = onSecretTripwire {
                    if effectivePrimary.isPinnedBoundless || agent != nil { hasLocal = false }
                    else { hasLocal = !((try? await parts.localModels()).flatMap { Self.orderedIDs($0) } ?? []).isEmpty }
                    decision = await hook(TripwirePrompt(appName: appRecord?.name ?? "Connected App", destination: effectivePrimary.providerName, secretKinds: kinds, canRerouteLocal: hasLocal))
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

        var resolved = try await resolveRouteAndModels(
            primary: effectivePrimary,
            for: app,
            from: side,
            forceLocalOnly: forceLocalAux || reroutedLocal || economyLockLocal,
            preferLocalFirst: economyPreferLocal,
            boundlessNetwork: request.boundlessNetwork,
            sessionKey: affinityKey,
            allowRoundRobin: true,
            promptJSON: String(data: Data(openAIBytes), encoding: .utf8),
            effectiveGatewayPolicy: effectiveGatewayPolicy,
            streaming: asked.streaming,
            requestedModel: asked.model
        )
        let route = resolved.route
        note(listed) { $0.route = route }
        if route == .orbioIncognito && asked.streaming {
            throw Failure(422, "capability_unsupported", "Orbio Incognito does not support streaming (`stream: true`). Select Orbio Gateway explicitly for streaming.")
        }
        let appForced = appRecord?.policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines), globalForced = parts.forcedModel()?.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawForced = (appForced?.isEmpty == false ? appForced : nil) ?? (globalForced?.isEmpty == false ? globalForced : nil)
        let clearForcedForLocal = strictProjectAgent
            || (primaryRoute.isCloud && route == .local)
        let forced = clearForcedForLocal ? nil : rawForced
        let effectiveModel: String
        do throws(Failure) {
            effectiveModel = try resolveModel(
                route: route,
                askedModel: asked.model,
                ordered: resolved.ordered,
                forced: route.isPinnedBoundless ? appForced : forced,
                side: side,
                anthropic: wire == .anthropic,
                strictExactModel: strictProjectAgent || agent != nil
            )
        } catch let firstErr where route == .pearl && firstErr.status == 404 {
            invalidateModelsCache(route: .pearl)
            let refreshedList = try await models(route: .pearl)
            guard let refreshedIDs = Self.orderedIDs(refreshedList) else { throw Self.unreadable }
            resolved = (
                route: .pearl,
                modelList: refreshedList,
                ordered: refreshedIDs,
                prefixHitTokens: resolved.prefixHitTokens,
                offloadReason: resolved.offloadReason
            )
            effectiveModel = try resolveModel(
                route: .pearl,
                askedModel: asked.model,
                ordered: refreshedIDs,
                forced: forced,
                side: side,
                anthropic: wire == .anthropic,
                strictExactModel: strictProjectAgent
            )
        }
        let isTest = route == .boundlessX402 && request.boundlessNetwork == "eip155:84532"
        let providerName = isTest ? "Boundless on Base Sepolia" : route.providerName
        let modelLabel =
            route == .boundlessX402
            ? effectiveModel : (effectiveModel.split(separator: "/").last.map(String.init) ?? effectiveModel)
        let destination = "\(providerName) · \(modelLabel)"
        note(listed) { $0.destination = destination; if effectiveModel != clientModel { $0.model = "\(clientModel) → \(effectiveModel)" } }

        let paranoidPol = parts.paranoidPolicy()
        let paranoidConsultation = paranoidPol.enabled
            || ["1", "true"].contains((request.headers["x-cloak-paranoid-consultation"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
        let routeRewords = !(route == .local || route == .near || route == .orbioIncognito || route == .openGradientPrivate)
        if routeRewords && paranoidConsultation && !paranoidPol.rewriterReady {
            throw Failure(503, "cloak_stopped", "Cloak's local prompt rewriter is not ready; cloud consultation blocked.")
        }
        let paranoidExpectedSha: String?
        if paranoidConsultation && route.isCloud {
            guard let sha = request.headers["x-cloak-paranoid-sha256"]?.trimmingCharacters(in: .whitespacesAndNewlines), !sha.isEmpty else {
                throw Failure(422, "paranoid_payload_rejected", "Missing required x-cloak-paranoid-sha256 preview digest header; consultation blocked.")
            }
            if let root = try? JSONSerialization.jsonObject(with: Data(openAIBytes)) as? [String: Any] {
                for forbidden in ["tools", "functions", "tool_choice", "web_search", "web_search_options", "search_domain_filter", "plugins", "secondary_recipients", "metadata"] {
                    if let val = root[forbidden], !(val is NSNull) {
                        throw Failure(422, "paranoid_payload_rejected", "Field '\(forbidden)' is forbidden in Paranoid consultations.")
                    }
                }
            }
            paranoidExpectedSha = sha
        } else {
            paranoidExpectedSha = nil
        }

        let identity: String, messages: [[UInt8]], rewrittenLocally: Bool
        if !routeRewords {
            identity = route == .local ? "local" : (route == .orbioIncognito ? "orbio-incognito" : (route == .openGradientPrivate ? "opengradient-ohttp" : "near")); messages = asked.messages.map { Array(asked.bytes[$0.value.span]) }; rewrittenLocally = false; note(listed) { $0.reworded = 0 }
        } else if let expectedSha = paranoidExpectedSha,
                  let rawJSON = String(data: Data(openAIBytes), encoding: .utf8),
                  (try? CloakFFI.paranoidIncomingMatchesDigest(bodyJSON: rawJSON, expectedQuestionSha256: expectedSha)) == true {
            identity = Self.fresh64HexIdentity()
            messages = asked.messages.map { Array(asked.bytes[$0.value.span]) }
            rewrittenLocally = false
            note(listed) { $0.reworded = 0 }
        } else {
            let (rwIdentity, rwMessages) = try await rewriteInOrder(for: sessionKey, asked: asked)
            identity = paranoidConsultation ? Self.fresh64HexIdentity() : rwIdentity
            messages = rwMessages
            let count = asked.messages.count { $0.draft != nil }
            rewrittenLocally = count > 0
            note(listed) { $0.reworded = count }
        }
        let pairs = await Self.pairs(asked, sent: messages); if let idx = requests.firstIndex(where: { $0.id == listed }), idx < Self.latest { requests[idx].messages = pairs }

        let way: Ready.Way
        switch route {
        case .boundlessX402: way = .boundlessX402
        case .local: way = .local; case .near: way = .near; case .venice: way = .venice(parts.venicePays()); case .surplus: way = .surplus; case .zkapi: way = .payer; case .phala: way = .phala
        case .primeInference, .openRouter, .engy, .boundlessKey, .deepInfra, .akashMl, .malibu, .antseed, .chutes,
             .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified, .pearl, .blackthorn, .gray:
            way = .compat(route)
        case .tempo:
            let key = try await sealing()
            do { guard try await parts.wallet() != nil else { throw Failure(402, "no_wallet", "Cloak has no wallet yet. Create one in Chat, under Funds.") } }
            catch let f as Failure { throw f } catch { logger.error("cannot read the wallet: \(String(describing: error), privacy: .public)"); throw Failure(502, "failed", "Cloak couldn't read the wallet.") }
            way = .wallet(DepositStore(folder: walletFolder, key: key))
        }

        let baseStream = route == .boundlessX402 && wire == .chatCompletions
        var outboundBody = asked.body(
            messages, modelOverride: effectiveModel == asked.model ? nil : effectiveModel, preserveStream: baseStream,
            defaultMaxTokens: agent == nil ? nil : 2048)
        let headerLean = ["1", "true", "yes", "on"].contains((request.headers["x-cloak-lean"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
        let headerBudget = (request.headers["x-cloak-thinking-budget"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : Int((request.headers["x-cloak-thinking-budget"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines))
        let effBudget = headerBudget ?? appRecord?.policy.thinkingBudgetTokens
        let sideCallRaw = (request.headers["x-cloak-side-call"] ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let sideCallHeader = ["1", "true", "yes"].contains(sideCallRaw)
        var turnKind = "new_turn"
        var effectiveEffort: String? = nil
        var keptLeanTools: [String]? = nil
        if let rawReqStr = String(data: outboundBody, encoding: .utf8) {
            do {
                let adapted = try CloakFFI.adaptHarnessRequest(
                    requestJSON: rawReqStr,
                    route: route.rustWireName,
                    model: effectiveModel,
                    appID: app.uuidString,
                    sessionID: explicitSession,
                    userAgent: request.headers["user-agent"],
                    sideCallHeader: sideCallHeader,
                    targetSupportsVision: true,
                    leanLocalMode: route == .local && (appRecord?.policy.leanLocalMode == true || headerLean),
                    skipMutation: paranoidExpectedSha != nil
                )
                outboundBody = Data(adapted.adaptedJson.utf8)
                turnKind = adapted.turnKind
                effectiveEffort = adapted.effectiveEffort
                keptLeanTools = adapted.keptLeanTools
                if adapted.leanTokensSaved > 0 {
                    note(listed) { $0.leanTokensSaved = adapted.leanTokensSaved }
                }
            } catch let ffi as CloakFFIError {
                throw Failure(400, ffi.code, ffi.message)
            } catch {
                throw Failure(400, "invalid_request", error.localizedDescription)
            }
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

        if let expectedSha = paranoidExpectedSha {
            guard let outboundStr = String(data: outboundBody, encoding: .utf8) else {
                throw Failure(422, "paranoid_payload_rejected", "Outbound payload must be valid UTF-8 JSON.")
            }
            do {
                try CloakFFI.paranoidVerifyOutbound(
                    bodyJSON: outboundStr,
                    expectedQuestionSha256: expectedSha,
                    prohibitedValues: effectivePolicy.privateTerms,
                    privateTerms: effectivePolicy.privateTerms,
                    blockSecrets: effectivePolicy.blockSecrets,
                    maskEntities: effectivePolicy.maskEntities
                )
            } catch {
                throw Failure(422, "paranoid_payload_rejected", error.localizedDescription)
            }
        }

        if let agent {
            guard boundlessAgents[app] != nil, agent.current(), !Task.isCancelled,
                  route == primaryRoute, effectiveModel == agent.app.policy.modelOverride else { throw .stopped }
        }
        var pricing = Self.modelPricing(in: resolved.modelList, for: effectiveModel)
        if route == .near && pricing == nil, let fb = NearModel.defaultCatalog.first(where: { $0.id == effectiveModel }), let i = fb.inputPricePerMillion, let o = fb.outputPricePerMillion {
            pricing = ModelPricing(protocolCapMicroUSD: nil, inputPerMillionUSD: i, outputPerMillionUSD: o)
        }
        let (estMax, resID, holdID, spendMethod, spendDetail) = try await authorizeSpendIfCloud(
            route: route, way: way, outboundBody: &outboundBody, pricing: pricing, app: app, side: side,
            appRecord: appRecord, listed: listed, effectivePolicy: effectivePolicy, taskID: taskID, agent: agent)
        var boundlessRequest: BoundlessRequest?
        if route.isCloud {
            let wireMsgs = Self.extractWireMessages(from: outboundBody)
            let outText = wireMsgs.last(where: { $0.role == "user" })?.content ?? wireMsgs.last?.content ?? pairs.last?.sent ?? ""
            let reps = CloudRequestReplacement.extract(from: appliedMap.aliases, in: wireMsgs)
            let prepared = PreparedCloudRequest(
                id: route == .boundlessX402 ? listed : UUID(),
                conversationID: app, turnID: listed, providerName: providerName, modelName: effectiveModel,
                destination: destination, transport: parts.routeTransportDescription(route),
                outgoingText: outText, wireMessages: wireMsgs, replacements: reps, replacementCount: max(maskedCount, reps.count),
                includedContext: CloudIncludedContext(priorTurnCount: max(0, wireMsgs.count - 1), projectName: projectName, privateTermsCount: effectivePolicy.privateTerms.count,
                    localContextExcludedNote: route == .boundlessX402
                        ? "From \(appRecord?.name ?? "Connected App") through Cloak."
                        : "Sent by \(appRecord?.name ?? "Connected App") through Cloak. Cloak applied the Firewall before sending."),
                spending: isTest
                    ? CloudSpendingSummary(
                        method: providerName, detail: "Up to \(ArcUSDC(microUnits: estMax).plainUSDString) test USDC.")
                    : CloudSpendingSummary(method: spendMethod, detail: spendDetail),
                rewrittenLocally: rewrittenLocally, restoresInReply: restoreMap != nil, degradedNotice: degradedReason,
                approvalFields: route == .boundlessX402
                    ? [request.boundlessNetwork, Data(SHA256.hash(data: outboundBody)).base64EncodedString()] : [])
            if route == .boundlessX402, let appRecord {
                let spendPolicy = parts.spendPolicy()
                let retryKey: String?
                if agent == nil {
                    retryKey = request.headers["idempotency-key"]
                } else {
                    var attemptMaterial = Data("\(listed.uuidString)|".utf8)
                    attemptMaterial.append(outboundBody)
                    retryKey = Data(SHA256.hash(data: attemptMaterial)).base64EncodedString()
                }
                let scope: BoundlessScope?
                let job = agent?.app.id ?? request.headers["x-cloak-session-id"].flatMap(UUID.init(uuidString:))
                if let job,
                   let retryKey, (1...128).contains(retryKey.utf8.count), prepared.degradedNotice == nil {
                    scope = BoundlessScope(appID: app, job: job, model: effectiveModel, network: request.boundlessNetwork,
                                           transport: prepared.transport, rules: appRecord.policy, spending: spendPolicy,
                                           privacy: policy, grants: boundlessGrantIDs(app))
                } else { scope = nil }
                boundlessRequest = BoundlessRequest(
                    appID: app, appName: appRecord.name, attemptID: listed,
                    body: outboundBody, identity: identity, streaming: baseStream && asked.streaming, model: effectiveModel,
                    network: request.boundlessNetwork,
                    maxMicroUSD: estMax, appDailyLimitMicroUSD: appRecord.policy.dailyLimitMicroUSD,
                    appMonthlyLimitMicroUSD: appRecord.policy.monthlyLimitMicroUSD,
                    appPerCallLimitMicroUSD: appRecord.policy.perRequestLimitMicroUSD,
                    idempotencyKey: retryKey, taskID: taskID, scope: scope, agent: agent != nil, prepared: prepared,
                    isCurrent: { [weak self] in
                        guard let self, !Task.isCancelled, state == .open, !isPaused,
                              let current = boundlessAgents[app]?.app ?? apps.first(where: { $0.id == app }),
                              boundlessAgents[app]?.current() != false else { return false }
                        return current.policy == appRecord.policy && current.fingerprint == appRecord.fingerprint
                            && !current.policy.isPaused && !current.policy.localOnly && current.policy.route == .boundlessX402
                            && parts.routeAllowed(.boundlessX402) == nil && parts.spendPolicy() == spendPolicy
                            && parts.routeTransportDescription(.boundlessX402) == prepared.transport
                            && parts.privacyPolicyForProject(current.policy.projectID).policy == policy
                            && permissionCenter.isInferenceBudgetCurrent(for: app, holdID: holdID)
                            && (scope == nil || scope?.grants == boundlessGrantIDs(app))
                    },
                    onDisclosed: { [weak self] in
                        self?.note(listed) { $0.sentReceipt = SentCloudReceipt(from: prepared, sentAt: .now) }
                    },
                    onSubmitting: { [weak self] amount in
                        guard let self, amount > 0, amount <= estMax else {
                            throw Failure(402, "budget_limit_exceeded", "The price exceeds this app’s limit.")
                        }
                        if !isTest { try permissionCenter.commitInferenceBudget(for: app, holdID: holdID, amount: amount) }
                        note(listed) {
                            $0.reservedMicroUSD = isTest ? nil : amount
                            $0.spendStatus = .reserved
                        }
                    }
                )
            } else {
                note(listed) { $0.sentReceipt = SentCloudReceipt(from: prepared, sentAt: .now) }
            }
        }
        let readyWire: Ready.WireFormat = switch wire {
        case .chatCompletions: .chatCompletions
        case .legacyCompletions: .legacyCompletions(model: clientModel)
        case .anthropic: .anthropic(model: clientModel)
        case .responses: .responses(model: clientModel)
        }
        return Ready(app: app, sessionKey: sessionKey, affinityKey: affinityKey, listed: listed,
                     body: outboundBody, identity: identity, streaming: asked.streaming, wire: readyWire,
                     reservationID: resID, permissionHoldID: holdID,
                     estimatedMaxMicroUSD: estMax, pricing: pricing, restoreMap: restoreMap, degradedPrivacyReason: degradedReason, way: way,
                     declaredTools: declaredTools, scanSecretsOnHeal: policy.blockSecrets,
                     strictProjectAgent: strictProjectAgent, taskID: taskID, appName: appRecord?.name,
                     tempoAllowanceID: route == .tempo ? (boundlessAgents[app]?.app ?? appRecord)?.policy.tempoAllowance?.id : nil,
                     boundlessRequest: boundlessRequest,
                     economyDecision: economyDecisionHeader, economyReason: economyReasonHeader,
                     gatewayPolicy: effectiveGatewayPolicy,
                     turnKind: turnKind,
                     effectiveEffort: effectiveEffort,
                     keptLeanTools: keptLeanTools,
                     prefixHitTokens: resolved.prefixHitTokens,
                     offloadReason: resolved.offloadReason,
                     effectiveModel: effectiveModel)
    }

    private func authorizeSpendIfCloud(
        route: MacRoute, way: Ready.Way, outboundBody: inout Data, pricing: ModelPricing?, app: UUID, side: Side,
        appRecord: AgentApp?, listed: AgentRequest.ID, effectivePolicy: PrivacyShieldPolicy, taskID: String?,
        agent: BoundlessAgent?
    ) async throws(Failure) -> (UInt64, UUID?, UUID?, String, String) {
        guard route.isCloud else { return (0, nil, nil, "Free", "Runs on this Mac ($0).") }
        let sp = parts.spendPolicy(), snap = await parts.spendLedger.snapshot()
        let appD = appRecord?.policy.dailyLimitMicroUSD, appM = appRecord?.policy.monthlyLimitMicroUSD, appP = appRecord?.policy.perRequestLimitMicroUSD
        let globalComm = snap.spentTodayMicroUSD.saturatingAdd(snap.reservedMicroUSD)
        let globalRemD: UInt64 = snap.corruption == nil && sp.dailyLimitMicroUSD > globalComm ? sp.dailyLimitMicroUSD - globalComm : 0
        let appSum = snap.spendSummary(for: app), grantBudget = side == .mac ? permissionCenter.activeInferenceBudgetRemainingMicroUSD(for: app) : nil
        if let grantBudget, grantBudget == 0 { throw Failure(403, "permission_budget_exhausted", "This app reached its temporary inference spend budget in Cloak Permissions.") }
        var caps: [UInt64] = []
        var allowance = route == .tempo ? appRecord?.policy.tempoAllowance : nil
        if let allowance { caps.append(allowance.remaining) }
        if sp.enabled { caps += [sp.perCallLimitMicroUSD, globalRemD]; if let m = sp.monthlyLimitMicroUSD { caps.append(snap.remainingThisMonthMicroUSD(limit: m)) } }
        if let v = appP { caps.append(v) }; if let v = appD { caps.append(snap.corruption != nil ? 0 : appSum.remainingTodayMicroUSD(limit: v)) }
        if let v = appM { caps.append(snap.corruption != nil ? 0 : appSum.remainingThisMonthMicroUSD(limit: v)) }; if let v = grantBudget { caps.append(v) }

        let est: UInt64
        if route == .boundlessX402 {
            guard snap.corruption == nil, permissionCenter.lastPersistenceError == nil else {
                throw Failure(503, "boundless_budget_unavailable", "Check spending history and app permissions before paying on Base.")
            }
            let defaultCap: UInt64 = (sp.enabled || appP != nil)
                ? BoundlessPayment.maxPerRequest
                : BoundlessPayment.defaultPerRequest
            est = min(defaultCap, caps.min() ?? defaultCap)
            guard est >= 1_000 else {
                throw Failure(402, "budget_limit_exceeded", "This app needs at least 0.001 USDC of available budget for Boundless on Base.")
            }
        } else {
            let plan = Self.planSpendAndCapOutput(
                body: outboundBody, pricing: pricing,
                fallbackMinMicroUSD: route == .near ? 1_000 : parts.requestMaxMicroUSD(route == .zkapi ? .zkapi : .tempo),
                policyEnabled: !caps.isEmpty, effectiveCapMicroUSD: caps.min() ?? .max)
            outboundBody = plan.body
            est = plan.estimatedMaxMicroUSD
        }
        let estStr = ArcUSDC(microUnits: est).formattedUSD
        if let tid = taskID, let tmDir = parts.taskmarketDataDir(), !tmDir.isEmpty,
           let check = try? CloakFFI.checkTaskMarginBudget(dataDir: tmDir, taskID: tid, estimatedMicroUSD: est), !check.allowed {
            throw Failure(402, "task_margin_budget_exhausted", check.reason ?? "Task '\(tid)' cloud inference margin cap reached; switch to Local AI ($0).")
        }
        let venicePays: VeniceChat.Pays? = if case .venice(let p) = way { p } else { nil }
        let isCreditRoute = route == .near
            || route == .phala
            || route == .openGradientPrivate
            || (route.isCompatCloud && route != .openGradientVerified && route != .antseed)
            || venicePays == .key
        let funding: SpendFundingKind = isCreditRoute ? .accountCredit : .walletPayment
        let netID: PaymentNetwork.ID? = switch route {
        case .zkapi: .ethereum
        case .venice: venicePays == .key ? nil : .base
        case .surplus, .boundlessX402, .openGradientVerified, .antseed: .base
        case .near, .phala, .pearl, .blackthorn, .primeInference, .openRouter, .engy, .boundlessKey, .deepInfra,
             .akashMl, .malibu, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .gray:
            nil
        case .tempo, .local: .tempo
        }
        let spec = netID.map(PaymentNetwork.network(for:))
        let (slug, asset, method, detail): (String, String, String, String) = switch route {
        case .boundlessX402:
            (route.rawValue, "USDC", route.title, "Up to \(ArcUSDC(microUnits: est).plainUSDString) USDC. Review the price before paying.")
        case .zkapi: ("zkapi", "ETH", "Ethereum ETH deposit (zkAPI)", "Reserved up to \(estStr) (pending settlement).")
        case .venice: ("venice", venicePays == .key ? "Venice credits" : (spec?.stableAsset ?? "USDC"), venicePays == .key ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)",
                       funding == .accountCredit ? "Reserved up to \(estStr) compute budget (Venice account credits)." : "Reserved up to \(estStr) (pending settlement).")
        case .surplus: ("surplus", spec?.stableAsset ?? "USDC", "Surplus · Base USDC x402 / API key", "Reserved up to \(estStr) (Surplus Base USDC x402 / API key).")
        case .near: ("near", "NEAR credits", "NEAR AI account (API key)", "Reserved up to \(estStr) compute budget (NEAR AI account · \(Near.encryptionLabel)).")
        case .phala: ("phala", "Phala credits", "Phala account (API key)", "Reserved up to \(estStr) local spend budget (Phala account).")
        case .pearl: ("pearl", "Pearl USD credits", "Pearl Inference account (prepaid USD key)", "Reserved up to \(estStr) local spend budget (Pearl prepaid USD credits).")
        case .blackthorn:
            (
                "blackthorn",
                "Blackthorn credits",
                "Arcium Blackthorn portal credits (GPU-CC + MPC)",
                "Reserved up to \(estStr) local spend budget (Arcium Blackthorn)."
            )
        case .orbioIncognito:
            ("orbio_incognito", "Orbio credits", "Orbio account (OAuth · Incognito attested)", "Reserved up to \(estStr) local spend budget (Orbio Incognito attested private text).")
        case .orbioGateway:
            ("orbio_gateway", "Orbio credits", "Orbio account (OAuth · Standard Gateway)", "Reserved up to \(estStr) local spend budget (Orbio Standard Gateway).")
        case .openGradientPrivate: ("opengradient_private", "OpenGradient account", "OpenGradient Private (OHTTP · no wallet)", "Reserved up to \(estStr) local spend budget (OpenGradient OHTTP).")
        case .openGradientVerified: ("opengradient_verified", "OPG", "OpenGradient Verified (Base $OPG x402)", "Reserved up to \(estStr) local spend budget (OpenGradient Base $OPG Permit2).")
        case .antseed:
            (
                "antseed",
                spec?.stableAsset ?? "USDC",
                "Antseed Base USDC buyer deposit (127.0.0.1:8377)",
                "Reserved up to \(estStr) (Antseed P2P buyer deposit; serving peer reads prompt plaintext)."
            )
        case .primeInference, .openRouter, .engy, .boundlessKey, .deepInfra, .akashMl, .malibu, .chutes:
            (route.rawValue, "\(route.providerName) credits", "\(route.providerName) account (API key)", "Reserved up to \(estStr) local spend budget (\(route.providerName) account).")
        case .gray:
            (
                "gray",
                "Gray gCREDIT",
                "MegaETH Gray.ai account (API key)",
                "Reserved up to \(estStr) local spend budget (prepaid gCREDIT on MegaETH)."
            )
        case .tempo, .local: ("boundless", spec?.stableAsset ?? "USDC.e", "Tempo USDC.e wallet (Boundless)", "Reserved up to \(estStr) (pending settlement).")
        }
        let leaves: String = if route == .blackthorn {
            effectivePolicy.maskEntities
                ? "Encrypted & alias-shielded prompt (Blackthorn GPU-only CC + MPC)"
                : "AES-256-GCM sealed prompt via local Blackthorn bridge (GPU-only CC + MPC)"
        } else if route == .near || route == .orbioIncognito || route == .openGradientPrivate {
            effectivePolicy.maskEntities
                ? "Encrypted & alias-shielded prompt"
                : (route == .orbioIncognito
                    ? "E2EE attested prompt (Orbio Incognito)"
                    : (route == .openGradientPrivate
                        ? "OHTTP HPKE-sealed prompt (OpenGradient TEE)"
                        : "E2EE prompt (\(Near.encryptionLabel))"))
        } else {
            effectivePolicy.maskEntities ? "Rewritten & alias-shielded prompt" : "Rewritten prompt only"
        }
        let quote = SpendQuote(idempotencyKey: listed.uuidString, appID: side == .mac ? app : nil, service: "Connected App · \(appRecord?.name ?? "Connected App")",
                               provider: slug, network: netID, expectedChainID: spec?.chainID, asset: asset, maxMicroUSD: est, leavesThisMac: leaves, fundingKind: funding)
        // Review the exact capped body before reserving money. Base has its own checkout.
        if let agent, route != .boundlessX402 {
            let activeSession = agent.sessionUntil.map { .now < $0 } == true
                && agent.sessionPolicy == sp
                && agent.sessionPrivacy == effectivePolicy
            if !activeSession {
                boundlessAgents[app]?.sessionUntil = nil
                boundlessAgents[app]?.sessionPolicy = nil
                boundlessAgents[app]?.sessionPrivacy = nil
                guard boundlessAgents[app] != nil, agent.current(), !Task.isCancelled else { throw .stopped }
                let decision = await agent.review(outboundBody, est)
                guard boundlessAgents[app] != nil, agent.current(), parts.spendPolicy() == sp,
                      !Task.isCancelled else { throw .stopped }
                switch decision {
                case .reject:
                    throw .stopped
                case .once:
                    break
                case .session(let tempoBudget):
                    if route == .tempo, let tempoBudget {
                        guard tempoBudget >= est else {
                            throw Failure(402, "budget_limit_exceeded", "This request exceeds the selected Tempo budget.")
                        }
                        let granted = AgentAppPolicy.TempoAllowance(microUSD: tempoBudget)
                        boundlessAgents[app]?.app.policy.tempoAllowance = granted
                        allowance = granted
                    }
                    boundlessAgents[app]?.sessionUntil = .now.advanced(by: .seconds(3600))
                    boundlessAgents[app]?.sessionPolicy = sp
                    boundlessAgents[app]?.sessionPrivacy = effectivePolicy
                }
            }
        }
        let holdID: UUID?
        if side == .mac {
            switch permissionCenter.reserveInferenceBudget(for: app, maxMicroUSD: est) {
            case .notRequired: holdID = nil; case .reserved(let h, _): holdID = h
            case .exhausted: throw Failure(403, "permission_budget_exhausted", "This app reached its temporary inference spend budget in Cloak Permissions.")
            }
        } else { holdID = nil }
        // Base uses the shared coordinator's durable reservation, including the same app limits.
        if route == .boundlessX402 { return (est, nil, holdID, method, detail) }
        let perCall = [appP, grantBudget, allowance?.remaining].compactMap { $0 }.min()
        let decision = await parts.spendLedger.authorize(
            quote, policy: sp, appDailyLimitMicroUSD: appD, appMonthlyLimitMicroUSD: appM, appPerCallLimitMicroUSD: perCall
        )
        spendSnapshot = await parts.spendLedger.snapshot()
        switch decision {
        case .approved(let id):
            if route == .tempo, side == .mac {
                do {
                    try reserveTempoAllowance(app: app, expected: allowance?.id, maximum: est)
                } catch {
                    if let holdID { permissionCenter.releaseInferenceBudgetHold(holdID) }
                    await parts.spendLedger.release(reservationID: id, failed: false)
                    await refreshSpendSnapshot()
                    throw error
                }
            }
            note(listed) {
                $0.reservedMicroUSD = est
                $0.spendStatus = .reserved
            }
            return (est, id, holdID, method, detail)
        case .idempotentReplay: if let holdID { permissionCenter.releaseInferenceBudgetHold(holdID) }; throw Failure(409, "duplicate_request", "This payment authorization was already settled.")
        case .rejected(let r):
            if let holdID { permissionCenter.releaseInferenceBudgetHold(holdID) }
            if case .exceedsPerCallLimit(_, let limit) = r, let allowance, allowance.remaining == limit {
                throw Failure(402, "budget_limit_exceeded", "This request exceeds the remaining Tempo budget. Review Rules in Cloak.")
            }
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

    private func sendBoundless(_ ready: Ready, request: BoundlessRequest, on connection: some Link) async -> Routed {
        let writer = DoorSSEWriter(redactionMap: ready.restoreMap, extraHeaders: streamExtraHeaders(ready), connection: connection)
        let payment: BoundlessResult
        let failure: Failure?
        do {
            guard request.isCurrent() else {
                throw Failure(403, "permission_changed", "Review this app’s Boundless rules again.")
            }
            payment = try await parts.boundlessRequest(request) { chunk in
                try Task.checkCancellation()
                await writer.begin(isJSON: false)
                try await writer.accept(chunk, provider: "Boundless", failCode: "boundless_stream_failed")
            }
            failure = nil
        } catch {
            let stop =
                error as? Failure
                ?? Failure(409, "boundless_payment_unconfirmed", "Check the payment in Activity before sending again.")
            let usage = stop.code == "boundless_payment_unconfirmed" ? CloudUsageReceipt(
                fundingKind: .walletPayment, costSource: .unknown, status: .unresolved, computeValueMicroUSD: nil,
                railLabel: request.network == "eip155:84532" ? "Boundless · Base Sepolia" : MacRoute.boundlessX402.title,
                note: "Payment unconfirmed. Check Boundless activity before sending again."
            ) : nil
            payment = BoundlessResult(data: Data(), usage: usage)
            failure = stop
        }
        if let holdID = ready.permissionHoldID { permissionCenter.releaseInferenceBudgetHold(holdID) }
        recordBoundlessPayment(ready.listed, usage: payment.usage)
        await refreshSpendSnapshot()

        // Payment evidence is already recorded, even if the app left or the reply was incomplete.
        do {
            if let failure { throw failure }
            let data: Data, restored: Int, observedModel: String?
            if request.streaming {
                try await writer.flushEOF(provider: "Boundless", failCode: "boundless_stream_failed")
                let summary = await writer.state()
                data = summary.usageJSON ?? Data()
                restored = summary.restoredCount
                observedModel = summary.observedModel
            } else {
                if let map = ready.restoreMap {
                    (data, restored) = PrivacyShield.restoreCompletionJSON(payment.data, map: map)
                } else {
                    (data, restored) = (payment.data, 0)
                }
                observedModel = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["model"] as? String
            }
            applyStreamedCompletionAccounting(ready: ready, usageData: data, restoredCount: restored)
            if let observedModel, observedModel != request.model {
                note(ready.listed) { $0.sentReceipt?.providerEvidenceNote = "Boundless returned model \(observedModel)." }
            }
            if request.streaming {
                await writer.finishSuccess()
                return .streamed(ready.listed, nil)
            }
            var reply: HTTPResponse
            if case .responses(let model) = ready.wire {
                reply = try Responses.answer(data, requestedModel: model, streaming: ready.streaming)
            } else {
                reply = try Asked.answer(data, streaming: false)
            }
            reply.headers += streamExtraHeaders(ready)
            return .sent(ready.listed, .success(reply))
        } catch {
            let stop =
                error as? Failure
                ?? Failure(502, "boundless_reply_failed", "Boundless returned an incomplete answer. Check the receipt in Activity.")
            return await writer.finishFailure(stop) ? .streamed(ready.listed, stop) : .sent(ready.listed, .failure(stop))
        }
    }

    private func send(_ ready: Ready) async -> Routed {
        var providerResponded = false, dispatchedPaid = false, definitePreCharge = false, tempoDelta: UInt64?
        do throws(Failure) {
            guard !Task.isCancelled else { throw .stopped }
            let completion: Data
            switch ready.way {
            case .boundlessX402:
                throw Failure(403, "boundless_not_permitted", "Check this app’s Boundless rules before sending.")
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
                    let r = try await Remote.completeWithReceipt(
                        ready.body, identity: ready.identity, key: parts.key, deposits: deposits, exchange: parts.exchange,
                        attributeCloak: parts.boundlessAttribution(),
                        maximumMicroUSD: ready.tempoAllowanceID == nil ? nil : ready.estimatedMaxMicroUSD
                    )
                    completion = r.completion; tempoDelta = r.voucherDeltaMicroUSD
                } catch {
                    definitePreCharge = !error.paymentUnconfirmed
                    logger.error("door send stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .private)"); throw Failure(error)
                }
            case .local:
                let estPromptToks = max(1, ready.body.count / 4)
                let isElephant = estPromptToks >= 200_000
                activeLocalQueueTokens += estPromptToks
                if isElephant { activeLocalElephants += 1 }
                defer {
                    activeLocalQueueTokens = max(0, activeLocalQueueTokens - estPromptToks)
                    if isElephant { activeLocalElephants = max(0, activeLocalElephants - 1) }
                }
                do { completion = try await parts.localComplete(ready.body) }
                catch let f as Failure { throw f }
                catch let err as LocalServerDiscovery.DiscoveryError {
                    if case .clientError(let s, let d) = err { throw Failure(s, "local_client_error", d) }
                    logger.error("door local completion failed: \(String(describing: err), privacy: .private)"); throw Failure(503, "local_failed", err.localizedDescription)
                } catch { logger.error("door local completion failed: \(String(describing: error), privacy: .private)"); throw Failure(503, "local_failed", error.localizedDescription) }
            case .near:
                dispatchedPaid = true
                do {
                    if let verified = parts.nearCompleteVerified {
                        let res = try await verified(ready.body)
                        completion = res.reply
                        note(ready.listed) {
                            $0.sentReceipt?.nearProof = res.proof
                            if let sig = res.signature { $0.sentReceipt?.nearSignature = sig }
                        }
                    } else {
                        completion = try await parts.nearComplete(ready.body)
                    }
                }
                catch let s as NearStop {
                    if !s.sent { definitePreCharge = true }; logger.error("door NEAR stopped: \(s.kind.rawValue, privacy: .public) \(s.text, privacy: .private)")
                    throw s.kind == .key ? Failure(401, "near_auth_failed", "NEAR AI rejected the configured API key.") : Failure(s.sent ? 502 : 503, "near_\(s.kind.rawValue)", s.text)
                } catch let f as Failure { if f.code == "near_unavailable" { definitePreCharge = true }; throw f }
                catch { logger.error("door NEAR completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "near_failed", error.localizedDescription) }
            case .phala:
                dispatchedPaid = true
                do {
                    let ans = try await parts.phalaComplete(ready.body)
                    completion = ans.reply
                    if let ev = ans.evidence { note(ready.listed) { $0.sentReceipt?.phala = ev } }
                }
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
                do { completion = try await parts.surplusComplete(ready.body, ready.identity, ready.estimatedMaxMicroUSD) }
                catch let s as SurplusStop {
                    definitePreCharge = s.walletPayment == .unsigned || !s.sent
                    throw Self.surplusFailure(s)
                } catch let f as Failure { if f.code == "surplus_unavailable" { definitePreCharge = true }; throw f }
                catch { logger.error("door Surplus completion failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "surplus_failed", error.localizedDescription) }
            case .compat(let r):
                dispatchedPaid = true
                do { completion = try await parts.compatComplete(r, ready.body, ready.identity) }
                catch let f as Failure {
                    if r == .pearl && f.status == 404 { invalidateModelsCache(route: .pearl) }
                    if f.code == "provider_unavailable" || f.code == "engy_no_eligible_worker" || f.code == "chutes_attestation_failed" || Self.isDefinitePreChargeFailure(f) { definitePreCharge = true }
                    throw f
                }
                catch { logger.error("door \(r.rawValue, privacy: .public) failed: \(String(describing: error), privacy: .private)"); throw Failure(502, "provider_failed", error.localizedDescription) }
            }
            providerResponded = true; var completionData = completion
            if ready.way.route == .local, !ready.strictProjectAgent, !ready.declaredTools.isEmpty,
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
            case .legacyCompletions(let m): try Self.translateLegacyCompletionsAnswer(completionData, requestedModel: m, streaming: ready.streaming)
            case .chatCompletions: try Asked.answer(completionData, streaming: ready.streaming)
            }
            if let pct = parsedUsage?.hitPct { response.headers.append(("X-Cloak-Prompt-Cache-Hit-Pct", String(pct))) }
            if let ed = ready.economyDecision { response.headers.append(("X-Cloak-Economy-Decision", ed)) }
            if let er = ready.economyReason { response.headers.append(("X-Cloak-Economy-Reason", er)) }
            response.headers.append(("X-Cloak-Gateway-Policy", ready.gatewayPolicy.rawValue))
            if let eff = ready.effectiveEffort { response.headers.append(("X-Cloak-Effective-Effort", eff)) }
            if ready.prefixHitTokens > 0 { response.headers.append(("X-Cloak-Prefix-Hit-Tokens", String(ready.prefixHitTokens))) }
            if let offload = ready.offloadReason { response.headers.append(("X-Cloak-Offload-Reason", offload)) }
            if ready.degradedPrivacyReason != nil { response.headers.append(("X-Cloak-Privacy-Mode", "degraded-regex-only")) }
            if let bodyStr = String(data: ready.body, encoding: .utf8) {
                _ = try? CloakFFI.recordAdaptiveTurn(
                    requestJSON: bodyStr,
                    route: ready.way.route.rustWireName,
                    model: ready.effectiveModel,
                    turnKind: ready.turnKind,
                    appID: ready.app.uuidString,
                    sessionID: ready.sessionKey.session,
                    effectiveEffort: ready.effectiveEffort,
                    keptLeanTools: ready.keptLeanTools
                )
            }
            if let resID = ready.reservationID { await settleReservation(ready: ready, reservationID: resID, completion: completion, tempoVoucherDeltaMicroUSD: tempoDelta) }
            let targetModel = (try? JSONSerialization.jsonObject(with: ready.body) as? [String: Any])?["model"] as? String
            parts.onRailOutcome(ready.way.route, targetModel, true, nil, false); return .sent(ready.listed, .success(response))
        } catch {
            let targetModel = (try? JSONSerialization.jsonObject(with: ready.body) as? [String: Any])?["model"] as? String
            let acceptedUncertain = providerResponded || (dispatchedPaid && !definitePreCharge && !Self.isDefinitePreChargeFailure(error))
            parts.onRailOutcome(ready.way.route, targetModel, false, error.code, acceptedUncertain)
            if let resID = ready.reservationID { await settleFailedReservation(ready: ready, reservationID: resID, providerResponded: providerResponded, dispatchedPaidRequest: dispatchedPaid, definitePreChargeStop: definitePreCharge, error: error) }
            return .sent(ready.listed, .failure(error))
        }
    }

    private func streamExtraHeaders(_ ready: Ready) -> [(String, String)] {
        var extra: [(String, String)] = []
        if let ed = ready.economyDecision { extra.append(("X-Cloak-Economy-Decision", ed)) }
        if let er = ready.economyReason { extra.append(("X-Cloak-Economy-Reason", er)) }
        extra.append(("X-Cloak-Gateway-Policy", ready.gatewayPolicy.rawValue))
        if let eff = ready.effectiveEffort { extra.append(("X-Cloak-Effective-Effort", eff)) }
        if ready.prefixHitTokens > 0 { extra.append(("X-Cloak-Prefix-Hit-Tokens", String(ready.prefixHitTokens))) }
        if let offload = ready.offloadReason { extra.append(("X-Cloak-Offload-Reason", offload)) }
        if ready.degradedPrivacyReason != nil { extra.append(("X-Cloak-Privacy-Mode", "degraded-regex-only")) }
        return extra
    }

    private func streamTargetModel(_ ready: Ready) -> String? {
        (try? JSONSerialization.jsonObject(with: ready.body) as? [String: Any])?["model"] as? String
    }

    private func completeStreamSuccess(
        ready: Ready,
        writer: DoorSSEWriter,
        route: MacRoute,
        targetModel: String?,
        usageData: Data,
        restoredCount: Int,
        surplusBuyerCostMicro: UInt64? = nil
    ) async {
        applyStreamedCompletionAccounting(ready: ready, usageData: usageData, restoredCount: restoredCount)
        if let bodyStr = String(data: ready.body, encoding: .utf8) {
            _ = try? CloakFFI.recordAdaptiveTurn(
                requestJSON: bodyStr,
                route: route.rustWireName,
                model: targetModel ?? ready.effectiveModel,
                turnKind: ready.turnKind,
                appID: ready.app.uuidString,
                sessionID: ready.sessionKey.session,
                effectiveEffort: ready.effectiveEffort,
                keptLeanTools: ready.keptLeanTools
            )
        }
        if let resID = ready.reservationID {
            await settleReservation(
                ready: ready,
                reservationID: resID,
                completion: usageData,
                tempoVoucherDeltaMicroUSD: nil,
                surplusBuyerCostMicro: surplusBuyerCostMicro
            )
        }
        parts.onRailOutcome(route, targetModel, true, nil, false)
        await writer.finishSuccess()
    }

    private func completeStreamFailure(
        ready: Ready,
        route: MacRoute,
        targetModel: String?,
        writer: DoorSSEWriter,
        providerResponded: Bool,
        definitePreCharge: Bool,
        error: Failure
    ) async -> Routed {
        let headersSent = await writer.didSendHeaders
        let responded = providerResponded || headersSent
        let acceptedUncertain = responded || (!definitePreCharge && !Self.isDefinitePreChargeFailure(error))
        parts.onRailOutcome(route, targetModel, false, error.code, acceptedUncertain)
        if let resID = ready.reservationID {
            await settleFailedReservation(
                ready: ready,
                reservationID: resID,
                providerResponded: responded,
                dispatchedPaidRequest: true,
                definitePreChargeStop: definitePreCharge,
                error: error
            )
        }
        return await writer.finishFailure(error) ? .streamed(ready.listed, error) : .sent(ready.listed, .failure(error))
    }

    private func finishCancelledStream(ready: Ready, sentAny: Bool, connection: any Link, definitePreCharge: Bool) async {
        defer { connection.cancel() }
        if let resID = ready.reservationID {
            await settleFailedReservation(
                ready: ready,
                reservationID: resID,
                providerResponded: sentAny,
                dispatchedPaidRequest: !definitePreCharge,
                definitePreChargeStop: !sentAny && definitePreCharge,
                error: Failure(499, "client_cancelled", "Request cancelled by client.")
            )
        }
    }

    private static func surplusFailure(_ stop: SurplusStop) -> Failure {
        if stop.walletPayment == .submitted { return Failure(409, "surplus_payment_unconfirmed", stop.message) }
        let code = "surplus_\(stop.kind.rawValue)"
        switch stop.kind {
        case .badKey: return Failure(401, "surplus_auth_failed", stop.message)
        case .noFunds, .exceedsTurnSpendCap, .networkNotAllowed, .permit2AllowanceRequired: return Failure(402, code, stop.message)
        case .rateLimited: return Failure(429, code, stop.message)
        case .busy: return Failure(503, code, stop.message)
        default: return Failure(stop.sent ? 502 : 503, code, stop.message)
        }
    }

    private func sendSurplusStream(_ ready: Ready, via streamFn: Parts.SurplusStreamHandler, on connection: some Link, since started: ContinuousClock.Instant) async -> Routed {
        let sink = SurplusStreamSink(
            redactionMap: ready.restoreMap ?? redactionMaps[ready.sessionKey],
            extraHeaders: streamExtraHeaders(ready),
            connection: connection
        )
        let targetModel = streamTargetModel(ready)
        var providerResponded = false
        var definitePreCharge = false
        do throws(Failure) {
            guard !Task.isCancelled else { throw .stopped }
            let finalReceipt: SurplusTurnReceipt
            do {
                finalReceipt = try await streamFn(
                    ready.body,
                    ready.identity,
                    ready.estimatedMaxMicroUSD,
                    { receipt, isJSON in await sink.acceptHeaders(receipt, isJSON: isJSON) },
                    { chunk in try await sink.acceptChunk(chunk) },
                    { try await sink.validateEOF() }
                )
            } catch let s as SurplusStop {
                definitePreCharge = s.walletPayment == .unsigned || !s.sent
                throw Self.surplusFailure(s)
            } catch let f as Failure {
                if f.code == "surplus_unavailable" { definitePreCharge = true }
                throw f
            } catch {
                logger.error("door Surplus stream failed: \(String(describing: error), privacy: .private)")
                throw Failure(502, "surplus_failed", error.localizedDescription)
            }
            providerResponded = true
            let summary: SurplusStreamSink.Summary
            do { summary = try await sink.finishSuccess(finalReceipt: finalReceipt) }
            catch let f as Failure { throw f }
            catch { throw Failure(502, "surplus_stream_failed", error.localizedDescription) }
            if let r = summary.receipt { note(ready.listed) { $0.sentReceipt?.surplusReceipt = r } }
            await completeStreamSuccess(
                ready: ready, writer: sink.writer, route: .surplus, targetModel: targetModel,
                usageData: summary.usageJSON ?? Data(), restoredCount: summary.restoredCount,
                surplusBuyerCostMicro: summary.inlineBuyerCostMicro
            )
            if let fallback = summary.fallbackResponse { return .sent(ready.listed, .success(fallback)) }
            logger.info("door streamed Surplus 200 after \(started.duration(to: .now), privacy: .public)")
            return .streamed(ready.listed, nil)
        } catch {
            return await completeStreamFailure(
                ready: ready, route: .surplus, targetModel: targetModel,
                writer: sink.writer, providerResponded: providerResponded,
                definitePreCharge: definitePreCharge, error: error
            )
        }
    }

    private func sendVeniceStream(
        _ ready: Ready,
        via streamFn: Parts.VeniceStreamHandler,
        on connection: some Link,
        since started: ContinuousClock.Instant
    ) async -> Routed {
        let sink = VeniceStreamSink(
            redactionMap: ready.restoreMap ?? redactionMaps[ready.sessionKey],
            extraHeaders: streamExtraHeaders(ready),
            connection: connection
        )
        let targetModel = streamTargetModel(ready)
        var providerResponded = false
        var definitePreCharge = false
        do throws(Failure) {
            guard !Task.isCancelled else { throw .stopped }
            do {
                _ = try await streamFn(
                    ready.body,
                    ready.identity,
                    { headers, isJSON in await sink.acceptHeaders(headers, isJSON: isJSON) },
                    { chunk in try await sink.acceptChunk(chunk) }
                )
            } catch is CancellationError {
                await finishCancelledStream(
                    ready: ready, sentAny: await sink.didSendHeaders, connection: connection, definitePreCharge: definitePreCharge
                )
                return .streamed(ready.listed, nil)
            } catch let s as VeniceStop where Task.isCancelled || s.kind == .cancelled {
                await finishCancelledStream(
                    ready: ready, sentAny: await sink.didSendHeaders,
                    connection: connection, definitePreCharge: definitePreCharge || !s.sent
                )
                return .streamed(ready.listed, nil)
            } catch let s as VeniceStop {
                if !s.sent { definitePreCharge = true }
                logger.error("door Venice stream stopped: \(s.kind.rawValue, privacy: .public) \(s.text, privacy: .private)")
                if s.kind == .key || s.kind == .signIn { throw Failure(401, "venice_auth_failed", s.kind.words) }
                if s.kind == .noBalance { throw Failure(402, "no_balance", s.kind.words) }
                throw Failure(s.sent ? 502 : 503, "venice_\(s.kind.rawValue)", s.kind.words)
            } catch let f as Failure {
                if f.code == "venice_unavailable" { definitePreCharge = true }
                throw f
            } catch {
                logger.error("door Venice stream failed: \(String(describing: error), privacy: .private)")
                throw Failure(502, "venice_failed", error.localizedDescription)
            }
            providerResponded = true
            let summary: VeniceStreamSink.Summary
            do { summary = try await sink.finishSuccess() }
            catch let f as Failure { throw f }
            catch { throw Failure(502, "venice_stream_failed", error.localizedDescription) }
            await completeStreamSuccess(
                ready: ready, writer: sink.writer, route: .venice, targetModel: targetModel,
                usageData: summary.usageJSON ?? Data(), restoredCount: summary.restoredCount
            )
            if let fallback = summary.fallbackResponse { return .sent(ready.listed, .success(fallback)) }
            logger.info("door streamed Venice 200 after \(started.duration(to: .now), privacy: .public)")
            return .streamed(ready.listed, nil)
        } catch {
            return await completeStreamFailure(
                ready: ready, route: .venice, targetModel: targetModel,
                writer: sink.writer, providerResponded: providerResponded,
                definitePreCharge: definitePreCharge, error: error
            )
        }
    }

    private func applyStreamedCompletionAccounting(ready: Ready, usageData: Data, restoredCount: Int) {
        if restoredCount > 0 {
            note(ready.listed) { $0.restoredPlaceholderCount = restoredCount; $0.sentReceipt?.restoredPlaceholderCount = restoredCount }
        }
        if let u = Self.parseTokenUsage(from: usageData) {
            note(ready.listed) { e in
                e.promptTokens = u.prompt; e.completionTokens = u.completion
                e.cachedPromptTokens = u.cached; e.cacheWriteTokens = u.cacheWrite; e.cacheHitPercent = u.hitPct
                if let existing = e.sentReceipt?.usage {
                    e.sentReceipt?.usage = existing.withTokens(prompt: u.prompt, completion: u.completion, cachedInput: u.cached, cacheWrite: u.cacheWrite, cachedIncluded: u.cachedIncluded)
                }
            }
        }
    }

    private func sendNearStream(_ ready: Ready, via streamFn: @escaping Parts.NearStreamHandler, on connection: any Link, since started: ContinuousClock.Instant) async -> Routed {
        let targetModel = streamTargetModel(ready)
        let sink = NearStreamSink(
            redactionMap: ready.restoreMap ?? redactionMaps[ready.sessionKey],
            extraHeaders: streamExtraHeaders(ready),
            connection: connection
        )
        var definitePreCharge = false
        var providerResponded = false
        do throws(Failure) {
            let result: (proof: NearProof, signature: NearResponseSignature?)
            do {
                result = try await streamFn(ready.body) { chunkJSON in try await sink.acceptChunkJSON(chunkJSON) }
            } catch is CancellationError {
                await finishCancelledStream(
                    ready: ready, sentAny: await sink.didSendHeaders, connection: connection, definitePreCharge: definitePreCharge
                )
                return .streamed(ready.listed, nil)
            } catch let s as NearStop where Task.isCancelled {
                await finishCancelledStream(
                    ready: ready, sentAny: await sink.didSendHeaders,
                    connection: connection, definitePreCharge: definitePreCharge || !s.sent
                )
                return .streamed(ready.listed, nil)
            } catch let s as NearStop {
                if !s.sent { definitePreCharge = true }
                logger.error("door NEAR stream stopped: \(s.kind.rawValue, privacy: .public) \(s.text, privacy: .private)")
                throw s.kind == .key
                    ? Failure(401, "near_auth_failed", "NEAR AI rejected the configured API key.")
                    : Failure(s.sent ? 502 : 503, "near_\(s.kind.rawValue)", s.text)
            } catch let f as Failure {
                if f.code == "near_unavailable" { definitePreCharge = true }
                throw f
            } catch {
                logger.error("door NEAR stream failed: \(String(describing: error), privacy: .private)")
                throw Failure(502, "near_failed", error.localizedDescription)
            }
            providerResponded = true
            let summary: NearStreamSink.Summary
            do { summary = try await sink.finishSuccess() }
            catch let f as Failure { throw f }
            catch { throw Failure(502, "near_stream_failed", error.localizedDescription) }
            note(ready.listed) {
                $0.sentReceipt?.nearProof = result.proof
                if let sig = result.signature { $0.sentReceipt?.nearSignature = sig }
            }
            await completeStreamSuccess(
                ready: ready, writer: sink.writer, route: .near, targetModel: targetModel,
                usageData: summary.usageJSON ?? Data(), restoredCount: summary.restoredCount
            )
            logger.info("door streamed NEAR 200 after \(started.duration(to: .now), privacy: .public)")
            return .streamed(ready.listed, nil)
        } catch {
            return await completeStreamFailure(
                ready: ready, route: .near, targetModel: targetModel,
                writer: sink.writer, providerResponded: providerResponded,
                definitePreCharge: definitePreCharge, error: error
            )
        }
    }

    private func sendLocalStream(_ ready: Ready, on connection: any Link, since started: ContinuousClock.Instant) async -> Routed {
        let targetModel = streamTargetModel(ready)
        let extraHeaders = streamExtraHeaders(ready)
        let writer = DoorSSEWriter(
            redactionMap: ready.restoreMap ?? redactionMaps[ready.sessionKey],
            extraHeaders: extraHeaders,
            connection: connection
        )
        let streamID = "chatcmpl-\(UUID().uuidString.prefix(12).lowercased())"
        let createdAt = Int(Date.now.timeIntervalSince1970)
        let liveChatDeltas: Bool = if case .chatCompletions = ready.wire, ready.declaredTools.isEmpty, parts.localStream != nil {
            true
        } else {
            false
        }
        let heartbeat = Task {
            try? await Task.sleep(for: .seconds(8))
            while !Task.isCancelled {
                await writer.writeHeartbeat()
                try? await Task.sleep(for: .seconds(15))
            }
        }
        defer { heartbeat.cancel() }

        let (partialStream, partialCont) = AsyncStream<String>.makeStream(bufferingPolicy: .bufferingNewest(1))
        var consumer: Task<(emitted: String, streamedAny: Bool), Never>?
        if liveChatDeltas {
            let modelName = targetModel ?? "cloak-local"
            consumer = Task {
                var emitted = ""
                var streamedAny = false
                for await snapshot in partialStream {
                    guard !Task.isCancelled else { break }
                    guard snapshot.hasPrefix(emitted), snapshot.count > emitted.count else { continue }
                    let delta = String(snapshot.dropFirst(emitted.count))
                    emitted = snapshot
                    var deltaObj: [String: Any] = ["content": delta]
                    if !streamedAny {
                        deltaObj["role"] = "assistant"
                        streamedAny = true
                        await writer.begin(isJSON: false)
                    }
                    let chunk: [String: Any] = [
                        "id": streamID, "object": "chat.completion.chunk", "created": createdAt,
                        "model": modelName,
                        "choices": [["index": 0, "delta": deltaObj, "finish_reason": NSNull()]],
                    ]
                    if let data = try? JSONSerialization.data(withJSONObject: chunk, options: [.withoutEscapingSlashes]),
                       let line = String(data: data, encoding: .utf8)
                    {
                        try? await writer.accept(Data("data: \(line)\n\n".utf8), provider: "Local AI", failCode: "local_stream_failed")
                    }
                }
                return (emitted, streamedAny)
            }
        }
        defer { partialCont.finish() }

        var providerResponded = false
        let estPromptToks = max(1, ready.body.count / 4)
        let isElephant = estPromptToks >= 200_000
        activeLocalQueueTokens += estPromptToks
        if isElephant { activeLocalElephants += 1 }
        defer {
            activeLocalQueueTokens = max(0, activeLocalQueueTokens - estPromptToks)
            if isElephant { activeLocalElephants = max(0, activeLocalElephants - 1) }
        }
        do throws(Failure) {
            let completion: Data
            do {
                if liveChatDeltas, let streamFn = parts.localStream {
                    completion = try await streamFn(ready.body) { snapshot in partialCont.yield(snapshot) }
                } else {
                    completion = try await parts.localComplete(ready.body)
                }
            } catch is CancellationError {
                heartbeat.cancel()
                partialCont.finish()
                _ = await consumer?.value
                let sentAny = await writer.didSendHeaders
                await finishCancelledStream(
                    ready: ready,
                    sentAny: sentAny,
                    connection: connection,
                    definitePreCharge: true
                )
                return .streamed(ready.listed, nil)
            } catch let f as Failure {
                heartbeat.cancel()
                partialCont.finish()
                _ = await consumer?.value
                throw f
            } catch let err as LocalServerDiscovery.DiscoveryError {
                heartbeat.cancel()
                partialCont.finish()
                _ = await consumer?.value
                if case .clientError(let s, let d) = err { throw Failure(s, "local_client_error", d) }
                logger.error("door local stream failed: \(String(describing: err), privacy: .private)")
                throw Failure(503, "local_failed", err.localizedDescription)
            } catch {
                heartbeat.cancel()
                partialCont.finish()
                _ = await consumer?.value
                logger.error("door local stream failed: \(String(describing: error), privacy: .private)")
                throw Failure(503, "local_failed", error.localizedDescription)
            }
            heartbeat.cancel()
            partialCont.finish()
            let streamState = await consumer?.value ?? (emitted: "", streamedAny: false)
            providerResponded = true

            if streamState.streamedAny {
                let root = (try? JSONSerialization.jsonObject(with: completion) as? [String: Any]) ?? [:]
                let firstChoice = (root["choices"] as? [[String: Any]])?.first ?? [:]
                let msg = (firstChoice["message"] as? [String: Any]) ?? [:]
                let finalModel = (root["model"] as? String) ?? targetModel ?? "cloak-local"
                let finishReason = (firstChoice["finish_reason"] as? String) ?? "stop"
                if let finalText = msg["content"] as? String,
                   finalText.hasPrefix(streamState.emitted),
                   finalText.count > streamState.emitted.count
                {
                    let tail = String(finalText.dropFirst(streamState.emitted.count))
                    let tailChunk: [String: Any] = [
                        "id": streamID, "object": "chat.completion.chunk", "created": createdAt,
                        "model": finalModel,
                        "choices": [["index": 0, "delta": ["content": tail], "finish_reason": NSNull()]],
                    ]
                    if let data = try? JSONSerialization.data(withJSONObject: tailChunk, options: [.withoutEscapingSlashes]),
                       let line = String(data: data, encoding: .utf8)
                    {
                        try? await writer.accept(Data("data: \(line)\n\n".utf8), provider: "Local AI", failCode: "local_stream_failed")
                    }
                }
                var doneChunk: [String: Any] = [
                    "id": streamID, "object": "chat.completion.chunk", "created": createdAt,
                    "model": finalModel,
                    "choices": [["index": 0, "delta": [String: Any](), "finish_reason": finishReason]],
                ]
                if let usage = root["usage"] { doneChunk["usage"] = usage }
                if let data = try? JSONSerialization.data(withJSONObject: doneChunk, options: [.withoutEscapingSlashes]),
                   let line = String(data: data, encoding: .utf8)
                {
                    try? await writer.accept(Data("data: \(line)\n\n".utf8), provider: "Local AI", failCode: "local_stream_failed")
                }
                do {
                    try await writer.accept(Data("data: [DONE]\n\n".utf8), provider: "Local AI", failCode: "local_stream_failed")
                    try await writer.flushEOF(provider: "Local AI", failCode: "local_stream_failed")
                } catch let f as Failure { throw f }
                catch { throw Failure(502, "local_stream_failed", error.localizedDescription) }
                let st = await writer.state()
                await completeStreamSuccess(
                    ready: ready, writer: writer, route: .local, targetModel: targetModel,
                    usageData: st.usageJSON ?? completion, restoredCount: st.restoredCount
                )
                logger.info("door streamed local 200 after \(started.duration(to: .now), privacy: .public)")
                return .streamed(ready.listed, nil)
            }

            var completionData = completion
            if !ready.strictProjectAgent, !ready.declaredTools.isEmpty,
               let compStr = String(data: completionData, encoding: .utf8),
               let healed = try? CloakFFI.healLocalToolCalls(
                   completionJSON: compStr,
                   declaredTools: ready.declaredTools,
                   scanSecrets: ready.scanSecretsOnHeal
               ),
               healed.healedCount > 0 || healed.strippedMarkupCount > 0
            {
                completionData = Data(healed.dataUtf8.utf8)
                if healed.healedCount > 0 { note(ready.listed) { $0.healedToolCalls = healed.healedCount } }
            }
            if let compStr = String(data: completionData, encoding: .utf8),
               let guarded = try? CloakFFI.guardCompletionLoops(completionJSON: compStr), guarded.trimmedTokens > 0
            {
                completionData = Data(guarded.dataUtf8.utf8)
                note(ready.listed) { $0.loopTrimmedTokens = guarded.trimmedTokens }
            }
            if let map = ready.restoreMap ?? redactionMaps[ready.sessionKey], !map.isEmpty {
                let (restored, count) = PrivacyShield.restoreCompletionJSON(completionData, map: map)
                completionData = restored
                if count > 0 {
                    note(ready.listed) {
                        $0.restoredPlaceholderCount = count
                        $0.sentReceipt?.restoredPlaceholderCount = count
                    }
                }
            }
            let parsedUsage = Self.parseTokenUsage(from: completionData)
            if let u = parsedUsage {
                note(ready.listed) { e in
                    e.promptTokens = u.prompt
                    e.completionTokens = u.completion
                    e.cachedPromptTokens = u.cached
                    e.cacheWriteTokens = u.cacheWrite
                    e.cacheHitPercent = u.hitPct
                }
            }
            var response = switch ready.wire {
            case .anthropic(let m): try Anthropic.answer(completionData, requestedModel: m, streaming: true)
            case .responses(let m): try Responses.answer(completionData, requestedModel: m, streaming: true)
            case .legacyCompletions(let m): try Self.translateLegacyCompletionsAnswer(completionData, requestedModel: m, streaming: true)
            case .chatCompletions: try Asked.answer(completionData, streaming: true)
            }
            if let bodyStr = String(data: ready.body, encoding: .utf8) {
                _ = try? CloakFFI.recordAdaptiveTurn(
                    requestJSON: bodyStr,
                    route: MacRoute.local.rustWireName,
                    model: targetModel ?? ready.effectiveModel,
                    turnKind: ready.turnKind,
                    appID: ready.app.uuidString,
                    sessionID: ready.sessionKey.session,
                    effectiveEffort: ready.effectiveEffort,
                    keptLeanTools: ready.keptLeanTools
                )
            }
            parts.onRailOutcome(.local, targetModel, true, nil, false)
            if await writer.didSendHeaders {
                await writer.writeRawSSEAndFinish(response.body)
                logger.info("door streamed local heartbeat 200 after \(started.duration(to: .now), privacy: .public)")
                return .streamed(ready.listed, nil)
            }
            if let pct = parsedUsage?.hitPct { response.headers.append(("X-Cloak-Prompt-Cache-Hit-Pct", String(pct))) }
            response.headers.append(contentsOf: extraHeaders)
            return .sent(ready.listed, .success(response))
        } catch {
            return await completeStreamFailure(
                ready: ready, route: .local, targetModel: targetModel,
                writer: writer, providerResponded: providerResponded,
                definitePreCharge: true, error: error
            )
        }
    }

    // The ledger can suspend. Reserve against the latest persisted app policy before dispatch.
    private func reserveTempoAllowance(app: UUID, expected: UUID?, maximum: UInt64) throws(Failure) {
        if let agent = boundlessAgents[app] {
            let current = agent.app.policy.tempoAllowance
            guard current?.id == expected else {
                throw Failure(409, "budget_changed", "The Tempo budget changed. Review it in Cloak.")
            }
            guard let current else { return }
            guard maximum <= current.remaining else {
                throw Failure(402, "budget_limit_exceeded", "This request exceeds the remaining Tempo budget.")
            }
            boundlessAgents[app]?.app.policy.tempoAllowance?.remaining = current.remaining - maximum
            return
        }
        let current = apps.first { $0.id == app }?.policy.tempoAllowance
        guard current?.id == expected else {
            throw Failure(409, "budget_changed", "The Tempo budget changed. Review it in Cloak.")
        }
        guard let current else { return }
        guard maximum <= current.remaining else {
            throw Failure(402, "budget_limit_exceeded", "This request exceeds the remaining Tempo budget. Review Rules in Cloak.")
        }
        guard updateAppPolicy(app, { $0.tempoAllowance?.remaining = current.remaining - maximum }) else {
            throw Failure(503, "spend_ledger_persistence_failed", "Cloak couldn’t save the Tempo budget.")
        }
    }

    // An interruption or missing voucher leaves the maximum counted. A replaced budget is independent.
    private func reconcileTempoAllowance(_ ready: Ready, charged: UInt64) {
        guard let id = ready.tempoAllowanceID else { return }
        if let budget = boundlessAgents[ready.app]?.app.policy.tempoAllowance, budget.id == id {
            let available = budget.remaining.saturatingAdd(ready.estimatedMaxMicroUSD)
            let remaining = available > charged ? available - charged : 0
            boundlessAgents[ready.app]?.app.policy.tempoAllowance?.remaining = min(remaining, budget.limit)
            return
        }
        guard let budget = apps.first(where: { $0.id == ready.app })?.policy.tempoAllowance, budget.id == id else { return }
        let available = budget.remaining.saturatingAdd(ready.estimatedMaxMicroUSD)
        let remaining = available > charged ? available - charged : 0
        updateAppPolicy(ready.app) { $0.tempoAllowance?.remaining = min(remaining, budget.limit) }
    }

    private func settleReservation(ready: Ready, reservationID: UUID, completion: Data, tempoVoucherDeltaMicroUSD: UInt64?, surplusBuyerCostMicro: UInt64? = nil) async {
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
        case .boundlessX402: return
        case .venice(let pays):
            if let rep = VeniceCost.parse(fromCompletionJSON: completion) {
                await commitSettled(rep.totalComputeMicroUSD ?? 0, source: .reported, diem: rep.diemMicroUnits, usd: rep.usdMicroUnits, receipt: .forVeniceCompletion(pays: pays, usageCost: rep, promptTokens: nil, answerTokens: nil), detail: "\(rep.formattedSummary) (reserved up to \(resStr)).")
            } else {
                await commitEstOrUnres(pays == .key ? .accountCredit : .walletPayment, rail: nil, noteFn: { "Estimated \($0) compute value from token counts (Venice omitted cost)." }, detailFn: { "Estimated \($0) compute usage (Venice omitted cost; reserved up to \(resStr))." },
                                       unres: .unresolvedVenice(pays: pays, reason: "provider omitted cost and token counts"), unresDetail: "Usage unknown — Venice omitted cost and token counts (conservatively counted up to \(resStr)).")
            }
        case .wallet:
            if let d = tempoVoucherDeltaMicroUSD, d > 0 {
                reconcileTempoAllowance(ready, charged: d)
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
            if let buyer = surplusBuyerCostMicro {
                let s = ArcUSDC(microUnits: buyer).formattedUSD
                await commitSettled(buyer, source: .reported, receipt: .forSurplusCompletion(pays: .wallet, buyerCostMicro: buyer, promptTokens: nil, answerTokens: nil), detail: "\(s) reported by Surplus (reserved up to \(resStr)).")
            } else {
                await commitEstOrUnres(.walletPayment, rail: "Surplus · Base USDC x402 / Key", noteFn: { "Estimated \($0) compute value from Surplus token counts." }, detailFn: { "Estimated \($0) compute usage on Surplus (reserved up to \(resStr))." },
                                       unres: .unresolvedSurplus(reason: "provider omitted token counts"), unresDetail: "Usage unknown — Surplus omitted token counts (conservatively counted up to \(resStr)).")
            }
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
        if !isAmbiguous { reconcileTempoAllowance(ready, charged: 0) }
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
                case .boundlessX402: break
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

    public nonisolated static func isDefinitePreChargeCode(_ code: String, status: Int? = nil) -> Bool {
        if let status, [400, 401, 402, 403, 404, 422, 429, 501].contains(status) { return true }
        return [
            "no_funds", "no_wallet", "model_not_found", "model_unavailable", "capability_unsupported",
            "offline_session", "offline_session_enforced", "security_profile_blocked", "wallet_terms_required",
            "network_not_allowed", "invalid_request", "disallowed_url", "budget_limit_exceeded",
            "venice_topup_pending", "chutes_e2ee_not_configured", "tor_required", "redirect_refused",
            "disallowed_provider_origin", "provider_not_configured", "keychain_error", "profile_blocked", "provider_connect_failed",
            "provider_unavailable", "engy_no_eligible_worker", "chutes_attestation_failed",
            "orbio_tor_not_qualified", "orbio_worker_unavailable", "orbio_trust_policy_outdated",
            "orbio_broker_blocked", "orbio_not_connected", "orbio_scope_required", "orbio_profile_blocked",
            "orbio_incognito_unavailable", "orbio_gateway_unavailable",
            "opengradient_not_configured", "opengradient_tor_not_qualified",
            "opengradient_wallet_missing", "opengradient_payment_pending",
            "opengradient_payment_error", "opengradient_registry_error",
            "opengradient_disallowed_url", "opengradient_unsupported_request",
            "pearl_profile_blocked", "pearl_not_configured", "pearl_residency_mismatch",
            "pearl_redirect_refused", "pearl_unauthorized", "pearl_credit_exhausted",
            "pearl_model_not_found", "pearl_bad_request", "pearl_rate_limited",
            "pearl_spend_cap_exceeded", "pearl_tor_required", "pearl_schema_invalid",
            "pearl_unsupported_control",
        ].contains(code)
    }

    public nonisolated static func isDefinitePreChargeFailure(_ error: Failure) -> Bool {
        isDefinitePreChargeCode(error.code, status: error.status)
    }

    public nonisolated static func safeMicroUSD(tokens: Int, ratePerMillion: Double) -> UInt64 {
        guard tokens > 0, ratePerMillion.isFinite, ratePerMillion > 0 else { return 0 }
        let p = ceil(Double(tokens) * ratePerMillion)
        return (!p.isFinite || p >= Double(UInt64.max)) ? .max : UInt64(p)
    }
    internal nonisolated static func planSpendAndCapOutput(body: Data, pricing: ModelPricing?, fallbackMinMicroUSD: UInt64, policyEnabled: Bool, effectiveCapMicroUSD: UInt64) -> (body: Data, estimatedMaxMicroUSD: UInt64) {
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
                let safeOutRate = (outRate.isFinite && outRate > 0.01) ? outRate : 0.01
                let raw = floor(Double(effectiveCapMicroUSD - inCost) / safeOutRate)
                let aff = (!raw.isFinite || raw >= 16_384) ? 16_384 : Int(max(0, raw))
                if aff >= minAllowedOutputTokens {
                    let capped = min(aff, 16_384); root["max_tokens"] = capped
                    let cb = (try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes])) ?? body
                    return (cb, max(fallbackMinMicroUSD, protoCap, inCost.saturatingAdd(safeMicroUSD(tokens: capped, ratePerMillion: outRate))))
                }
            }
            return (body, max(fallbackMinMicroUSD, protoCap, inCost.saturatingAdd(safeMicroUSD(tokens: minAllowedOutputTokens, ratePerMillion: outRate)), effectiveCapMicroUSD.saturatingAdd(1)))
        }
        return (body, max(fallbackMinMicroUSD, protoCap, inCost.saturatingAdd(safeMicroUSD(tokens: defaultUnboundedOutputTokens, ratePerMillion: outRate))))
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
        let cached = (details?["cached_tokens"] as? Int) ?? (u["cache_read_input_tokens"] as? Int) ?? (u["input_cache_read"] as? Int)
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
    internal nonisolated static func estimatedMicroUSDFromUsage(from completion: Data, pricing: ModelPricing?) -> UInt64? {
        guard let u = (try? JSONSerialization.jsonObject(with: completion) as? [String: Any])?["usage"] as? [String: Any] else { return nil }
        let inp = (u["prompt_tokens"] as? Int) ?? (u["input_tokens"] as? Int) ?? 0
        let out = (u["completion_tokens"] as? Int) ?? (u["output_tokens"] as? Int) ?? 0
        guard inp > 0 || out > 0 else { return nil }
        let inMicro = safeMicroUSD(tokens: inp, ratePerMillion: pricing?.inputPerMillionUSD ?? fallbackInputPerMillionUSD)
        let outMicro = safeMicroUSD(tokens: out, ratePerMillion: pricing?.outputPerMillionUSD ?? fallbackOutputPerMillionUSD)
        return max(1, inMicro.saturatingAdd(outMicro))
    }
    private nonisolated static func modelPricing(in list: Data, for modelID: String) -> ModelPricing? {
        guard let m = ((try? JSONSerialization.jsonObject(with: list) as? [String: Any])?["data"] as? [[String: Any]])?.first(where: { ($0["id"] as? String) == modelID }) else { return nil }
        let cap: UInt64? = (m["oaRequestLimitMicroUsd"] as? UInt64) ?? (m["oaRequestLimitMicroUsd"] as? Int).flatMap { $0 > 0 ? UInt64($0) : nil } ?? (m["oaRequestLimitMicroUsd"] as? String).flatMap(UInt64.init)
        var inp: Double?, out: Double?
        if let p = m["pricing"] as? [String: Any] {
            if let v = doubleValue(p["input"]), v.isFinite, v >= 0 { inp = v }
            if let v = doubleValue(p["output"]), v.isFinite, v >= 0 { out = v }
            if inp == nil, let v = doubleValue(p["prompt"]), v.isFinite, v >= 0 { inp = v * 1_000_000.0 }
            if out == nil, let v = doubleValue(p["completion"]), v.isFinite, v >= 0 { out = v * 1_000_000.0 }
        }
        return (cap != nil || inp != nil || out != nil) ? ModelPricing(protocolCapMicroUSD: cap, inputPerMillionUSD: inp, outputPerMillionUSD: out) : nil
    }
    private nonisolated static func doubleValue(_ raw: Any?) -> Double? {
        let val = (raw as? Double) ?? (raw as? Int).map(Double.init) ?? (raw as? String).flatMap(Double.init)
        return val.flatMap { $0.isFinite ? $0 : nil }
    }
    private nonisolated static func translateLegacyCompletionsRequest(_ body: [UInt8]) throws(Failure) -> (openAIBytes: [UInt8], requestedModel: String) {
        guard let obj = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any] else {
            throw .invalid("The body must be a JSON object.")
        }
        guard let model = (obj["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty else {
            throw .invalid("model is required.")
        }
        let promptText: String
        if let s = obj["prompt"] as? String {
            promptText = s
        } else if let arr = obj["prompt"] as? [String], !arr.isEmpty {
            promptText = arr.joined(separator: "\n")
        } else {
            throw .invalid("prompt must be a non-empty string or array of strings.")
        }
        var chat: [String: Any] = [
            "model": model,
            "messages": [["role": "user", "content": promptText]],
        ]
        for key in ["stream", "temperature", "top_p", "max_tokens", "stop", "seed", "presence_penalty", "frequency_penalty", "n"] {
            if let val = obj[key] { chat[key] = val }
        }
        guard let encoded = try? JSONSerialization.data(withJSONObject: chat, options: [.withoutEscapingSlashes]) else {
            throw .invalid("Could not encode /v1/completions request.")
        }
        return (Array(encoded), model)
    }
    private nonisolated static func translateLegacyCompletionsAnswer(_ completion: Data, requestedModel: String, streaming: Bool) throws(Failure) -> HTTPResponse {
        guard let root = try? JSONSerialization.jsonObject(with: completion) as? [String: Any] else { throw Self.unreadable }
        let choices = (root["choices"] as? [[String: Any]]) ?? []
        let first = choices.first ?? [:]
        let text = ((first["message"] as? [String: Any])?["content"] as? String) ?? (first["text"] as? String) ?? ""
        let finishReason = (first["finish_reason"] as? String) ?? "stop"
        var payload: [String: Any] = [
            "id": (root["id"] as? String) ?? "cmpl-\(UUID().uuidString.prefix(12))",
            "object": "text_completion",
            "created": (root["created"] as? Int) ?? Int(Date.now.timeIntervalSince1970),
            "model": (root["model"] as? String) ?? requestedModel,
            "choices": [["text": text, "index": 0, "finish_reason": finishReason]],
        ]
        if let usage = root["usage"] { payload["usage"] = usage }
        guard let json = try? JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes]) else { throw Self.unreadable }
        if streaming {
            let line = String(data: json, encoding: .utf8) ?? "{}"
            let sse = Data("data: \(line)\n\ndata: [DONE]\n\n".utf8)
            return HTTPResponse(status: 200, headers: [("Content-Type", "text/event-stream; charset=utf-8")], body: sse)
        }
        return HTTPResponse(status: 200, body: json)
    }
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
