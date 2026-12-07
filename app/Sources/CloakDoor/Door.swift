import CloakChat
import CloakControl
import CloakSupervisor
import CryptoKit
import Foundation
import Network
import Observation
import os

/// Per-app routing, project, pause, and deterministic spending rules for one
/// Connected App. Persisted alongside the app inside Cloak's sealed `agents` file.
public struct AgentAppPolicy: Codable, Sendable, Equatable {
    /// Destination override (`nil` = inherit "Default for all apps").
    public var route: Door.MacRoute?
    /// Optional model ID override scoped to this app (`nil` = inherit default / requested model).
    public var modelOverride: String?
    /// Optional explicitly configured fallback routes when the primary route is unavailable.
    public var allowedAlternatives: [Door.MacRoute]
    /// Optional per-app daily spending cap in micro-USD (`$1.00 = 1_000_000`).
    public var dailyLimitMicroUSD: UInt64?
    /// Optional per-app calendar-month spending cap in micro-USD (`$1.00 = 1_000_000`).
    public var monthlyLimitMicroUSD: UInt64?
    /// Optional per-app per-request spending cap in micro-USD.
    public var perRequestLimitMicroUSD: UInt64?
    /// Optional Saved Project Profile ID scoped to this app for private terms & context.
    public var projectID: UUID?
    /// Per-app pause state scoped to this app's requests through Cloak.
    public var isPaused: Bool

    public var pinnedToMenuBar = false
    /// Overrides cloud destinations and fallbacks without losing the app's saved rules.
    public var localOnly = false

    public static let `default` = AgentAppPolicy()

    public init(
        route: Door.MacRoute? = nil,
        modelOverride: String? = nil,
        allowedAlternatives: [Door.MacRoute] = [],
        dailyLimitMicroUSD: UInt64? = nil,
        monthlyLimitMicroUSD: UInt64? = nil,
        perRequestLimitMicroUSD: UInt64? = nil,
        projectID: UUID? = nil,
        isPaused: Bool = false
    ) {
        self.route = route
        self.modelOverride = modelOverride
        self.allowedAlternatives = allowedAlternatives
        self.dailyLimitMicroUSD = dailyLimitMicroUSD
        self.monthlyLimitMicroUSD = monthlyLimitMicroUSD
        self.perRequestLimitMicroUSD = perRequestLimitMicroUSD
        self.projectID = projectID
        self.isPaused = isPaused
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            route: try values.decodeIfPresent(Door.MacRoute.self, forKey: .route),
            modelOverride: try values.decodeIfPresent(String.self, forKey: .modelOverride),
            allowedAlternatives: try values.decode([Door.MacRoute].self, forKey: .allowedAlternatives),
            dailyLimitMicroUSD: try values.decodeIfPresent(UInt64.self, forKey: .dailyLimitMicroUSD),
            monthlyLimitMicroUSD: try values.decodeIfPresent(UInt64.self, forKey: .monthlyLimitMicroUSD),
            perRequestLimitMicroUSD: try values.decodeIfPresent(UInt64.self, forKey: .perRequestLimitMicroUSD),
            projectID: try values.decodeIfPresent(UUID.self, forKey: .projectID),
            isPaused: try values.decode(Bool.self, forKey: .isPaused))
        pinnedToMenuBar = try values.decodeIfPresent(Bool.self, forKey: .pinnedToMenuBar) ?? false
        localOnly = try values.decodeIfPresent(Bool.self, forKey: .localOnly) ?? false
    }
}

/// One app given a pass to the door. The pass itself is shown once, when the
/// app is added, and never kept: only its SHA-256.
public struct AgentApp: Codable, Sendable, Identifiable, Equatable {
    public let id: UUID
    public let name: String
    public let added: Date
    let fingerprint: Data
    public internal(set) var requests = 0
    public internal(set) var lastUsed: Date?
    public internal(set) var policy = AgentAppPolicy.default

    public func matches(apiKey: String) -> Bool {
        Pass.same(fingerprint, Pass.fingerprint(apiKey))
    }

    private enum CodingKeys: String, CodingKey {
        case id, name, added, fingerprint, requests, lastUsed, policy
    }

    init(
        id: UUID,
        name: String,
        added: Date,
        fingerprint: Data,
        requests: Int = 0,
        lastUsed: Date? = nil,
        policy: AgentAppPolicy = .default
    ) {
        self.id = id
        self.name = name
        self.added = added
        self.fingerprint = fingerprint
        self.requests = requests
        self.lastUsed = lastUsed
        self.policy = policy
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(UUID.self, forKey: .id)
        name = try container.decode(String.self, forKey: .name)
        added = try container.decode(Date.self, forKey: .added)
        fingerprint = try container.decode(Data.self, forKey: .fingerprint)
        requests = try container.decodeIfPresent(Int.self, forKey: .requests) ?? 0
        lastUsed = try container.decodeIfPresent(Date.self, forKey: .lastUsed)
        policy = try container.decodeIfPresent(AgentAppPolicy.self, forKey: .policy) ?? .default
    }
}

/// One chat request at the door, for the Connected Apps window: who sent it,
/// its destination/model, replacements, spending/status, immutable "What Cloak sent"
/// receipt (for cloud requests), and, while it is among the newest `Door.latest`,
/// each user message as the app wrote it and as Cloak sent it. In memory only.
public struct AgentRequest: Identifiable, Sendable {
    public enum Sender: Equatable, Sendable {
        /// An app on this Mac, by its id.
        case app(UUID)
        /// The owner's agent in the guest.
        case agent
    }

    public enum Stage: Equatable, Sendable {
        case rewording
        case sending
        case answered
        /// In the plain words the request was answered with.
        case stopped(String)
        /// The app went before its answer: before the request was sent,
        /// and nothing was paid; or after, when it was paid for and its
        /// answer went unread.
        case left(paid: Bool)
    }

    /// One user message's text as the app wrote it, and the text Cloak sent
    /// in its place; a message of several text parts, each part on lines of
    /// its own.
    public struct Message: Sendable {
        public let written: String
        public let sent: String
    }

    public let id = UUID()
    public let sender: Sender
    public let started = Date.now
    private let clock = ContinuousClock.now
    /// Resolved route used for this request (local vs cloud provider).
    public internal(set) var route: Door.MacRoute?
    /// Human-readable destination (e.g. `"NEAR · Qwen3.8-27B"` or `"On this Mac · Inkling 2 Mini"`).
    public internal(set) var destination: String?
    /// Once the request has been read.
    public internal(set) var model: String?
    /// The user messages that went reworded, once every one has.
    public internal(set) var reworded: Int?
    /// Sensitive entities masked with reversible aliases before leaving this Mac.
    public internal(set) var shielded: Int?
    /// Recognized placeholders restored locally in the assistant reply.
    public internal(set) var restoredPlaceholderCount: Int = 0
    /// Detected credential kinds when the secret check blocked this request before sending.
    public internal(set) var blockedSecret: String?
    /// Non-nil when Smart masking was unavailable and this request either blocked or ran in explicit regex-only degraded mode.
    public internal(set) var privacyDegraded: String?
    /// Reserved spend ceiling while in flight (micro-USD), if wallet-billed.
    public internal(set) var reservedMicroUSD: UInt64?
    /// Settled or conservatively committed spend (micro-USD), once finished.
    public internal(set) var chargedMicroUSD: UInt64?
    /// Spend ledger status for wallet-billed requests.
    public internal(set) var spendStatus: SpendReceipt.Status?
    /// Active project profile name applied to this request, if any.
    public internal(set) var projectName: String?
    /// Immutable "What Cloak sent" receipt captured at dispatch (in memory only).
    public internal(set) var sentReceipt: SentCloudReceipt?
    public internal(set) var stage = Stage.rewording
    /// Once it is answered or stopped.
    public internal(set) var took: Duration?
    /// Each user message with text, in the order the app sent them, once
    /// every one is reworded and while the request is among the newest
    /// `Door.latest`; otherwise none.
    public internal(set) var messages: [Message] = []

    mutating func end(_ stage: Stage) {
        self.stage = stage
        took = clock.duration(to: .now)
    }
}

/// The apps, sealed in one owner-only file with ChaChaPoly under the
/// conversations' key, as `DepositStore` keeps the deposit.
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
    /// 32 random bytes, as "cloak-" and hex.
    static func make() -> String {
        "cloak-" + SymmetricKey(size: .bits256).withUnsafeBytes { bytes in bytes.map { String(format: "%02x", $0) }.joined() }
    }

    static func fingerprint(_ pass: some StringProtocol) -> Data {
        Data(SHA256.hash(data: Data(pass.utf8)))
    }

    /// Equal, in a time that does not depend on where they differ.
    static func same(_ a: Data, _ b: Data) -> Bool {
        a.count == b.count && zip(a, b).reduce(0) { $0 | ($1.0 ^ $1.1) } == 0
    }
}

/// The door: the owner's other apps on this Mac send chat requests in
/// OpenAI's shape to one address, 127.0.0.1 only, each with a pass of its
/// own, and each request goes on as a V chat's does: every user message
/// reworded on this Mac (`Memory`), then paid through zkAPI by the guest's
/// payer, behind any of Chat's own (`PayQueue`, rank `door`; decision 24 in
/// docs/plan.md). The owner's agent in the guest sends its requests the same
/// way, from the guest's door port, each conversation with a box pass of its
/// own (`pass(for:paying:)`, decision 12), and each paid as its chat is: a
/// V chat's through the payer, a Private Cloud chat's through the guest's
/// sender, Tor and the one Tempo wallet (decisions 10, 25 and 26).
/// Open only while Cloak is Running. No message's text is logged or written
/// to disk: an app's requests are counted, and its last one timed, and the
/// latest chat requests are listed with their counts and times, the newest
/// `latest` of them with each user message as written and as sent, in
/// memory only until Cloak quits.
@MainActor
@Observable
public final class Door {
    public enum State: Equatable, Sendable {
        case closed
        case open
        /// It could not open.
        case refused(Refusal)
    }

    /// Why the door could not open.
    public enum Refusal: Equatable, Sendable {
        /// The apps' file could not be read, so no pass could be checked.
        case appsUnread
        /// Another app holds this port.
        case portTaken(UInt16)
        /// The address could not be opened, for any other reason.
        case address
    }

    /// Interactive prompt delivered when `CloakDoor`'s secret check catches
    /// credentials or private keys in a Connected App request.
    public struct TripwirePrompt: Identifiable, Sendable, Equatable {
        public let id: UUID
        public let appName: String
        public let destination: String
        public let secretKinds: [String]
        public let canRerouteLocal: Bool
        public let timeoutSeconds: TimeInterval

        public init(
            id: UUID = UUID(),
            appName: String,
            destination: String,
            secretKinds: [String],
            canRerouteLocal: Bool,
            timeoutSeconds: TimeInterval = 8
        ) {
            self.id = id
            self.appName = appName
            self.destination = destination
            self.secretKinds = secretKinds
            self.canRerouteLocal = canRerouteLocal
            self.timeoutSeconds = timeoutSeconds
        }
    }

    /// Decision returned by the interactive Privacy Tripwire HUD (or fail-closed `.block`).
    public enum TripwireDecision: Sendable, Equatable {
        case block
        case scrubAndSend
        case rerouteLocal
    }

    /// Optional interactive hook called when a Mac Connected App triggers the
    /// secret check. When nil (headless/CLI/disabled), Door fails closed immediately.
    @ObservationIgnored public var onSecretTripwire: (@MainActor (TripwirePrompt) async -> TripwireDecision)?

    /// Where Mac apps connected through `CloakDoor` route their requests.
    public enum MacRoute: String, Codable, CaseIterable, Identifiable, Equatable, Hashable, Sendable {
        case local
        case near
        case venice
        case surplus
        case tempo
        case zkapi

        public var id: Self { self }

        public var isCloud: Bool { self != .local }

        public var providerName: String {
            switch self {
            case .local: "Local"
            case .near: "NEAR AI"
            case .venice: "Venice"
            case .surplus: "Surplus"
            case .tempo: "Boundless"
            case .zkapi: "Anon Inference"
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

        /// True for routes that bill against Cloak's local wallet & SpendLedger.
        public var usesSpendLedger: Bool {
            switch self {
            case .zkapi, .tempo, .venice, .surplus: true
            case .local, .near: false
            }
        }
    }

    /// What the door works with: in the app, the supervisor's and the
    /// keychain's.
    public struct Parts: Sendable {
        let reword: @Sendable ([String]) async throws(RewriteStop) -> [String]
        /// The one way to the guest's payer, shared with Chat.
        let queue: PayQueue
        let exchange: Exchange
        /// The wallet's address; nil when there is none.
        let wallet: @Sendable () async throws -> String?
        let key: Remote.Key
        /// The conversations' key, found, or made when there is none.
        let sealing: @Sendable () async throws -> SymmetricKey?
        /// How Mac apps connected through the door route (`local`, `near`, `venice`, `tempo`, or `zkapi`).
        let macRoute: @Sendable () -> MacRoute
        /// Optional fail-closed Security Profile check; returns a plain-English refusal if `route` is disallowed.
        let routeAllowed: @Sendable (MacRoute) -> String?
        /// OpenAI `/v1/models` JSON returned when `macRoute() == .local`.
        let localModels: @Sendable () async throws -> Data
        /// Executes an OpenAI `/v1/chat/completions` JSON request locally on this Mac when `macRoute() == .local`.
        let localComplete: @Sendable (Data) async throws -> Data
        /// OpenAI `/v1/models` JSON returned when `macRoute() == .near`.
        let nearModels: @Sendable () async throws -> Data
        /// Executes an OpenAI `/v1/chat/completions` JSON request through NEAR AI when `macRoute() == .near`.
        let nearComplete: @Sendable (Data) async throws -> Data
        /// OpenAI `/v1/models` JSON returned when `macRoute() == .venice`.
        let veniceModels: @Sendable () async throws -> Data
        /// Executes an OpenAI `/v1/chat/completions` JSON request through Venice when `macRoute() == .venice`.
        let veniceComplete: @Sendable (Data, String) async throws -> Data
        /// Which Venice billing route is active (`.key` account credits vs `.wallet` Base USDC x402).
        let venicePays: @Sendable () -> VeniceChat.Pays
        /// Preferred Venice model ID when mapping an unknown Claude/OpenAI alias on `.venice`.
        let preferredVeniceModel: @Sendable () -> String?
        /// OpenAI `/v1/models` JSON returned when `macRoute() == .surplus`.
        let surplusModels: @Sendable () async throws -> Data
        /// Executes an OpenAI `/v1/chat/completions` JSON request through Surplus Intelligence when `macRoute() == .surplus`.
        let surplusComplete: @Sendable (Data, String) async throws -> Data
        /// Preferred Surplus model ID when mapping an unknown alias on `.surplus`.
        let preferredSurplusModel: @Sendable () -> String?
        /// Preferred default model ID for a payment rail when an Anthropic
        /// client sends a Claude alias the provider does not list verbatim.
        let preferredModel: @Sendable (Payment) -> String?
        /// Optional user-configured model ID that overrides the requested model
        /// for Mac apps when listed by the provider.
        let forcedModel: @Sendable () -> String?
        /// Deterministic local spending ledger enforcing budgets outside the LLM.
        let spendLedger: SpendLedger
        /// Current spending policy snapshot read before each Mac app payment.
        let spendPolicy: @Sendable () -> SpendPolicy
        /// Conservative per-request max spend estimate (micro-USD) reserved before send.
        let requestMaxMicroUSD: @Sendable (Payment) -> UInt64
        /// Pre-send Firewall policy (secret check + reversible alias masking).
        let privacyPolicy: @Sendable () -> PrivacyShieldPolicy
        /// Optional project-scoped Firewall resolver (`projectID` from `AgentAppPolicy`).
        let privacyPolicyForProject: @Sendable (UUID?) -> (policy: PrivacyShieldPolicy, projectName: String?)
        /// Human-readable transport summary for receipts ("What Cloak sent").
        let routeTransportDescription: @Sendable (MacRoute) -> String
        /// Whether opt-in `User-Agent: Cloak` attribution is enabled for Boundless requests.
        let boundlessAttribution: @Sendable () -> Bool
        /// Optional on-device neural PII detector (`NewmeanPII`) invoked when `privacyPolicy().neuralPII == true`.
        let neuralDetector: NeuralSpanDetector?
        /// Optional opt-in Smart Private Router auto-failover rails ordered by preset & runtime health.
        let autoFailoverRoutes: @Sendable (MacRoute) -> [MacRoute]
        /// Optional callback recording live rail success/failure for `SmartRouterHealthTracker`.
        let onRailOutcome: @Sendable (MacRoute, Bool, String?) -> Void
        /// Resolves the fresh local-only personal knowledge snapshot for an authenticated Connected App
        /// (passing the app's optional bound `projectID` so project isolation is strictly preserved).
        let contextProvider: @Sendable (UUID?) -> LocalContextSnapshot

        public init(
            reword: @escaping @Sendable ([String]) async throws(RewriteStop) -> [String], queue: PayQueue,
            exchange: @escaping Exchange, wallet: @escaping @Sendable () async throws -> String?, key: @escaping Remote.Key,
            sealing: @escaping @Sendable () async throws -> SymmetricKey?,
            macPayment: @escaping @Sendable () -> Payment = { .zkapi },
            macRoute: (@Sendable () -> MacRoute)? = nil,
            routeAllowed: @escaping @Sendable (MacRoute) -> String? = { _ in nil },
            localModels: @escaping @Sendable () async throws -> Data = {
                Data(#"{"object":"list","data":[{"id":"cloak-local"}]}"#.utf8)
            },
            localComplete: (@Sendable (Data) async throws -> Data)? = nil,
            nearModels: @escaping @Sendable () async throws -> Data = {
                Data(#"{"object":"list","data":[{"id":"Qwen/Qwen3.8-27B","object":"model","owned_by":"near-ai"}]}"#.utf8)
            },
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
            self.reword = reword
            self.queue = queue
            self.exchange = exchange
            self.wallet = wallet
            self.key = key
            self.sealing = sealing
            self.macRoute = macRoute ?? {
                switch macPayment() {
                case .zkapi: .zkapi
                case .tempo: .tempo
                case .venice: .venice
                }
            }
            self.routeAllowed = routeAllowed
            self.localModels = localModels
            self.localComplete = localComplete ?? { _ in
                throw Failure(503, "local_unavailable", "Local inference is not configured for Connected Apps.")
            }
            self.nearModels = nearModels
            self.nearComplete = nearComplete ?? { _ in
                throw Failure(503, "near_unavailable", "NEAR AI is not set up for Connected Apps.")
            }
            self.veniceModels = veniceModels ?? {
                throw Failure(503, "venice_unavailable", "Venice AI is not configured for Connected Apps.")
            }
            self.veniceComplete = veniceComplete ?? { _, _ in
                throw Failure(503, "venice_unavailable", "Venice AI is not configured for Connected Apps.")
            }
            self.venicePays = venicePays
            self.preferredVeniceModel = preferredVeniceModel
            self.surplusModels = surplusModels ?? {
                throw Failure(503, "surplus_unavailable", "Surplus Intelligence is not configured for Connected Apps.")
            }
            self.surplusComplete = surplusComplete ?? { _, _ in
                throw Failure(503, "surplus_unavailable", "Surplus Intelligence is not configured for Connected Apps.")
            }
            self.preferredSurplusModel = preferredSurplusModel
            self.preferredModel = preferredModel
            self.forcedModel = forcedModel
            self.spendLedger = spendLedger
            self.spendPolicy = spendPolicy
            self.requestMaxMicroUSD = requestMaxMicroUSD
            self.privacyPolicy = privacyPolicy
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
            self.boundlessAttribution = boundlessAttribution
            self.neuralDetector = neuralDetector
            self.autoFailoverRoutes = autoFailoverRoutes
            self.onRailOutcome = onRailOutcome
            self.contextProvider = contextProvider
        }
    }

    public private(set) var state = State.closed
    /// In the order they were added.
    public private(set) var apps: [AgentApp] = []
    /// The apps could not be read, or a change to them not kept.
    public private(set) var problem: String?
    /// The latest chat requests, newest first, at most 200. In memory only,
    /// never on disk or in the log, and kept until Cloak quits. Only the
    /// newest `latest` keep their messages' texts.
    public private(set) var requests: [AgentRequest] = []
    /// Live local spending totals and recent privacy-safe receipts.
    public private(set) var spendSnapshot: SpendSnapshot = .empty
    /// The requests the Agents window lists, newest first, and the only
    /// ones that keep their messages' texts.
    public static let latest = 20
    /// The port taken at the last open or move, until the door closes.
    private var opened: UInt16?

    private enum Access {
        case unread
        /// A single coalesced load in flight so concurrent `load()` callers
        /// share one Keychain/disk read instead of racing.
        case loading(Task<Void, Never>)
        /// The key is there once there is a file of apps.
        case read(SymmetricKey?)
        case failed
    }

    @ObservationIgnored private var access = Access.unread
    @ObservationIgnored private let file: URL
    @ObservationIgnored private let walletFolder: URL
    @ObservationIgnored private let parts: Parts
    /// The one port, on 127.0.0.1 only, asked at each open: in the app, the
    /// Settings window's.
    @ObservationIgnored private let chosen: () -> UInt16
    @ObservationIgnored private var listener: NWListener?
    /// Callers awaiting `open()`'s transition out of `.closed` to `.open` or `.refused`.
    @ObservationIgnored private var openWaiters: [CheckedContinuation<Void, Never>] = []
    /// Result of a live loopback `/v1/models` connection check from Connected Apps.
    public struct ConnectionCheck: Equatable, Sendable {
        public let ok: Bool
        public let summary: String
        public let modelCount: Int
        public let latencyMs: Int?

        public init(ok: Bool, summary: String, modelCount: Int = 0, latencyMs: Int? = nil) {
            self.ok = ok
            self.summary = summary
            self.modelCount = modelCount
            self.latencyMs = latencyMs
        }
    }

    /// Persistent Connected Apps pause state at the common request-admission gate.
    /// Stops new Connected Apps requests through Cloak and cancels queued/preparing requests
    /// independently of whether Tor is running; requests already sent may still complete.
    public private(set) var isPaused = false

    /// Active cancellation hooks for Mac Connected Apps requests still in `.preparing`
    /// (queued/rewording before dispatch) so pausing globally or per-app cancels them immediately without charging.
    @ObservationIgnored private var preparingCancels: [UUID: (app: UUID, cancel: () -> Void, blockCloud: () -> Void)] = [:]

    /// Pauses or resumes Connected Apps request admission globally.
    public func setPaused(_ paused: Bool) {
        guard isPaused != paused else { return }
        isPaused = paused
        if paused {
            let pending = Array(preparingCancels.values)
            preparingCancels.removeAll()
            for entry in pending {
                entry.cancel()
            }
            logger.notice("connected apps paused; cancelled \(pending.count, privacy: .public) queued request(s)")
        } else {
            logger.notice("connected apps resumed")
        }
    }

    /// Resolves the active primary route for `app` (its explicit per-app route or the global default).
    public func effectiveRoute(for app: AgentApp) -> MacRoute {
        app.policy.localOnly ? .local : (app.policy.route ?? parts.macRoute())
    }

    /// The first cloud destination allowed by this app's stored rules and the security profile.
    /// Independent of the menu switch so its saved destination survives switching off.
    public func configuredCloudRoute(for app: AgentApp) -> MacRoute? {
        let primary = app.policy.route ?? parts.macRoute()
        return configuredRoutes(primary: primary, policy: app.policy).first { $0.isCloud && parts.routeAllowed($0) == nil }
    }

    /// Updates and persists `AgentAppPolicy` for one connected app. When `isPaused`
    /// becomes `true`, immediately cancels that app's queued `.preparing` requests without charging.
    @discardableResult
    public func updateAppPolicy(_ id: UUID, _ mutate: (inout AgentAppPolicy) -> Void) -> Bool {
        guard case .read(let key?) = access,
            let index = apps.firstIndex(where: { $0.id == id })
        else { return false }
        var updated = apps
        var policy = updated[index].policy
        let previous = policy
        mutate(&policy)
        // Normalize blanks and strip primary route from allowedAlternatives.
        if let model = policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) {
            policy.modelOverride = model.isEmpty ? nil : model
        }
        var seen: Set<MacRoute> = []
        policy.allowedAlternatives = policy.allowedAlternatives.filter { alt in
            alt != policy.route && seen.insert(alt).inserted
        }
        updated[index].policy = policy
        guard keep(updated, key: key) else { return false }
        if policy.localOnly && !previous.localOnly {
            for pending in preparingCancels.values where pending.app == id {
                pending.blockCloud()
            }
        }
        if !previous.isPaused && policy.isPaused {
            let matchingKeys = preparingCancels.compactMap { $0.value.app == id ? $0.key : nil }
            for cancelKey in matchingKeys {
                let entry = preparingCancels.removeValue(forKey: cancelKey)
                entry?.cancel()
            }
            logger.notice("paused app \(updated[index].name, privacy: .public); cancelled \(matchingKeys.count, privacy: .public) queued request(s)")
        }
        return true
    }

    /// Convenience helper to pause or resume one connected app without affecting other apps or Local Chat.
    @discardableResult
    public func setAppPaused(_ id: UUID, paused: Bool) -> Bool {
        updateAppPolicy(id) { $0.isPaused = paused }
    }

    /// Number of active Connected Apps requests currently running on the local (on-Mac) route.
    public var activeLocalRequestCount: Int {
        requests.count { req in
            (req.stage == .rewording || req.stage == .sending)
                && (req.route ?? parts.macRoute()) == .local
        }
    }

    /// Number of active Connected Apps requests currently running on a cloud route.
    public var activeCloudRequestCount: Int {
        requests.count { req in
            (req.stage == .rewording || req.stage == .sending)
                && (req.route ?? parts.macRoute()) != .local
        }
    }

    /// True when Connected Apps has recorded requests, completed spend, or pending reservations today.
    public var hasSpendOrActivityToday: Bool {
        !requests.isEmpty || spendSnapshot.spentTodayMicroUSD > 0 || spendSnapshot.reservedMicroUSD > 0
    }

    private var serving: [UUID: Task<Void, Never>] = [:]
    /// By app, and by the agent's conversation.
    @ObservationIgnored private var memories: [UUID: Memory] = [:]
    /// Reversible alias maps per app, in memory only (cleared on `remove` and `close`).
    @ObservationIgnored private var redactionMaps: [UUID: RedactionMap] = [:]
    /// Ephemeral one-shot probe pass fingerprint used only during `verifyConnection()`.
    @ObservationIgnored private var probeFingerprint: Data?
    // A literal UUID, so it always parses.
    private static let probeAppID = UUID(uuidString: "00000000-0000-0000-0000-000000000001")!
    /// Serializes memory read-rewrite-commit per app so concurrent requests
    /// from the same app never desynchronize digests from transcripts.
    @ObservationIgnored private var memoryTurns: [UUID: Task<Void, Never>] = [:]
    /// Coalesced background flush of request counts so `admit` never blocks
    /// the main actor with `fsync` on every HTTP call.
    @ObservationIgnored private var appFlush: Task<Void, Never>?
    /// Short-lived cache for `/v1/models` per route so Connected Apps and
    /// Pi Agent turns don't pay an extra Tor round-trip on every single request.
    @ObservationIgnored private var modelsCache: [MacRoute: (data: Data, at: Date)] = [:]
    private static let modelsCacheTTL: TimeInterval = 60
    /// The box passes, by the agent's conversation, and how each
    /// conversation pays, until the door closes.
    @ObservationIgnored private var boxes: [UUID: (pass: String, fingerprint: Data, payment: Payment)] = [:]
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "door")

    /// Where a request comes from: an app on this Mac, on 127.0.0.1, or the
    /// agent in the guest, from its door port. Each side's passes work on
    /// that side only.
    private enum Side {
        case mac
        case guest
    }

    /// Execution-boundary Personal Permission Center governing external agent access to
    /// `/v1/context/*` REST and MCP endpoints.
    public let permissionCenter: PermissionCenter

    public init(
        file: URL,
        wallet: URL,
        parts: Parts,
        permissionCenter: PermissionCenter? = nil,
        port: @escaping () -> UInt16
    ) {
        self.file = file
        self.walletFolder = wallet
        self.parts = parts
        self.permissionCenter = permissionCenter ?? PermissionCenter()
        self.chosen = port
    }

    /// The port the door listens on from its open until it closes, and
    /// otherwise the one it opens on next.
    public var port: UInt16 { opened ?? chosen() }

    /// What an OpenAI-compatible app is pointed at.
    public var address: String { "http://127.0.0.1:\(port)/v1" }

    /// What Anthropic SDK / Claude Code (`ANTHROPIC_BASE_URL`) is pointed at.
    public var baseURL: String { "http://127.0.0.1:\(port)" }

    /// Loopback REST base URL for the Personal Context API (`/v1/context/*`).
    public var contextBaseURL: String { "http://127.0.0.1:\(port)/v1/context" }

    /// Loopback Streamable HTTP MCP JSON-RPC 2.0 endpoint for the Personal Context API.
    public var contextMCPURL: String { "http://127.0.0.1:\(port)/v1/context/mcp" }

    /// Refreshes the published spend snapshot from `parts.spendLedger`.
    public func refreshSpendSnapshot() async {
        spendSnapshot = await parts.spendLedger.snapshot()
    }

    /// Returns all persisted privacy-safe spending receipts (newest first) for
    /// unified Funds → Activity analytics and accounting exports.
    public func allSpendReceipts() async -> [SpendReceipt] {
        await parts.spendLedger.allReceipts()
    }

    /// Clears settled/released spend receipts from history (in-flight reservations stay).
    public func clearSpendReceipts() async {
        await parts.spendLedger.clearHistory()
        spendSnapshot = await parts.spendLedger.snapshot()
    }

    /// Explicit recovery path after the local spending ledger failed to load cleanly.
    /// Preserves the quarantined corrupt file on disk and resets the active ledger.
    @discardableResult
    public func recoverCorruptSpendLedger(carryForwardMicroUSD: UInt64 = 0) async -> URL? {
        let quarantined = await parts.spendLedger.acknowledgeAndResetCorruptLedger(
            carryForwardSpentTodayMicroUSD: carryForwardMicroUSD)
        spendSnapshot = await parts.spendLedger.snapshot()
        return quarantined
    }

    /// Reads the apps; with no file of them, there are none and no key is
    /// needed yet. Concurrent callers coalesce onto the single in-flight read.
    public func load() async {
        spendSnapshot = await parts.spendLedger.snapshot()
        switch access {
        case .read:
            return
        case .loading(let task):
            await task.value
            return
        case .unread, .failed:
            break
        }
        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                guard FileManager.default.fileExists(atPath: self.file.path) else {
                    self.access = .read(nil)
                    return
                }
                guard let key = try await self.parts.sealing() else { throw CocoaError(.fileReadNoPermission) }
                self.apps = try AgentStore(file: self.file, key: key).load()
                self.access = .read(key)
                self.problem = nil
            } catch {
                self.logger.error("cannot read the apps: \(String(describing: error), privacy: .public)")
                self.access = .failed
                self.problem = "Cloak couldn't read your apps."
            }
        }
        access = .loading(task)
        await task.value
    }

    /// Adds an app. Returns its pass, to be shown once; nil when it could
    /// not be kept.
    public func add(_ name: String) async -> String? {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return nil }
        await load()
        let key: SymmetricKey
        switch access {
        case .read(let found?):
            key = found
        case .read(nil):
            do {
                guard let made = try await parts.sealing() else { throw CocoaError(.fileReadNoPermission) }
                key = made
                access = .read(made)
            } catch {
                logger.error("cannot get the key for the apps: \(String(describing: error), privacy: .public)")
                problem = "Cloak couldn't keep the app."
                return nil
            }
        case .unread, .loading, .failed:
            return nil
        }
        // Authorization can outlive the sheet if macOS is waiting for Keychain access.
        guard !Task.isCancelled else { return nil }
        let pass = Pass.make()
        guard keep(apps + [AgentApp(id: UUID(), name: name, added: .now, fingerprint: Pass.fingerprint(pass))], key: key) else {
            return nil
        }
        return pass
    }

    /// Removes an app: its pass stops working for every request after this.
    public func remove(_ id: UUID) {
        guard case .read(let key?) = access, keep(apps.filter { $0.id != id }, key: key) else { return }
        memories[id] = nil
        redactionMaps[id] = nil
        permissionCenter.revokeAll(for: id)
    }

    private func keep(_ apps: [AgentApp], key: SymmetricKey) -> Bool {
        appFlush?.cancel()
        appFlush = nil
        do {
            try AgentStore(file: file, key: key).save(apps)
            self.apps = apps
            problem = nil
            return true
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
            do {
                // Serialize statistics with pin and routing changes saved by keep(_:key:).
                try store.save(apps)
            } catch {
                logger.error("cannot keep the apps: \(String(describing: error), privacy: .public)")
            }
        }
    }

    // MARK: Opening and closing

    /// Listens on 127.0.0.1 and the one port, and nowhere else; refused
    /// (`Refusal`) when the port is taken or the apps can't be read. Open on
    /// another port than the one chosen now, it moves to that one: only the
    /// listener changes, so requests under way keep their connections and
    /// the box passes stay.
    public func open() async {
        if listener != nil && opened == chosen() {
            if state == .closed {
                await withCheckedContinuation { openWaiters.append($0) }
            }
            return
        }
        listener?.cancel()
        listener = nil
        resumeOpenWaiters()
        await load()
        guard case .read = access else {
            state = .refused(.appsUnread)
            return
        }
        let port = chosen()
        guard let endpointPort = NWEndpoint.Port(rawValue: port) else {
            opened = nil
            state = .refused(.address)
            return
        }
        opened = port
        state = .closed
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: endpointPort)
        parameters.allowLocalEndpointReuse = false
        parameters.acceptLocalOnly = true
        let listener: NWListener
        do {
            listener = try NWListener(using: parameters)
        } catch {
            logger.error("door cannot listen: \(String(describing: error), privacy: .public)")
            opened = nil
            state = .refused(.address)
            return
        }
        listener.stateUpdateHandler = { [weak self, weak listener] change in
            MainActor.assumeIsolated {
                guard let self, let listener, self.listener === listener else { return }
                self.changed(change)
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            MainActor.assumeIsolated {
                guard let self else { return connection.cancel() }
                connection.start(queue: .main)
                self.accept(connection, from: .mac)
            }
        }
        self.listener = listener
        listener.start(queue: .main)
        if self.listener === listener && state == .closed {
            await withCheckedContinuation { openWaiters.append($0) }
        }
    }

    private func resumeOpenWaiters() {
        let waiters = openWaiters
        openWaiters = []
        for waiter in waiters { waiter.resume() }
    }

    private func changed(_ change: NWListener.State) {
        switch change {
        case .ready:
            if opened == 0, let bound = listener?.port?.rawValue {
                opened = bound
            }
            logger.info("door open on 127.0.0.1:\(self.port, privacy: .public)")
            state = .open
            resumeOpenWaiters()
        case .failed(let error), .waiting(let error):
            let attempted = port
            logger.error("door refused: \(String(describing: error), privacy: .public)")
            listener?.cancel()
            listener = nil
            opened = nil
            state = .refused(error == .posix(.EADDRINUSE) ? .portTaken(attempted) : .address)
            resumeOpenWaiters()
        case .cancelled:
            resumeOpenWaiters()
        default:
            break
        }
    }

    /// Stops listening, drops the box passes and what was remembered of their
    /// conversations, and ends every request under way, each with a plain
    /// error to its app; returns once each has been answered.
    public func close() async {
        listener?.cancel()
        listener = nil
        if state == .open { logger.info("door closed") }
        state = .closed
        opened = nil
        resumeOpenWaiters()
        for conversation in boxes.keys {
            memories[conversation] = nil
            memoryTurns[conversation] = nil
        }
        redactionMaps = [:]
        probeFingerprint = nil
        boxes = [:]
        let serving = Array(self.serving.values)
        for task in serving { task.cancel() }
        for task in serving { await task.value }
        if let pending = appFlush {
            pending.cancel()
            appFlush = nil
            if case .read(let key?) = access {
                try? AgentStore(file: file, key: key).save(apps)
            }
        }
    }

    /// Runs `Memory.rewrite` for `app` one request at a time and commits the
    /// updated digests, Tor identity and transcript only once rewriting
    /// succeeds, so concurrent or failed requests never corrupt `memories`.
    private func rewriteInOrder(for app: UUID, asked: Asked) async throws(Failure) -> (identity: String, messages: [[UInt8]]) {
        let previous = memoryTurns[app]
        let (done, release) = AsyncStream<Void>.makeStream()
        let marker = Task {
            for await _ in done {}
        }
        memoryTurns[app] = marker
        defer {
            release.finish()
            if memoryTurns[app] == marker { memoryTurns[app] = nil }
        }
        if let previous {
            await previous.value
        }
        guard !Task.isCancelled else { throw Failure(503, "cloak_stopped", "Cloak was paused or stopped.") }
        var memory = memories[app] ?? Memory()
        let identity = memory.identity(for: asked.messages)
        let (messages, transcript) = try await memory.rewrite(asked, reword: parts.reword)
        memory.transcript = transcript
        if apps.contains(where: { $0.id == app }) || boxes[app] != nil {
            memories[app] = memory
        }
        return (identity, messages)
    }

    /// A request is at the door: from its connection's start until it has
    /// been answered or has ended.
    public var underWay: Bool { !serving.isEmpty }

    // MARK: The agent in the guest

    /// The box pass of one of the owner's agent conversations, made the
    /// first time it is asked for: the agent sends that conversation's
    /// requests with it, from the guest, and the door takes it there only.
    /// It is kept in memory only, never with the apps, and dropped when the
    /// door closes; nil while the door is not open. The conversation's
    /// requests are paid as `payment` says, which its first task fixed.
    public func pass(for conversation: UUID, paying payment: Payment) -> String? {
        guard state == .open else { return nil }
        if let box = boxes[conversation] { return box.pass }
        let pass = Pass.make()
        boxes[conversation] = (pass, Pass.fingerprint(pass), payment)
        return pass
    }

    /// The last user message of one of the owner's agent conversations as
    /// the door last reworded it: its text, or its texts on lines of their
    /// own. Nil before the door has reworded one, and once the door closes.
    public func reworded(for conversation: UUID) -> String? {
        guard boxes[conversation] != nil, let user = memories[conversation]?.transcript.last(where: { $0.user != nil })?.user
        else { return nil }
        return Self.text(ofUser: user)
    }

    /// A user message's text as it is written in these bytes: its content,
    /// or its non-blank text parts on lines of their own. Nil when it has
    /// none.
    private nonisolated static func text(ofUser message: [UInt8]) -> String? {
        guard let content = (try? GoJSON.read(message))?.members?["content"] else { return nil }
        switch content.value {
        case .string(let text):
            return text
        case .array(let parts):
            let texts = parts.compactMap { part -> String? in
                guard let part = part.members, (try? part["type"]?.string()) == "text", case .string(let text)? = part["text"]?.value,
                    !Asked.isBlank(text)
                else { return nil }
                return text
            }
            return texts.isEmpty ? nil : texts.joined(separator: "\n")
        default:
            return nil
        }
    }

    /// Serves one connection from the guest's door port, the socket it
    /// takes, as any app's, while the door is open; closes it otherwise, or
    /// when the guest has closed it already.
    public func accept(guest socket: Int32) {
        guard state == .open else {
            Darwin.close(socket)
            return
        }
        if let link = GuestLink.take(socket) { accept(link, from: .guest) }
    }

    // MARK: Requests

    private func accept(_ connection: some Link, from side: Side) {
        let id = UUID()
        serving[id] = Task {
            await serve(connection, from: side)
            serving[id] = nil
        }
    }

    /// One request, then the connection closes. Its head and body must
    /// arrive within `HTTPRequest.readLimit`; a pass is checked before the
    /// body is read; then it is routed while its connection is watched
    /// (`routing`).
    private func serve(_ connection: some Link, from side: Side) async {
        let started = ContinuousClock.now
        let limit = Task {
            try? await Task.sleep(for: HTTPRequest.readLimit)
            if !Task.isCancelled { connection.cancel() }
        }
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
            // It ended, ran out of time or was cancelled before a whole request.
            limit.cancel()
            connection.cancel()
        }
    }

    /// Writes `response`, then closes the connection.
    private func answer(_ response: HTTPResponse, on connection: some Link, since started: ContinuousClock.Instant) async {
        await connection.write(response.bytes, final: true)
        connection.cancel()
        logger.info("door answered \(response.status, privacy: .public) after \(started.duration(to: .now), privacy: .public)")
    }

    /// Where a request is from its body's reading to its connection's end.
    private enum Routing {
        /// Being read, checked, reworded and made ready to send (`route`):
        /// an app that leaves ends it here, and nothing is paid.
        case preparing
        /// Its app left while it was being made ready; its work is ending.
        case dropped
        /// Sent (`send`), which pays for it: it goes on to its answer though
        /// its app leaves, since one cut now may be charged.
        case sending
        /// Sent, and its app has left: its answer will go unread.
        case unread
        /// Answered, and its connection closed.
        case answered
    }

    /// What one piece of a request's work came to.
    private enum Routed: Sendable {
        /// The answer to write: the list of models, or a refusal.
        case answer(HTTPResponse)
        /// A listed chat request that stopped before it was sent.
        case stopped(AgentRequest.ID, Failure)
        /// A listed chat request ready to send.
        case ready(Ready)
        /// A listed chat request sent: the provider's answer, or why it
        /// stopped.
        case sent(AgentRequest.ID, Result<HTTPResponse, Failure>)
        /// The connection ended: its app left, or the door closed it.
        case ended
    }

    /// A chat request with every user message reworded, ready to send.
    /// Provider pricing and protocol-cap metadata parsed from `/v1/models`.
    private struct ModelPricing: Sendable, Equatable {
        /// zkAPI protocol-enforced per-request ticket ceiling (`oaRequestLimitMicroUsd`).
        let protocolCapMicroUSD: UInt64?
        /// US dollars per 1,000,000 input tokens (equivalent to micro-USD per input token).
        let inputPerMillionUSD: Double?
        /// US dollars per 1,000,000 output tokens (equivalent to micro-USD per output token).
        let outputPerMillionUSD: Double?
    }

    /// Sending it pays for it.
    private struct Ready: Sendable {
        /// How it is paid: through the payer, in its turn, or from the Tempo
        /// wallet, whose deposit is kept here.
        enum Way: Sendable {
            case payer
            case wallet(DepositStore)
            case local
            case near
            case venice(VeniceChat.Pays)
            case surplus

            var route: MacRoute {
                switch self {
                case .payer: .zkapi
                case .wallet: .tempo
                case .local: .local
                case .near: .near
                case .venice: .venice
                case .surplus: .surplus
                }
            }
        }

        let app: UUID
        let listed: AgentRequest.ID
        let body: Data
        let identity: String
        let streaming: Bool
        /// Non-nil when the request arrived on `/v1/messages`; holds the model
        /// name the Anthropic client asked for so responses echo it back.
        let anthropicModel: String?
        /// Atomic SpendLedger reservation ID held until settlement or release.
        let reservationID: UUID?
        let estimatedMaxMicroUSD: UInt64
        let pricing: ModelPricing?
        let restoreAliases: Bool
        let degradedPrivacyReason: String?
        let way: Way
    }

    /// Verifies live loopback connectivity, Bearer auth, and provider model listing
    /// over `http://127.0.0.1:<port>/v1/models`. When `apiKey` is provided, tests
    /// that exact scoped app credential end-to-end; otherwise uses a one-shot
    /// in-memory probe token that can only access `GET /v1/models`.
    public func verifyConnection(using apiKey: String? = nil) async -> ConnectionCheck {
        guard state == .open else {
            return ConnectionCheck(ok: false, summary: "Door is closed. Start Cloak to open 127.0.0.1:\(port).")
        }
        let pass: String
        let usedProbe: Bool
        if let apiKey, !apiKey.isEmpty {
            pass = apiKey
            usedProbe = false
        } else {
            pass = Pass.make()
            probeFingerprint = Pass.fingerprint(pass)
            usedProbe = true
        }
        let currentPort = port
        defer {
            if usedProbe { probeFingerprint = nil }
        }

        guard let url = URL(string: "http://127.0.0.1:\(currentPort)/v1/models") else {
            return ConnectionCheck(ok: false, summary: "Invalid local door address.")
        }
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 15
        request.setValue("Bearer \(pass)", forHTTPHeaderField: "Authorization")

        let config = URLSessionConfiguration.ephemeral
        config.connectionProxyDictionary = [:]
        config.httpCookieStorage = nil
        config.urlCache = nil
        let session = URLSession(configuration: config)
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
                let noun = ids.count == 1 ? "model" : "models"
                return ConnectionCheck(
                    ok: true,
                    summary: "Connected on 127.0.0.1:\(currentPort) · \(ids.count) \(noun) ready",
                    modelCount: ids.count,
                    latencyMs: latencyMs)
            }
            if let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                let err = root["error"] as? [String: Any],
                let message = err["message"] as? String, !message.isEmpty
            {
                return ConnectionCheck(ok: false, summary: message, latencyMs: latencyMs)
            }
            return ConnectionCheck(ok: false, summary: "Door answered HTTP \(http.statusCode).", latencyMs: latencyMs)
        } catch {
            return ConnectionCheck(ok: false, summary: error.localizedDescription)
        }
    }

    /// Routes one request read whole while watching its connection, and
    /// lists a chat request's end. An app that leaves before its request is
    /// sent ends it there: nothing more is reworded, sent or paid. One sent
    /// has been handed on to be paid for (`send`), and goes on to its
    /// answer, which an app that has left never reads.
    private func routing(
        _ request: HTTPRequest, body: [UInt8], for app: UUID, route: MacRoute, from side: Side, on connection: some Link,
        since started: ContinuousClock.Instant
    ) async {
        let isAnthropic = request.path.hasPrefix("/v1/messages")

        /// Writes `response` while the app is there to read it.
        func finish(_ response: HTTPResponse, at stage: inout Routing) async {
            guard stage == .preparing || stage == .sending else { return }
            await answer(response, on: connection, since: started)
            stage = .answered
        }

        let preparingID = UUID()
        var pausedWhilePreparing = false
        var cloudBlockedWhilePreparing = false
        defer { preparingCancels.removeValue(forKey: preparingID) }

        await withTaskGroup(of: Routed.self) { group in
            group.addTask {
                await connection.ended()
                return .ended
            }
            let routeTask = Task { await self.route(request, body: body, for: app, route: route, from: side) }
            if side == .mac && app != Self.probeAppID {
                preparingCancels[preparingID] = (
                    app: app,
                    cancel: { [weak self] in
                        pausedWhilePreparing = true
                        routeTask.cancel()
                        connection.cancel()
                        _ = self
                    },
                    blockCloud: { cloudBlockedWhilePreparing = true }
                )
            }
            group.addTask { await routeTask.value }
            var stage = Routing.preparing
            while let routed = await group.next() {
                switch routed {
                case .ended:
                    preparingCancels.removeValue(forKey: preparingID)
                    switch stage {
                    case .preparing:
                        stage = .dropped
                        routeTask.cancel()
                        group.cancelAll()
                    case .sending:
                        stage = .unread
                    case .dropped, .unread, .answered:
                        continue
                    }
                    connection.cancel()
                    logger.info("door request's app left after \(started.duration(to: .now), privacy: .public)")
                case .answer(let response):
                    preparingCancels.removeValue(forKey: preparingID)
                    await finish(response, at: &stage)
                case .stopped(let listed, let failure):
                    preparingCancels.removeValue(forKey: preparingID)
                    if pausedWhilePreparing {
                        let appPausedNow = apps.first(where: { $0.id == app })?.policy.isPaused == true
                        let code = (appPausedNow && !isPaused) ? "app_paused" : "connected_apps_paused"
                        let noteText = (appPausedNow && !isPaused) ? "App paused before send." : "Connected apps paused before send."
                        let clientText = (appPausedNow && !isPaused)
                            ? "This app is paused in Cloak. Resume it in Connected Apps to send new requests."
                            : "Connected apps are paused in Cloak."
                        note(listed) { $0.end(.stopped(noteText)) }
                        await finish(
                            Failure(503, code, clientText).response(anthropic: isAnthropic),
                            at: &stage)
                    } else {
                        note(listed) { $0.end(stage == .dropped ? .left(paid: false) : .stopped(failure.message)) }
                        await finish(failure.response(anthropic: isAnthropic), at: &stage)
                    }
                case .ready(let ready):
                    preparingCancels.removeValue(forKey: preparingID)
                    let appPausedNow = side == .mac && app != Self.probeAppID
                        && (apps.first(where: { $0.id == app })?.policy.isPaused == true)
                    let refusal: Failure?
                    if side == .mac && app != Self.probeAppID && (isPaused || appPausedNow || pausedWhilePreparing) {
                        refusal = appPausedNow && !isPaused
                            ? Failure(503, "app_paused", "This app is paused in Cloak. Resume it in Connected Apps to send new requests.")
                            : Failure(503, "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to send new requests.")
                    } else if cloudBlockedWhilePreparing, ready.way.route.isCloud {
                        refusal = Self.cloudSwitchedOff
                    } else {
                        refusal = nil
                    }
                    if let refusal {
                        if let reservationID = ready.reservationID {
                            await parts.spendLedger.release(reservationID: reservationID, failed: false)
                            spendSnapshot = await parts.spendLedger.snapshot()
                        }
                        note(ready.listed) { entry in
                            entry.spendStatus = ready.reservationID != nil ? .released : entry.spendStatus
                            entry.sentReceipt = nil
                            entry.end(.stopped(refusal.message))
                        }
                        await finish(refusal.response(anthropic: isAnthropic), at: &stage)
                        continue
                    }
                    guard stage == .preparing else {
                        if let reservationID = ready.reservationID {
                            await parts.spendLedger.release(reservationID: reservationID, failed: false)
                            spendSnapshot = await parts.spendLedger.snapshot()
                        }
                        note(ready.listed) { entry in
                            entry.spendStatus = ready.reservationID != nil ? .released : entry.spendStatus
                            entry.end(.left(paid: false))
                        }
                        continue
                    }
                    stage = .sending
                    note(ready.listed) { $0.stage = .sending }
                    group.addTask { await self.send(ready) }
                case .sent(let listed, .success(let response)):
                    note(listed) { $0.end(stage == .unread ? .left(paid: true) : .answered) }
                    await finish(response, at: &stage)
                case .sent(let listed, .failure(let failure)):
                    if ["tor_down", "tor_exit_blocked", "failed", "timed_out"].contains(failure.code) {
                        memories[app]?.rotateIdentity()
                    }
                    note(listed) { $0.end(.stopped(failure.message)) }
                    await finish(failure.response(anthropic: isAnthropic), at: &stage)
                }
            }
        }
    }

    /// Refuses a request from a web page, then one without a pass of this
    /// side's, as the daemon does (`ServeHTTP`, internal/server/server.go:70-97):
    /// from the Mac, an app's pass (`Authorization: Bearer` or `x-api-key`),
    /// and the app's request is counted; from the guest, a box pass. Returns
    /// the app, or the agent's conversation, and its primary route:
    /// an app's per-app route or global default, a conversation's as its box says.
    private func admit(_ request: HTTPRequest, from side: Side) throws(Failure) -> (UUID, MacRoute) {
        guard request.headers["origin"] == nil, request.headers["sec-fetch-site"] != "cross-site" else { throw .origin }
        let rawPass: Substring
        if let header = request.headers["authorization"], header.hasPrefix("Bearer ") {
            rawPass = header.dropFirst("Bearer ".count)
        } else if let apiKey = request.headers["x-api-key"], !apiKey.isEmpty {
            rawPass = Substring(apiKey)
        } else {
            throw .pass
        }
        let presented = Pass.fingerprint(rawPass)
        if case .guest = side {
            var found: (UUID, MacRoute)?
            for (conversation, box) in boxes where Pass.same(box.fingerprint, presented) {
                let boxRoute: MacRoute = switch box.payment {
                case .zkapi: .zkapi
                case .tempo: .tempo
                case .venice: .venice
                }
                found = (conversation, boxRoute)
            }
            guard let found else { throw .pass }
            return found
        }
        if let probe = probeFingerprint, Pass.same(probe, presented) {
            guard request.method == "GET", request.path == "/v1/models" else { throw .pass }
            return (Self.probeAppID, parts.macRoute())
        }
        if isPaused {
            throw Failure(
                503, "connected_apps_paused",
                "Connected apps are paused in Cloak. Resume connected apps to allow new requests.")
        }
        var found: Int?
        for (index, app) in apps.enumerated() where Pass.same(app.fingerprint, presented) {
            found = index
        }
        guard let found, case .read(let key?) = access else { throw .pass }
        if apps[found].policy.isPaused {
            throw Failure(
                503, "app_paused",
                "Connected app ‘\(apps[found].name)’ is paused in Cloak. Resume it in Connected Apps to allow new requests.")
        }
        apps[found].requests += 1
        apps[found].lastUsed = .now
        scheduleKeep(key: key)
        return (apps[found].id, effectiveRoute(for: apps[found]))
    }

    /// Candidate routes for `app`: primary route followed by any explicitly configured
    /// `allowedAlternatives` and optional opt-in Smart Private Router auto-failover rails
    /// (Mac apps only; guest agent tasks keep their fixed box route).
    private func candidateRoutes(primary: MacRoute, for app: UUID, from side: Side) -> [MacRoute] {
        guard side == .mac, app != Self.probeAppID,
            let record = apps.first(where: { $0.id == app })
        else { return [primary] }
        if record.policy.localOnly { return [.local] }
        return configuredRoutes(primary: primary, policy: record.policy)
    }

    private func configuredRoutes(primary: MacRoute, policy: AgentAppPolicy) -> [MacRoute] {
        var seen: Set<MacRoute> = [primary]
        var list = [primary]
        for alt in policy.allowedAlternatives where seen.insert(alt).inserted {
            list.append(alt)
        }
        if primary.isCloud {
            for autoAlt in parts.autoFailoverRoutes(primary) where autoAlt.isCloud && seen.insert(autoAlt).inserted {
                list.append(autoAlt)
            }
        }
        return list
    }

    /// Picks the first permitted candidate route whose `/v1/models` list loads cleanly.
    private func resolveRouteAndModels(
        primary: MacRoute,
        for app: UUID,
        from side: Side
    ) async throws(Failure) -> (route: MacRoute, modelList: Data, ordered: [String]) {
        let candidates = candidateRoutes(primary: primary, for: app, from: side)
        var firstRefusal: String?
        var firstFailure: Failure?
        for candidate in candidates {
            if candidate.isCloud, side == .mac, apps.first(where: { $0.id == app })?.policy.localOnly == true {
                continue
            }
            if let refusal = parts.routeAllowed(candidate) {
                if firstRefusal == nil { firstRefusal = refusal }
                continue
            }
            do throws(Failure) {
                let list = try await models(route: candidate)
                if candidate.isCloud, side == .mac, apps.first(where: { $0.id == app })?.policy.localOnly == true {
                    throw Self.cloudSwitchedOff
                }
                guard let ordered = Self.orderedIDs(list) else { throw Self.unreadable }
                if ordered.isEmpty, candidate != candidates.last {
                    if firstFailure == nil {
                        firstFailure = Failure(503, "\(candidate.rawValue)_unavailable", "\(candidate.providerName) lists no models right now.")
                    }
                    continue
                }
                return (candidate, list, ordered)
            } catch {
                if firstFailure == nil { firstFailure = error }
                continue
            }
        }
        if let firstFailure {
            throw firstFailure
        }
        if let firstRefusal {
            throw Failure(403, "security_profile_blocked", firstRefusal)
        }
        throw Failure(503, "route_unavailable", "No configured route is available for this app.")
    }

    /// Routes one request up to the point where sending it would pay for
    /// it. A chat request is listed in `requests` from here; `routing` lists
    /// its end.
    private func route(_ request: HTTPRequest, body: [UInt8], for app: UUID, route: MacRoute, from side: Side) async -> Routed {
        let path = request.path
        // Local Context API runs 100% on this Mac under PermissionCenter (never touches cloud providers).
        if path.hasPrefix("/v1/context") {
            guard side == .mac, let appRecord = apps.first(where: { $0.id == app }) else {
                return .answer(Failure.pass.response(anthropic: false))
            }
            let snapshot = parts.contextProvider(appRecord.policy.projectID)
            let response = await LocalContextAPI.handle(
                request,
                body: body,
                app: appRecord,
                permissionCenter: permissionCenter,
                snapshot: snapshot
            )
            return .answer(response)
        }
        let isAnthropic = path.hasPrefix("/v1/messages")
        do throws(Failure) {
            let candidates = candidateRoutes(primary: route, for: app, from: side)
            if candidates.allSatisfy({ parts.routeAllowed($0) != nil }) {
                let refusal = parts.routeAllowed(route) ?? "Route is blocked by Allowed connections."
                throw Failure(403, "security_profile_blocked", refusal)
            }
            switch (request.method, path) {
            case ("GET", "/v1/models"):
                let resolved = try await resolveRouteAndModels(primary: route, for: app, from: side)
                guard (try? GoJSON.read([UInt8](resolved.modelList)))?.members != nil else { throw Self.unreadable }
                return .answer(HTTPResponse(status: 200, body: resolved.modelList))
            case ("POST", "/v1/messages/count_tokens"):
                try Asked.check(type: request.headers["content-type"])
                return .answer(try Anthropic.countTokens(body))
            case ("POST", "/v1/chat/completions"), ("POST", "/v1/messages"):
                var listed = AgentRequest(sender: side == .mac ? .app(app) : .agent)
                listed.route = route
                requests.insert(listed, at: 0)
                if requests.count > 200 { requests.removeLast() }
                // The one this pushed out of the newest drops its texts.
                if requests.count > Self.latest { requests[Self.latest].messages = [] }
                do throws(Failure) {
                    return .ready(try await prepare(
                        request, body: body, for: app, primaryRoute: route, from: side,
                        anthropic: path == "/v1/messages", listed: listed.id))
                } catch {
                    return .stopped(listed.id, error)
                }
            case (_, "/v1/models"), (_, "/v1/chat/completions"), (_, "/v1/messages"), (_, "/v1/messages/count_tokens"):
                throw Failure(405, "method_not_allowed", "Method not allowed.")
            default:
                throw Failure(404, "not_found", "Cloak answers /v1/chat/completions, /v1/messages, and /v1/models only.")
            }
        } catch {
            return .answer(error.response(anthropic: isAnthropic))
        }
    }

    private static let cloudSwitchedOff = Failure(
        403, "private_cloud_off", "Private cloud was switched off for this app before sending. Try the request again.")
    private static let unreadable = Failure(502, "invalid_upstream_response", "The provider's answer did not read.")

    /// The provider's list of models, as it gives it: the zkAPI service's
    /// through the payer, the Tempo wallet's provider's through the sender,
    /// or the local model list when routing on-device.
    private func models(route: MacRoute) async throws(Failure) -> Data {
        if route != .local, let cached = modelsCache[route], Date.now.timeIntervalSince(cached.at) < Self.modelsCacheTTL {
            return cached.data
        }
        let fresh: Data
        switch route {
        case .zkapi:
            do {
                fresh = try await parts.queue.call("GET", "/v1/models")
            } catch {
                throw Failure(error)
            }
        case .tempo:
            do {
                fresh = try await Remote.models(exchange: parts.exchange)
            } catch {
                throw Failure(error)
            }
        case .local:
            do {
                fresh = try await parts.localModels()
            } catch let failure as Failure {
                throw failure
            } catch {
                throw Failure(503, "local_unavailable", error.localizedDescription)
            }
        case .near:
            do {
                fresh = try await parts.nearModels()
            } catch let failure as Failure {
                throw failure
            } catch {
                throw Failure(503, "near_unavailable", error.localizedDescription)
            }
        case .venice:
            do {
                fresh = try await parts.veniceModels()
            } catch let failure as Failure {
                throw failure
            } catch {
                throw Failure(503, "venice_unavailable", error.localizedDescription)
            }
        case .surplus:
            do {
                fresh = try await parts.surplusModels()
            } catch let failure as Failure {
                throw failure
            } catch {
                throw Failure(503, "surplus_unavailable", error.localizedDescription)
            }
        }
        if route != .local {
            modelsCache[route] = (fresh, .now)
        }
        return fresh
    }

    /// Checks the request, resolves route & model (honoring per-app overrides
    /// and allowed alternatives), applies the project's Firewall,
    /// rewords user messages locally when required, checks global + per-app
    /// spending limits, and captures an immutable "What Cloak sent" receipt.
    private func prepare(
        _ request: HTTPRequest, body: [UInt8], for app: UUID, primaryRoute: MacRoute, from side: Side,
        anthropic: Bool, listed: AgentRequest.ID
    ) async throws(Failure) -> Ready {
        try Asked.check(type: request.headers["content-type"])
        var openAIBytes: [UInt8]
        let requestedModel: String
        if anthropic {
            let translated = try Anthropic.translateRequest(body)
            openAIBytes = translated.openAIBytes
            requestedModel = translated.requestedModel
        } else {
            openAIBytes = body
            requestedModel = ""
        }
        var asked = try await Asked.read(openAIBytes)
        let clientModel = anthropic ? requestedModel : asked.model
        let appRecord = side == .mac ? apps.first(where: { $0.id == app }) : nil
        let (policy, projectName) = parts.privacyPolicyForProject(appRecord?.policy.projectID)
        note(listed) {
            $0.model = clientModel
            $0.projectName = projectName
        }
        var effectivePrimaryRoute = primaryRoute
        var scrubbedSecretCount = 0
        var reroutedLocallyOnTripwire = false
        // Enforce the Firewall on BOTH Mac Connected Apps AND the built-in Guest Agent Box
        // so autonomous agent tool results (e.g. reading `.env` or private keys) can never leak.
        if policy.blockSecrets {
            let findings = PrivacyShield.scanRequestJSONForSecrets(Data(openAIBytes))
            if !findings.isEmpty {
                let kinds = findings.map(\.kind)
                let summary = kinds.joined(separator: ", ")
                let decision: TripwireDecision
                let hasLocalModel: Bool
                if side == .mac, primaryRoute != .local, let hook = onSecretTripwire {
                    hasLocalModel = !((try? await parts.localModels()).flatMap { Self.orderedIDs($0) } ?? []).isEmpty
                    let prompt = TripwirePrompt(
                        appName: appRecord?.name ?? "Connected App",
                        destination: primaryRoute.providerName,
                        secretKinds: kinds,
                        canRerouteLocal: hasLocalModel
                    )
                    decision = await hook(prompt)
                } else {
                    hasLocalModel = false
                    decision = .block
                }
                switch decision {
                case .block:
                    note(listed) { $0.blockedSecret = summary }
                    throw Failure(
                        400,
                        "secret_blocked",
                        CloudRequestInspector.secretBlockedMessage(kinds: kinds))
                case .scrubAndSend:
                    guard let scrubbed = PrivacyShield.scrubSecretsInRequestJSON(Data(openAIBytes)) else {
                        note(listed) { $0.blockedSecret = summary }
                        throw Failure(
                            400,
                            "secret_blocked",
                            CloudRequestInspector.secretBlockedMessage(kinds: kinds))
                    }
                    openAIBytes = Array(scrubbed.data)
                    asked = try await Asked.read(openAIBytes)
                    scrubbedSecretCount = scrubbed.scrubbedCount
                    note(listed) { $0.shielded = ($0.shielded ?? 0) + scrubbed.scrubbedCount }
                case .rerouteLocal:
                    guard hasLocalModel else {
                        note(listed) { $0.blockedSecret = summary }
                        throw Failure(
                            400,
                            "secret_blocked",
                            CloudRequestInspector.secretBlockedMessage(kinds: kinds))
                    }
                    effectivePrimaryRoute = .local
                    reroutedLocallyOnTripwire = true
                }
            }
        }
        let resolved = try await resolveRouteAndModels(primary: effectivePrimaryRoute, for: app, from: side)
        let route = resolved.route
        let modelList = resolved.modelList
        let ordered = resolved.ordered
        note(listed) { $0.route = route }
        let ids = Set(ordered)
        let appForced = appRecord?.policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        let globalForced = parts.forcedModel()?.trimmingCharacters(in: .whitespacesAndNewlines)
        let forced: String? = (appForced?.isEmpty == false ? appForced : nil) ?? (globalForced?.isEmpty == false ? globalForced : nil)

        let effectiveModel: String
        if route == .local {
            if let forced, ids.contains(forced) {
                effectiveModel = forced
            } else if ids.contains(asked.model) {
                effectiveModel = asked.model
            } else if let first = ordered.first {
                effectiveModel = first
            } else {
                throw Failure(503, "local_unavailable", "No local model is ready on this Mac. Download one in Settings → Local Models.")
            }
        } else if route == .near {
            if let forced, ids.contains(forced) {
                effectiveModel = forced
            } else if ids.contains(asked.model) {
                effectiveModel = asked.model
            } else if let first = ordered.first {
                effectiveModel = first
            } else {
                throw Failure(503, "near_unavailable", "NEAR AI lists no models right now.")
            }
        } else if route == .venice {
            if let forced, ids.contains(forced) {
                effectiveModel = forced
            } else if ids.contains(asked.model) {
                effectiveModel = asked.model
            } else if let preferred = parts.preferredVeniceModel(), ids.contains(preferred) {
                effectiveModel = preferred
            } else if let first = ordered.first {
                effectiveModel = first
            } else {
                throw Failure(503, "venice_unavailable", "Venice lists no private models right now.")
            }
        } else if route == .surplus {
            if let forced, ids.contains(forced) {
                effectiveModel = forced
            } else if ids.contains(asked.model) {
                effectiveModel = asked.model
            } else if let preferred = parts.preferredSurplusModel(), ids.contains(preferred) {
                effectiveModel = preferred
            } else if let first = ordered.first {
                effectiveModel = first
            } else {
                throw Failure(503, "surplus_unavailable", "Surplus Intelligence lists no models right now.")
            }
        } else if side == .mac, let forced, ids.contains(forced) {
            effectiveModel = forced
        } else if ids.contains(asked.model) {
            effectiveModel = asked.model
        } else if anthropic {
            let payment: Payment = (route == .tempo) ? .tempo : .zkapi
            if let preferred = parts.preferredModel(payment), ids.contains(preferred) {
                effectiveModel = preferred
            } else if let first = ordered.first {
                effectiveModel = first
            } else {
                throw Failure(404, "model_not_found", "The provider lists no models right now.")
            }
        } else {
            throw Failure(404, "model_not_found", "The provider has no model \(asked.model).")
        }
        let shortModel = effectiveModel.split(separator: "/").last.map(String.init) ?? effectiveModel
        let destination = "\(route.providerName) · \(shortModel)"
        note(listed) {
            $0.destination = destination
            if effectiveModel != clientModel {
                $0.model = "\(clientModel) → \(effectiveModel)"
            }
        }
        let identity: String
        let messages: [[UInt8]]
        let rewrittenLocally: Bool
        if route == .local || route == .near {
            // NEAR sends the encrypted request to the enclave checked by its proof.
            // Both still pass through the Firewall below.
            identity = route == .local ? "local" : "near"
            messages = asked.messages.map { Array(asked.bytes[$0.value.span]) }
            rewrittenLocally = false
            note(listed) { entry in
                entry.reworded = 0
            }
        } else {
            (identity, messages) = try await rewriteInOrder(for: app, asked: asked)
            let count = asked.messages.count { $0.draft != nil }
            rewrittenLocally = count > 0
            note(listed) { entry in
                entry.reworded = count
            }
        }
        let pairs = await Self.pairs(asked, sent: messages)
        if let index = requests.firstIndex(where: { $0.id == listed }), index < Self.latest {
            requests[index].messages = pairs
        }
        let way: Ready.Way
        switch route {
        case .local:
            way = .local
        case .near:
            way = .near
        case .venice:
            way = .venice(parts.venicePays())
        case .surplus:
            way = .surplus
        case .zkapi:
            way = .payer
        case .tempo:
            let key = try await sealing()
            do {
                guard try await parts.wallet() != nil else {
                    throw Failure(402, "no_wallet", "Cloak has no wallet yet. Create one in Chat, under Funds.")
                }
            } catch let failure as Failure {
                throw failure
            } catch {
                logger.error("cannot read the wallet: \(String(describing: error), privacy: .public)")
                throw Failure(502, "failed", "Cloak couldn't read the wallet.")
            }
            way = .wallet(DepositStore(folder: walletFolder, key: key))
        }
        let modelOverride = effectiveModel == asked.model ? nil : effectiveModel
        var outboundBody = asked.body(messages, modelOverride: modelOverride)
        var restoreAliases = false
        var effectivePolicy = policy
        if route == .local {
            // Local inference never leaves this Mac; do not block local prompts on cloud neural PII availability.
            effectivePolicy.neuralPII = false
            if reroutedLocallyOnTripwire {
                effectivePolicy.blockSecrets = false
            }
        }
        var degradedPrivacyReason: String?
        var appliedMapSnapshot = RedactionMap()
        var maskedCount = 0
        if effectivePolicy.isActive {
            var map = redactionMaps[app] ?? RedactionMap()
            let activeNeural: NeuralSpanDetector? = effectivePolicy.neuralPII ? parts.neuralDetector : nil
            let protection: PrivacyShield.RequestProtection
            do throws(Failure) {
                protection = try PrivacyShield.protectRequestJSONWithPolicy(
                    outboundBody,
                    map: &map,
                    policy: effectivePolicy,
                    neuralDetector: activeNeural)
            } catch {
                if error.code == "secret_blocked" {
                    note(listed) { $0.blockedSecret = error.message }
                } else if error.code == "neural_pii_unavailable" {
                    note(listed) { $0.privacyDegraded = error.message }
                }
                throw error
            }
            outboundBody = protection.data
            degradedPrivacyReason = protection.degradedNeuralReason
            maskedCount = protection.maskedCount
            appliedMapSnapshot = map
            if let degradedPrivacyReason {
                note(listed) { $0.privacyDegraded = degradedPrivacyReason }
            }
            if effectivePolicy.maskEntities {
                if !map.isEmpty {
                    redactionMaps[app] = map
                    restoreAliases = true
                }
                if protection.maskedCount > 0 {
                    let snapshotMap = map
                    let totalShielded = scrubbedSecretCount + protection.maskedCount
                    note(listed) { entry in
                        entry.shielded = totalShielded
                        entry.messages = entry.messages.map { pair in
                            AgentRequest.Message(
                                written: pair.written,
                                sent: snapshotMap.applyExistingAliases(to: pair.sent))
                        }
                    }
                }
            }
        }
        guard !Task.isCancelled else { throw .stopped }
        var modelPricing = Self.modelPricing(in: modelList, for: effectiveModel)
        if route == .near && modelPricing == nil,
            let fallbackNear = NearModel.defaultCatalog.first(where: { $0.id == effectiveModel }),
            let input = fallbackNear.inputPricePerMillion,
            let output = fallbackNear.outputPricePerMillion
        {
            modelPricing = ModelPricing(protocolCapMicroUSD: nil, inputPerMillionUSD: input, outputPerMillionUSD: output)
        }
        let estimatedMax: UInt64
        var reservationID: UUID?
        let spendMethod: String
        let spendDetail: String
        if route == .zkapi || route == .tempo || route == .venice || route == .surplus || route == .near {
            let payment: Payment = (route == .zkapi) ? .zkapi : .tempo
            let spendPolicy = parts.spendPolicy()
            let appDailyLimit = appRecord?.policy.dailyLimitMicroUSD
            let appMonthlyLimit = appRecord?.policy.monthlyLimitMicroUSD
            let appPerCallLimit = appRecord?.policy.perRequestLimitMicroUSD
            let currentSnapshot = await parts.spendLedger.snapshot()

            let globalCommitted = currentSnapshot.spentTodayMicroUSD.saturatingAdd(currentSnapshot.reservedMicroUSD)
            let globalRemainingDaily: UInt64 = if currentSnapshot.corruption != nil {
                0
            } else if spendPolicy.dailyLimitMicroUSD > globalCommitted {
                spendPolicy.dailyLimitMicroUSD - globalCommitted
            } else {
                0
            }
            let globalRemainingMonthly: UInt64? = spendPolicy.monthlyLimitMicroUSD.map { limit in
                currentSnapshot.remainingThisMonthMicroUSD(limit: limit)
            }
            let appSummary = currentSnapshot.spendSummary(for: app)
            let appRemainingDaily: UInt64? = appDailyLimit.map { limit in
                currentSnapshot.corruption != nil ? 0 : appSummary.remainingTodayMicroUSD(limit: limit)
            }
            let appRemainingMonthly: UInt64? = appMonthlyLimit.map { limit in
                currentSnapshot.corruption != nil ? 0 : appSummary.remainingThisMonthMicroUSD(limit: limit)
            }
            let grantBudgetRemaining: UInt64? = side == .mac
                ? permissionCenter.activeInferenceBudgetRemainingMicroUSD(for: app)
                : nil
            if let grantBudgetRemaining, grantBudgetRemaining == 0 {
                throw Failure(
                    403,
                    "permission_budget_exhausted",
                    "This app reached its temporary inference spend budget in Cloak Permissions."
                )
            }

            var caps: [UInt64] = []
            if spendPolicy.enabled {
                caps.append(spendPolicy.perCallLimitMicroUSD)
                caps.append(globalRemainingDaily)
                if let globalRemainingMonthly { caps.append(globalRemainingMonthly) }
            }
            if let appPerCallLimit { caps.append(appPerCallLimit) }
            if let appRemainingDaily { caps.append(appRemainingDaily) }
            if let appRemainingMonthly { caps.append(appRemainingMonthly) }
            if let grantBudgetRemaining { caps.append(grantBudgetRemaining) }
            let enforceOutputCap = !caps.isEmpty
            let effectiveCap = caps.min() ?? UInt64.max

            let budgetPlan = Self.planSpendAndCapOutput(
                body: outboundBody,
                pricing: modelPricing,
                fallbackMinMicroUSD: route == .near ? 1_000 : parts.requestMaxMicroUSD(payment),
                policyEnabled: enforceOutputCap,
                effectiveCapMicroUSD: effectiveCap
            )
            outboundBody = budgetPlan.body
            estimatedMax = budgetPlan.estimatedMaxMicroUSD
            let venicePays: VeniceChat.Pays? = if case .venice(let pays) = way { pays } else { nil }
            let fundingKind: SpendFundingKind = (route == .near || venicePays == .key) ? .accountCredit : .walletPayment
            let networkID: PaymentNetwork.ID? = switch route {
            case .zkapi: .ethereum
            case .venice: venicePays == .key ? nil : .base
            case .surplus: .base
            case .near: nil
            case .tempo, .local: .tempo
            }
            let spec = networkID.map(PaymentNetwork.network(for:))
            let providerName: String = switch route {
            case .zkapi: "zkapi"
            case .venice: "venice"
            case .surplus: "surplus"
            case .near: "near"
            case .tempo, .local: "boundless"
            }
            let assetName: String = switch route {
            case .zkapi: "ETH"
            case .venice: venicePays == .key ? "Venice credits" : (spec?.stableAsset ?? "USDC")
            case .surplus: spec?.stableAsset ?? "USDC"
            case .near: "NEAR credits"
            case .tempo, .local: spec?.stableAsset ?? "USDC.e"
            }
            let leavesSummary: String = switch route {
            case .near:
                effectivePolicy.maskEntities ? "E2EE & alias-shielded prompt" : "E2EE prompt (\(Near.encryptionLabel))"
            default:
                effectivePolicy.maskEntities ? "Rewritten & alias-shielded prompt" : "Rewritten prompt only"
            }
            let appName = appRecord?.name ?? "Connected App"
            let quote = SpendQuote(
                idempotencyKey: listed.uuidString,
                appID: side == .mac ? app : nil,
                service: "Connected App · \(appName)",
                provider: providerName,
                network: networkID,
                expectedChainID: spec?.chainID,
                asset: assetName,
                maxMicroUSD: estimatedMax,
                leavesThisMac: leavesSummary,
                fundingKind: fundingKind
            )
            let effectivePerCallLimit: UInt64? = switch (appPerCallLimit, grantBudgetRemaining) {
            case (let a?, let b?): min(a, b)
            case (let a?, nil): a
            case (nil, let b?): b
            case (nil, nil): nil
            }
            let decision = await parts.spendLedger.authorize(
                quote,
                policy: spendPolicy,
                appDailyLimitMicroUSD: appDailyLimit,
                appMonthlyLimitMicroUSD: appMonthlyLimit,
                appPerCallLimitMicroUSD: effectivePerCallLimit)
            spendSnapshot = await parts.spendLedger.snapshot()
            switch decision {
            case .approved(let id):
                reservationID = id
                note(listed) {
                    $0.reservedMicroUSD = estimatedMax
                    $0.spendStatus = .reserved
                }
            case .idempotentReplay:
                throw Failure(409, "duplicate_request", "This payment authorization was already settled.")
            case .rejected(let rejection):
                switch rejection {
                case .ledgerCorrupted:
                    throw Failure(503, "spend_ledger_corrupted", rejection.message)
                case .clockRollback:
                    throw Failure(503, "spend_clock_rollback", rejection.message)
                default:
                    throw Failure(402, "budget_limit_exceeded", rejection.message)
                }
            }
            spendMethod = switch route {
            case .zkapi: "Ethereum ETH deposit (zkAPI)"
            case .venice:
                venicePays == .key ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)"
            case .surplus: "Surplus · Base USDC x402 / API key"
            case .near: "NEAR AI account (API key)"
            case .tempo, .local: "Tempo USDC.e wallet (Boundless)"
            }
            spendDetail = switch route {
            case .near:
                "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) compute budget (NEAR AI account · \(Near.encryptionLabel))."
            case .venice where fundingKind == .accountCredit:
                "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) compute budget (Venice account credits)."
            case .surplus:
                "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) (Surplus Base USDC x402 / API key)."
            default:
                "Reserved up to \(ArcUSDC(microUnits: estimatedMax).formattedUSD) (pending settlement)."
            }
        } else {
            estimatedMax = 0
            spendMethod = "Free"
            spendDetail = "Runs on this Mac ($0)."
        }

        // Capture immutable "What Cloak sent" receipt for cloud routes right at dispatch.
        if route.isCloud {
            let wireMessages = Self.extractWireMessages(from: outboundBody)
            let outgoingText = wireMessages.last(where: { $0.role == "user" })?.content
                ?? wireMessages.last?.content
                ?? pairs.last?.sent
                ?? ""
            let replacements = CloudRequestReplacement.extract(from: appliedMapSnapshot.aliases, in: wireMessages)
            let priorCount = max(0, wireMessages.count - 1)
            let includedContext = CloudIncludedContext(
                priorTurnCount: priorCount,
                projectName: projectName,
                privateTermsCount: effectivePolicy.privateTerms.count,
                localContextExcludedNote: "Sent by \(appRecord?.name ?? "Connected App") through Cloak. Cloak applied the Firewall before sending.")
            let prepared = PreparedCloudRequest(
                conversationID: app,
                turnID: listed,
                providerName: route.providerName,
                modelName: effectiveModel,
                destination: destination,
                transport: parts.routeTransportDescription(route),
                outgoingText: outgoingText,
                wireMessages: wireMessages,
                replacements: replacements,
                replacementCount: max(maskedCount, replacements.count),
                includedContext: includedContext,
                spending: CloudSpendingSummary(method: spendMethod, detail: spendDetail),
                rewrittenLocally: rewrittenLocally,
                restoresInReply: restoreAliases,
                degradedNotice: degradedPrivacyReason)
            let receipt = SentCloudReceipt(from: prepared, sentAt: .now)
            note(listed) { $0.sentReceipt = receipt }
        }

        return Ready(
            app: app, listed: listed, body: outboundBody, identity: identity,
            streaming: asked.streaming, anthropicModel: anthropic ? clientModel : nil,
            reservationID: reservationID, estimatedMaxMicroUSD: estimatedMax,
            pricing: modelPricing, restoreAliases: restoreAliases,
            degradedPrivacyReason: degradedPrivacyReason, way: way)
    }

    /// Extracts ordered text messages from the final outbound OpenAI request JSON
    /// for Connected Apps' immutable "What Cloak sent" receipt.
    private nonisolated static func extractWireMessages(from body: Data) -> [CloudWireMessage] {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
            let rawMessages = root["messages"] as? [[String: Any]]
        else { return [] }
        var out: [CloudWireMessage] = []
        for (idx, msg) in rawMessages.enumerated() {
            let role = (msg["role"] as? String) ?? "user"
            let text: String
            if let str = msg["content"] as? String {
                text = str
            } else if let parts = msg["content"] as? [[String: Any]] {
                let texts = parts.compactMap { part -> String? in
                    if let t = part["text"] as? String { return t }
                    if (part["type"] as? String) == "image_url" { return "[image]" }
                    return nil
                }
                text = texts.joined(separator: "\n")
            } else if let toolCalls = msg["tool_calls"] as? [[String: Any]], !toolCalls.isEmpty {
                let names = toolCalls.compactMap { ($0["function"] as? [String: Any])?["name"] as? String }
                text = "[tool_calls: \(names.joined(separator: ", "))]"
            } else {
                continue
            }
            out.append(CloudWireMessage(index: idx, role: role, content: text))
        }
        return out
    }

    /// Sends a ready request, which pays for it: through the payer, in its
    /// turn, or from the Tempo wallet. Once handed on it is not cut short
    /// for an app that leaves (`routing`): the payer gives no sign of when
    /// it asks for the request's key, and one cut after that may be charged;
    /// the Tempo wallet's exchange, once begun, runs to its end.
    private func send(_ ready: Ready) async -> Routed {
        var providerResponded = false
        var dispatchedPaidRequest = false
        var definitePreChargeStop = false
        var tempoVoucherDeltaMicroUSD: UInt64?
        do throws(Failure) {
            guard !Task.isCancelled else { throw .stopped }
            let completion: Data
            switch ready.way {
            case .payer:
                dispatchedPaidRequest = true
                do {
                    completion = try await parts.queue.complete(ready.body, identity: ready.identity, rank: .door)
                } catch {
                    if [.unreachable, .noDeposit, .withdrawing, .busy, .modelUnavailable, .depositTooLow, .torDown, .refused, .heldTooLong, .cancelled].contains(error.code) {
                        definitePreChargeStop = true
                    }
                    logger.error("door payment stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .private)")
                    throw Failure(error)
                }
            case .wallet(let deposits):
                dispatchedPaidRequest = true
                do {
                    let result = try await Remote.completeWithReceipt(
                        ready.body, identity: ready.identity, key: parts.key, deposits: deposits,
                        exchange: parts.exchange, attributeCloak: parts.boundlessAttribution())
                    completion = result.completion
                    tempoVoucherDeltaMicroUSD = result.voucherDeltaMicroUSD
                } catch {
                    if [.noFunds, .walletRefused, .modelUnavailable, .torDown, .torExitBlocked, .unreachable].contains(error.code) {
                        definitePreChargeStop = true
                    }
                    logger.error("door send stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .private)")
                    throw Failure(error)
                }
            case .local:
                do {
                    completion = try await parts.localComplete(ready.body)
                } catch let failure as Failure {
                    throw failure
                } catch {
                    logger.error("door local completion failed: \(String(describing: error), privacy: .private)")
                    throw Failure(503, "local_failed", error.localizedDescription)
                }
            case .near:
                dispatchedPaidRequest = true
                do {
                    completion = try await parts.nearComplete(ready.body)
                } catch let stop as NearStop {
                    if !stop.sent { definitePreChargeStop = true }
                    logger.error("door NEAR stopped: \(stop.kind.rawValue, privacy: .public) \(stop.text, privacy: .private)")
                    if stop.kind == .key {
                        throw Failure(401, "near_auth_failed", "NEAR AI rejected the configured API key.")
                    }
                    throw Failure(stop.sent ? 502 : 503, "near_\(stop.kind.rawValue)", stop.text)
                } catch let failure as Failure {
                    if failure.code == "near_unavailable" { definitePreChargeStop = true }
                    throw failure
                } catch {
                    logger.error("door NEAR completion failed: \(String(describing: error), privacy: .private)")
                    throw Failure(502, "near_failed", error.localizedDescription)
                }
            case .venice:
                dispatchedPaidRequest = true
                do {
                    completion = try await parts.veniceComplete(ready.body, ready.identity)
                } catch let stop as VeniceStop {
                    if !stop.sent { definitePreChargeStop = true }
                    logger.error("door Venice stopped: \(stop.kind.rawValue, privacy: .public) \(stop.text, privacy: .private)")
                    if stop.kind == .key || stop.kind == .signIn {
                        throw Failure(401, "venice_auth_failed", stop.kind.words)
                    }
                    if stop.kind == .noBalance {
                        throw Failure(402, "no_balance", stop.kind.words)
                    }
                    throw Failure(stop.sent ? 502 : 503, "venice_\(stop.kind.rawValue)", stop.kind.words)
                } catch let failure as Failure {
                    if failure.code == "venice_unavailable" { definitePreChargeStop = true }
                    throw failure
                } catch {
                    logger.error("door Venice completion failed: \(String(describing: error), privacy: .private)")
                    throw Failure(502, "venice_failed", error.localizedDescription)
                }
            case .surplus:
                dispatchedPaidRequest = true
                do {
                    completion = try await parts.surplusComplete(ready.body, ready.identity)
                } catch let stop as SurplusStop {
                    if !stop.sent { definitePreChargeStop = true }
                    logger.error("door Surplus stopped: \(stop.kind.rawValue, privacy: .public) \(stop.text, privacy: .private)")
                    if stop.kind == .badKey {
                        throw Failure(401, "surplus_auth_failed", stop.text)
                    }
                    if stop.kind == .noFunds || stop.kind == .exceedsTurnSpendCap || stop.kind == .permit2AllowanceRequired {
                        throw Failure(402, "surplus_\(stop.kind.rawValue)", stop.text)
                    }
                    throw Failure(stop.sent ? 502 : 503, "surplus_\(stop.kind.rawValue)", stop.text)
                } catch let failure as Failure {
                    if failure.code == "surplus_unavailable" { definitePreChargeStop = true }
                    throw failure
                } catch {
                    logger.error("door Surplus completion failed: \(String(describing: error), privacy: .private)")
                    throw Failure(502, "surplus_failed", error.localizedDescription)
                }
            }
            // The provider has returned a paid response: from this point on, a local
            // response-parsing error MUST NOT release the reservation.
            providerResponded = true
            var completionData = completion
            var restoredCount = 0
            if ready.restoreAliases, let map = redactionMaps[ready.app], !map.isEmpty {
                let (restored, count) = PrivacyShield.restoreCompletionJSON(completionData, map: map)
                completionData = restored
                restoredCount = count
            }
            if restoredCount > 0 {
                note(ready.listed) { entry in
                    entry.restoredPlaceholderCount = restoredCount
                    entry.sentReceipt?.restoredPlaceholderCount = restoredCount
                }
            }
            var response: HTTPResponse
            if let anthropicModel = ready.anthropicModel {
                response = try Anthropic.answer(completionData, requestedModel: anthropicModel, streaming: ready.streaming)
            } else {
                response = try Asked.answer(completionData, streaming: ready.streaming)
            }
            if ready.degradedPrivacyReason != nil {
                response.headers.append(("X-Cloak-Privacy-Mode", "degraded-regex-only"))
            }
            if let reservationID = ready.reservationID {
                if case .venice(let pays) = ready.way {
                    if let reported = VeniceCost.parse(fromCompletionJSON: completion) {
                        let charge = reported.totalComputeMicroUSD ?? 0
                        await parts.spendLedger.settle(
                            reservationID: reservationID,
                            actualMicroUSD: charge,
                            costSource: .reported,
                            diemCreditsMicroUSD: reported.diemMicroUnits,
                            usdCreditsMicroUSD: reported.usdMicroUnits)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt.forVeniceCompletion(
                            pays: pays,
                            usageCost: reported,
                            promptTokens: nil,
                            answerTokens: nil)
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = charge
                            entry.spendStatus = .settled
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "\(reported.formattedSummary) (reserved up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    } else if let estimated = Self.estimatedMicroUSDFromUsage(from: completion, pricing: ready.pricing) {
                        await parts.spendLedger.settle(
                            reservationID: reservationID,
                            actualMicroUSD: estimated,
                            costSource: .estimated,
                            diemCreditsMicroUSD: nil,
                            usdCreditsMicroUSD: nil)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt(
                            fundingKind: pays == .key ? .accountCredit : .walletPayment,
                            costSource: .estimated,
                            status: .estimated,
                            computeValueMicroUSD: estimated,
                            note: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) compute value from token counts (Venice omitted cost).")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = estimated
                            entry.spendStatus = .settled
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) compute usage (Venice omitted cost; reserved up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    } else {
                        // Venice omitted both `cost` and `usage`: never fabricate zero — retain conservative budget hold as unknown/ambiguous.
                        await parts.spendLedger.markAmbiguous(reservationID: reservationID)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt.unresolvedVenice(
                            pays: pays,
                            reason: "provider omitted cost and token counts")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = ready.estimatedMaxMicroUSD
                            entry.spendStatus = .ambiguous
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Usage unknown — Venice omitted cost and token counts (conservatively counted up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    }
                } else if case .wallet = ready.way {
                    if let delta = tempoVoucherDeltaMicroUSD, delta > 0 {
                        await parts.spendLedger.settle(
                            reservationID: reservationID,
                            actualMicroUSD: delta,
                            costSource: .reported)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt.forBoundlessCompletion(
                            voucherDeltaMicroUSD: delta,
                            promptTokens: nil,
                            answerTokens: nil)
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = delta
                            entry.spendStatus = .settled
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Channel voucher: \(ArcUSDC(microUnits: delta).formattedUSD) USDC.e (reserved up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    } else if let estimated = Self.estimatedMicroUSDFromUsage(from: completion, pricing: ready.pricing) {
                        await parts.spendLedger.settle(
                            reservationID: reservationID,
                            actualMicroUSD: estimated,
                            costSource: .estimated)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt(
                            fundingKind: .walletPayment,
                            costSource: .estimated,
                            status: .estimated,
                            computeValueMicroUSD: estimated,
                            railLabel: "Tempo USDC.e wallet (Boundless)",
                            note: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) USDC.e from token counts on Tempo.")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = estimated
                            entry.spendStatus = .settled
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) USDC.e (reserved up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    } else {
                        await parts.spendLedger.markAmbiguous(reservationID: reservationID)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt.unresolvedBoundless(reason: "provider omitted voucher delta and token counts")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = ready.estimatedMaxMicroUSD
                            entry.spendStatus = .ambiguous
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Usage unknown — Boundless omitted voucher delta and token counts (conservatively counted up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    }
                } else if case .near = ready.way {
                    if let estimated = Self.estimatedMicroUSDFromUsage(from: completion, pricing: ready.pricing) {
                        await parts.spendLedger.settle(
                            reservationID: reservationID,
                            actualMicroUSD: estimated,
                            costSource: .estimated)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt(
                            fundingKind: .accountCredit,
                            costSource: .estimated,
                            status: .estimated,
                            computeValueMicroUSD: estimated,
                            railLabel: "NEAR AI account (API key)",
                            note: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) compute value from NEAR token counts (no wallet transfer).")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = estimated
                            entry.spendStatus = .settled
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) compute usage on your NEAR AI account (reserved up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    } else {
                        await parts.spendLedger.markAmbiguous(reservationID: reservationID)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt.unresolvedNear(reason: "provider omitted token counts")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = ready.estimatedMaxMicroUSD
                            entry.spendStatus = .ambiguous
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Usage unknown — NEAR omitted token counts (conservatively counted up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    }
                } else if case .surplus = ready.way {
                    if let estimated = Self.estimatedMicroUSDFromUsage(from: completion, pricing: ready.pricing) {
                        await parts.spendLedger.settle(
                            reservationID: reservationID,
                            actualMicroUSD: estimated,
                            costSource: .estimated)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt(
                            fundingKind: .walletPayment,
                            costSource: .estimated,
                            status: .estimated,
                            computeValueMicroUSD: estimated,
                            railLabel: "Surplus · Base USDC x402 / Key",
                            note: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) compute value from Surplus token counts.")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = estimated
                            entry.spendStatus = .settled
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) compute usage on Surplus (reserved up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    } else {
                        await parts.spendLedger.markAmbiguous(reservationID: reservationID)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt.unresolvedSurplus(reason: "provider omitted token counts")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = ready.estimatedMaxMicroUSD
                            entry.spendStatus = .ambiguous
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Usage unknown — Surplus omitted token counts (conservatively counted up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    }
                } else {
                    // zkAPI (Anon Inference ETH deposit)
                    if let estimated = Self.estimatedMicroUSDFromUsage(from: completion, pricing: ready.pricing) {
                        await parts.spendLedger.settle(
                            reservationID: reservationID,
                            actualMicroUSD: estimated,
                            costSource: .estimated)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt(
                            fundingKind: .walletPayment,
                            costSource: .estimated,
                            status: .estimated,
                            computeValueMicroUSD: estimated,
                            railLabel: "Ethereum ETH deposit (zkAPI)",
                            note: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) compute value from token counts (settled in ETH from your zkAPI deposit).")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = estimated
                            entry.spendStatus = .settled
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Estimated \(ArcUSDC(microUnits: estimated).formattedUSD) compute usage from zkAPI ETH deposit (reserved up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    } else {
                        await parts.spendLedger.markAmbiguous(reservationID: reservationID)
                        spendSnapshot = await parts.spendLedger.snapshot()
                        let usageReceipt = CloudUsageReceipt.unresolvedZkAPI(reason: "provider omitted token counts")
                        note(ready.listed) { entry in
                            entry.chargedMicroUSD = ready.estimatedMaxMicroUSD
                            entry.spendStatus = .ambiguous
                            entry.sentReceipt?.usage = usageReceipt
                            entry.sentReceipt?.spending = CloudSpendingSummary(
                                method: usageReceipt.spendingSummaryMethod,
                                detail: "Usage unknown — Anon Inference omitted token counts (conservatively counted up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD)).")
                        }
                    }
                }
                if let charged = requests.first(where: { $0.id == ready.listed })?.chargedMicroUSD, charged > 0 {
                    permissionCenter.recordInferenceSpend(for: ready.app, microUSD: charged)
                }
            }
            parts.onRailOutcome(ready.way.route, true, nil)
            return .sent(ready.listed, .success(response))
        } catch {
            parts.onRailOutcome(ready.way.route, false, error.code)
            if let reservationID = ready.reservationID {
                let finalStatus: SpendReceipt.Status
                if providerResponded {
                    // Payment succeeded on the provider side, but translating/parsing the
                    // reply failed locally: mark ambiguous so the daily budget is never falsely refunded.
                    await parts.spendLedger.markAmbiguous(reservationID: reservationID)
                    finalStatus = .ambiguous
                } else if dispatchedPaidRequest, !definitePreChargeStop, !Self.isDefinitePreChargeFailure(error) {
                    await parts.spendLedger.markAmbiguous(reservationID: reservationID)
                    finalStatus = .ambiguous
                } else {
                    await parts.spendLedger.release(reservationID: reservationID, failed: true)
                    finalStatus = .failed
                }
                spendSnapshot = await parts.spendLedger.snapshot()
                if finalStatus == .ambiguous && ready.estimatedMaxMicroUSD > 0 {
                    permissionCenter.recordInferenceSpend(for: ready.app, microUSD: ready.estimatedMaxMicroUSD)
                }
                note(ready.listed) { entry in
                    entry.spendStatus = finalStatus
                    if finalStatus == .ambiguous {
                        entry.chargedMicroUSD = ready.estimatedMaxMicroUSD
                        switch ready.way {
                        case .venice(let pays):
                            entry.sentReceipt?.usage = CloudUsageReceipt.unresolvedVenice(pays: pays)
                        case .surplus:
                            entry.sentReceipt?.usage = CloudUsageReceipt.unresolvedSurplus()
                        case .wallet:
                            entry.sentReceipt?.usage = CloudUsageReceipt.unresolvedBoundless()
                        case .near:
                            entry.sentReceipt?.usage = CloudUsageReceipt.unresolvedNear()
                        case .payer:
                            entry.sentReceipt?.usage = CloudUsageReceipt.unresolvedZkAPI()
                        case .local:
                            break
                        }
                    }
                    if let existing = entry.sentReceipt?.spending {
                        let summary: String = switch finalStatus {
                        case .ambiguous:
                            "Ambiguous charge (conservatively counted up to \(ArcUSDC(microUnits: ready.estimatedMaxMicroUSD).formattedUSD))."
                        case .failed, .released:
                            "No charge (reservation released after pre-charge stop)."
                        case .settled, .reserved:
                            existing.detail
                        }
                        entry.sentReceipt?.spending = CloudSpendingSummary(method: existing.method, detail: summary)
                    }
                }
            }
            return .sent(ready.listed, .failure(error))
        }
    }

    private nonisolated static let fallbackInputPerMillionUSD: Double = 5.0
    private nonisolated static let fallbackOutputPerMillionUSD: Double = 15.0
    private nonisolated static let defaultUnboundedOutputTokens: Int = 4_096
    private nonisolated static let minAllowedOutputTokens: Int = 64

    /// Errors known to fail BEFORE any upstream provider charge occurs.
    /// `"stopped"` is intentionally excluded: pre-dispatch cancellation happens
    /// while `dispatchedPaidRequest == false` (releasing cleanly), whereas a
    /// post-dispatch stop may occur after upstream payment submission and must
    /// conservatively mark `.ambiguous` so the spend cap cannot be bypassed.
    internal nonisolated static func isDefinitePreChargeFailure(_ error: Failure) -> Bool {
        if [400, 401, 402, 403, 404, 429].contains(error.status) { return true }
        return ["no_funds", "no_wallet", "model_not_found", "model_unavailable"].contains(error.code)
    }

    /// Overflow-safe conversion of `ceil(tokens * ratePerMillion)` into micro-USD.
    /// Prevents SIGILL traps when untrusted clients send huge `max_tokens` values.
    private nonisolated static func safeMicroUSD(tokens: Int, ratePerMillion: Double) -> UInt64 {
        guard tokens > 0, ratePerMillion.isFinite, ratePerMillion > 0 else { return 0 }
        let product = ceil(Double(tokens) * ratePerMillion)
        if !product.isFinite || product >= Double(UInt64.max) {
            return UInt64.max
        }
        return UInt64(product)
    }

    /// Computes a worst-case micro-USD reservation from request size, output token cap,
    /// and model pricing / zkAPI protocol caps. When `policyEnabled` is true and the client
    /// omitted `max_tokens`/`max_completion_tokens`, injects an output token cap bounded to
    /// the remaining budget so the provider cannot run away past the user's limit.
    private nonisolated static func planSpendAndCapOutput(
        body: Data,
        pricing: ModelPricing?,
        fallbackMinMicroUSD: UInt64,
        policyEnabled: Bool,
        effectiveCapMicroUSD: UInt64
    ) -> (body: Data, estimatedMaxMicroUSD: UInt64) {
        let inputRate = pricing?.inputPerMillionUSD ?? Self.fallbackInputPerMillionUSD
        let outputRate = pricing?.outputPerMillionUSD ?? Self.fallbackOutputPerMillionUSD
        let inputTokens = max(1, (body.count + 2) / 3)
        let inputCostMicroUSD = Self.safeMicroUSD(tokens: inputTokens, ratePerMillion: inputRate)
        let protoCap = pricing?.protocolCapMicroUSD ?? 0

        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            let defaultOutCost = Self.safeMicroUSD(tokens: Self.defaultUnboundedOutputTokens, ratePerMillion: outputRate)
            let total = inputCostMicroUSD.saturatingAdd(defaultOutCost)
            return (body, max(fallbackMinMicroUSD, protoCap, total))
        }

        let explicitMaxTokens = (root["max_completion_tokens"] as? Int) ?? (root["max_tokens"] as? Int)
        if let maxOut = explicitMaxTokens, maxOut > 0 {
            let outputCostMicroUSD = Self.safeMicroUSD(tokens: maxOut, ratePerMillion: outputRate)
            let tokenTotal = inputCostMicroUSD.saturatingAdd(outputCostMicroUSD)
            return (body, max(fallbackMinMicroUSD, protoCap, tokenTotal))
        }

        // Client omitted an output token limit. When Spend Guardrails are active,
        // bound `max_tokens` to what fits inside `effectiveCapMicroUSD` so an
        // unbounded completion cannot silently blow past the configured cap.
        if policyEnabled {
            if inputCostMicroUSD < effectiveCapMicroUSD {
                let remainingForOutput = effectiveCapMicroUSD - inputCostMicroUSD
                let safeOutputRate = max(0.01, outputRate)
                let rawAffordable = floor(Double(remainingForOutput) / safeOutputRate)
                let affordableTokens = rawAffordable >= Double(16_384) ? 16_384 : Int(max(0, rawAffordable))
                if affordableTokens >= Self.minAllowedOutputTokens {
                    let cappedTokens = min(affordableTokens, 16_384)
                    root["max_tokens"] = cappedTokens
                    let cappedBody = (try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes])) ?? body
                    let outputCostMicroUSD = Self.safeMicroUSD(tokens: cappedTokens, ratePerMillion: outputRate)
                    let boundedTotal = inputCostMicroUSD.saturatingAdd(outputCostMicroUSD)
                    return (cappedBody, max(fallbackMinMicroUSD, protoCap, boundedTotal))
                }
            }
            // Input + minimum reply already exceeds the remaining budget cap.
            let minReplyCost = UInt64(ceil(Double(Self.minAllowedOutputTokens) * outputRate))
            let minNeeded = inputCostMicroUSD.saturatingAdd(minReplyCost)
            return (body, max(fallbackMinMicroUSD, protoCap, minNeeded, effectiveCapMicroUSD.saturatingAdd(1)))
        }

        let defaultOutCost = UInt64(ceil(Double(Self.defaultUnboundedOutputTokens) * outputRate))
        let total = inputCostMicroUSD.saturatingAdd(defaultOutCost)
        return (body, max(fallbackMinMicroUSD, protoCap, total))
    }

    /// Computes estimated micro-USD strictly from provider token counts + model pricing,
    /// returning `nil` when token usage is missing (so callers can distinguish unknown vs estimated).
    private nonisolated static func estimatedMicroUSDFromUsage(from completion: Data, pricing: ModelPricing?) -> UInt64? {
        guard let object = try? JSONSerialization.jsonObject(with: completion) as? [String: Any],
            let usage = object["usage"] as? [String: Any]
        else { return nil }
        let input = (usage["prompt_tokens"] as? Int) ?? (usage["input_tokens"] as? Int) ?? 0
        let output = (usage["completion_tokens"] as? Int) ?? (usage["output_tokens"] as? Int) ?? 0
        guard input > 0 || output > 0 else { return nil }
        let inputRate = pricing?.inputPerMillionUSD ?? Self.fallbackInputPerMillionUSD
        let outputRate = pricing?.outputPerMillionUSD ?? Self.fallbackOutputPerMillionUSD
        let micro = UInt64(ceil((Double(input) * inputRate) + (Double(output) * outputRate)))
        return max(1, micro)
    }

    /// Computes actual spend from provider token counts and real model pricing WITHOUT
    /// artificially clipping larger responses down to the initial reservation estimate.
    private nonisolated static func actualMicroUSD(from completion: Data, pricing: ModelPricing?, fallback: UInt64) -> UInt64 {
        Self.estimatedMicroUSDFromUsage(from: completion, pricing: pricing) ?? fallback
    }

    /// Extracts protocol cap (`oaRequestLimitMicroUsd`) and per-million token pricing
    /// for `modelID` from a provider's `/v1/models` JSON response.
    private nonisolated static func modelPricing(in list: Data, for modelID: String) -> ModelPricing? {
        guard let root = try? JSONSerialization.jsonObject(with: list) as? [String: Any],
            let models = root["data"] as? [[String: Any]],
            let match = models.first(where: { ($0["id"] as? String) == modelID })
        else { return nil }

        let protocolCap: UInt64? = {
            if let v = match["oaRequestLimitMicroUsd"] as? UInt64 { return v }
            if let v = match["oaRequestLimitMicroUsd"] as? Int, v > 0 { return UInt64(v) }
            if let s = match["oaRequestLimitMicroUsd"] as? String, let v = UInt64(s) { return v }
            return nil
        }()

        var inputPerMillion: Double?
        var outputPerMillion: Double?
        if let pricing = match["pricing"] as? [String: Any] {
            // Boundless / Venice format: USD per 1,000,000 tokens (`input`, `output`).
            if let inp = Self.doubleValue(pricing["input"]), inp >= 0 { inputPerMillion = inp }
            if let out = Self.doubleValue(pricing["output"]), out >= 0 { outputPerMillion = out }
            // OpenRouter / zkAPI format: USD per single token (`prompt`, `completion`).
            if inputPerMillion == nil, let prompt = Self.doubleValue(pricing["prompt"]), prompt >= 0 {
                inputPerMillion = prompt * 1_000_000.0
            }
            if outputPerMillion == nil, let comp = Self.doubleValue(pricing["completion"]), comp >= 0 {
                outputPerMillion = comp * 1_000_000.0
            }
        }
        guard protocolCap != nil || inputPerMillion != nil || outputPerMillion != nil else { return nil }
        return ModelPricing(
            protocolCapMicroUSD: protocolCap,
            inputPerMillionUSD: inputPerMillion,
            outputPerMillionUSD: outputPerMillion)
    }

    private nonisolated static func doubleValue(_ raw: Any?) -> Double? {
        if let d = raw as? Double { return d }
        if let i = raw as? Int { return Double(i) }
        if let s = raw as? String { return Double(s) }
        return nil
    }

    /// Each user message with text, as the app wrote it (its draft's texts)
    /// and as it goes (`sent`, the messages `Memory.rewrite` returns, in the
    /// same order), read off the main thread.
    @concurrent
    private static func pairs(_ asked: Asked, sent: [[UInt8]]) async -> [AgentRequest.Message] {
        zip(asked.messages, sent).compactMap { message, sent in
            guard let draft = message.draft, let text = text(ofUser: sent) else { return nil }
            return AgentRequest.Message(written: draft.texts.joined(separator: "\n"), sent: text)
        }
    }

    /// Changes a listed request, while it is still in the list.
    private func note(_ id: AgentRequest.ID, _ change: (inout AgentRequest) -> Void) {
        guard let index = requests.firstIndex(where: { $0.id == id }) else { return }
        change(&requests[index])
    }

    /// The conversations' key, which seals the deposit as it seals the apps:
    /// as read with the apps, or, when there are none (as for the agent's
    /// requests before any app is added), found or made now.
    private func sealing() async throws(Failure) -> SymmetricKey {
        if case .loading(let task) = access {
            await task.value
        }
        switch access {
        case .read(let key?):
            return key
        case .read(nil):
            do {
                guard let key = try await parts.sealing() else { throw CocoaError(.fileReadNoPermission) }
                access = .read(key)
                return key
            } catch {
                logger.error("cannot get the key for the deposit: \(String(describing: error), privacy: .public)")
                throw Failure(502, "failed", "Cloak couldn't read its key.")
            }
        case .unread, .loading, .failed:
            throw .stopped
        }
    }

    /// The model names in the provider's list (`data[].id`), preserving provider order.
    private static func orderedIDs(_ list: Data) -> [String]? {
        let bytes = [UInt8](list)
        guard let data = try? GoJSON.read(bytes).members?["data"], case .array(let models) = data.value else { return nil }
        return models.compactMap { model in
            guard case .string(let id)? = model.members?["id"]?.value else { return nil }
            return id
        }
    }
}

private extension UInt64 {
    func saturatingAdd(_ other: UInt64) -> UInt64 {
        let (sum, overflow) = addingReportingOverflow(other)
        return overflow ? .max : sum
    }
}
