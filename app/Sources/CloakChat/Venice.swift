import Foundation

// Venice (venice.ai), a provider inside Token Inference: each message goes,
// reworded on this Mac, to one model on Venice's live list, paid by the
// owner's own Venice key or by a wallet's Venice credit (VeniceWallet.swift).
// This side builds each request and reads each answer; carrying them, from
// the guest through Tor, is the transport's (docs/venice.md, "Transport").

/// One request for Venice's API, at `https://api.venice.ai/api/v1/`.
public struct VeniceRequest: Sendable, Equatable {
    public let method: String
    public let url: URL
    /// Names in lower case. May hold the key or a signed sign-in.
    public let headers: [String: String]
    public let body: Data?
}

extension VeniceRequest: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    /// The method and path alone: never a header nor the body, so that no log
    /// line shows the key, a signature or a message.
    public var description: String { "\(method) \(url.path)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["request": description]) }
}

/// Venice's answer as it arrives: its status and headers, then its body in
/// pieces.
public struct VeniceResponse: Sendable {
    public let status: Int
    /// Names in lower case.
    public let headers: [String: String]
    public let body: AsyncThrowingStream<Data, any Error>

    public init(status: Int, headers: [String: String], body: AsyncThrowingStream<Data, any Error>) {
        self.status = status
        self.headers = headers
        self.body = body
    }
}

/// The transport could not carry a request; `sent`, whether any of it may
/// have reached Venice.
public struct VeniceUnreachable: Error, Sendable {
    public let sent: Bool

    public init(sent: Bool) {
        self.sent = sent
    }
}

/// Carries one request to Venice and gives back its answer.
public typealias VeniceTransport = @Sendable (VeniceRequest) async throws(VeniceUnreachable) -> VeniceResponse

/// How requests are paid for: the owner's own Venice key, or a wallet's
/// Venice credit, signed for by `VeniceSigner`.
public enum VeniceAuth: Sendable {
    case key(String)
    case wallet(VeniceSigner)
}

extension VeniceAuth: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    /// Which of the two, never the key.
    public var description: String {
        switch self {
        case .key: "key"
        case .wallet: "wallet"
        }
    }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["auth": description]) }
}

/// A model's privacy mode, as Venice names it
/// (docs.venice.ai/overview/privacy). A message goes to a TEE model
/// unencrypted, so Venice runs it as TEE, never as E2EE.
public enum VeniceTier: String, Codable, Sendable, CaseIterable {
    case anonymous, `private`, tee

    /// Venice's own word.
    public var name: String {
        switch self {
        case .anonymous: "Anonymous"
        case .private: "Private"
        case .tee: "TEE"
        }
    }

    /// What Venice says the tier means, and what it does not mean, for a
    /// tooltip.
    public var about: String {
        switch self {
        case .anonymous:
            "Venice's word for this model. Venice sends your messages to the model's own company without your Venice account. That company can read them and may keep them."
        case .private:
            "Venice's word for this model. Venice says the model keeps nothing once it answers, by contract. Venice and the model's host can still read your messages, and Cloak cannot check what they keep."
        case .tee:
            "Venice's word for this model. Venice says the model runs in sealed hardware that can prove what it runs, and keeps nothing once it answers. Cloak does not check that proof, and Venice can still read your messages on their way in."
        }
    }

    /// Venice's `privacy` field says `private`: the models a picker offers
    /// until its owner chooses to see the rest.
    public var isVenicePrivate: Bool { self != .anonymous }
}

/// One text model on Venice's list.
public struct VeniceModel: Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public let tier: VeniceTier
    /// Venice says it is offline for now.
    public let offline: Bool
    /// Venice may answer requests for this model from another one
    /// (`deprecation.autoRemap`).
    public let remapped: Bool
    public let context: Int
    /// Venice's prices, in US dollars for a million tokens.
    public let input: Decimal
    public let output: Decimal
}

/// What a Venice chat keeps: its model, tier, and payment route when the chat
/// began. A chat never moves to another model, tier, or payment route.
public struct VeniceChat: Codable, Sendable, Equatable {
    public enum Pays: String, Codable, Sendable, CaseIterable {
        case wallet
        case key
    }

    public let model: String
    public let tier: VeniceTier
    public let pays: Pays

    public init(model: String, tier: VeniceTier, pays: Pays = .wallet) {
        self.model = model
        self.tier = tier
        self.pays = pays
    }

    enum CodingKeys: String, CodingKey { case model, tier, pays }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        model = try container.decode(String.self, forKey: .model)
        tier = try container.decode(VeniceTier.self, forKey: .tier)
        pays = try container.decodeIfPresent(Pays.self, forKey: .pays) ?? .wallet
    }

    /// Stops, before anything is sent, unless `models` still has the chat's
    /// model at its tier, answering as itself.
    func check(in models: [VeniceModel]) throws(VeniceStop) {
        guard let model = models.first(where: { $0.id == self.model }), !model.remapped else {
            throw VeniceStop(.gone, sent: false, "the model is not listed, or Venice may answer for it from another")
        }
        guard model.tier == tier else { throw VeniceStop(.tierChanged, sent: false, "listed as \(model.tier.rawValue)") }
        guard !model.offline else { throw VeniceStop(.busy, sent: false, "listed as offline") }
    }
}

/// What the key, or the wallet, has to spend, plus optional account metadata
/// from `GET /api_keys/rate_limits` (epoch refresh, key expiration, bundled
/// credits, and per-model rate limits).
public struct VeniceAccount: Sendable, Equatable {
    public struct ModelRateLimit: Sendable, Equatable {
        public let model: String
        public let requestsPerMinute: Int?
        public let requestsPerDay: Int?
        public let tokensPerMinute: Int?
        public let tokensPerDay: Int?

        public init(
            model: String,
            requestsPerMinute: Int? = nil,
            requestsPerDay: Int? = nil,
            tokensPerMinute: Int? = nil,
            tokensPerDay: Int? = nil
        ) {
            self.model = model
            self.requestsPerMinute = requestsPerMinute
            self.requestsPerDay = requestsPerDay
            self.tokensPerMinute = tokensPerMinute
            self.tokensPerDay = tokensPerDay
        }
    }

    /// US dollars, when Venice says (`balances.USD` or x402 `balanceUsd`).
    public let usd: Decimal?
    /// Venice's own DIEM daily credit, when Venice says (`balances.DIEM`); for a key only.
    public let diem: Decimal?
    /// Bundled credits (`balances.BUNDLED_CREDITS`), when Venice says; for a key only.
    public let bundledCredits: Decimal?
    /// Venice says it may spend now (`accessPermitted` or x402 `canConsume`).
    public let canSpend: Bool
    /// When the current daily DIEM epoch resets (`nextEpochBegins`), when Venice says.
    public let nextEpochBegins: Date?
    /// When this API key expires (`keyExpiration`), when Venice sets an expiry.
    public let keyExpiration: Date?
    /// Per-model rate limits reported by Venice (`rateLimits`), when present.
    public let rateLimits: [ModelRateLimit]
    /// Local timestamp when Cloak successfully fetched this snapshot.
    public let checkedAt: Date?

    public init(
        usd: Decimal?,
        diem: Decimal?,
        canSpend: Bool,
        bundledCredits: Decimal? = nil,
        nextEpochBegins: Date? = nil,
        keyExpiration: Date? = nil,
        rateLimits: [ModelRateLimit] = [],
        checkedAt: Date? = nil
    ) {
        self.usd = usd
        self.diem = diem
        self.bundledCredits = bundledCredits
        self.canSpend = canSpend
        self.nextEpochBegins = nextEpochBegins
        self.keyExpiration = keyExpiration
        self.rateLimits = rateLimits
        self.checkedAt = checkedAt
    }

    /// True when Venice reported a `keyExpiration` at or before `now`.
    public func isExpired(at now: Date = .now) -> Bool {
        guard let keyExpiration else { return false }
        return keyExpiration <= now
    }

    /// True when the account has at least one reported positive credit balance
    /// (DIEM daily credit, USD credit, or bundled credit).
    public var hasPositiveCredit: Bool {
        (diem ?? 0) > 0 || (usd ?? 0) > 0 || (bundledCredits ?? 0) > 0
    }

    /// True when Venice reported all known credit balances explicitly as zero (or less).
    public var allReportedBalancesZero: Bool {
        let reported = [diem, usd, bundledCredits].compactMap { $0 }
        return !reported.isEmpty && reported.allSatisfy { $0 <= 0 }
    }

    /// Whether this Venice account is currently usable for inference: Venice
    /// permits access and the key has not passed its reported expiration.
    public func isUsable(at now: Date = .now) -> Bool {
        canSpend && !isExpired(at: now)
    }

    /// Human-readable countdown to `nextEpochBegins`, or `nil` when Venice
    /// did not report an epoch reset timestamp.
    public func nextRefreshText(now: Date = .now) -> String? {
        guard let nextEpochBegins else { return nil }
        let seconds = nextEpochBegins.timeIntervalSince(now)
        if seconds <= 60 { return "Refreshing now" }
        let totalMinutes = Int((seconds / 60).rounded(.up))
        let hours = totalMinutes / 60
        let minutes = totalMinutes % 60
        if hours >= 24 {
            let days = hours / 24
            let remHours = hours % 24
            if remHours > 0 {
                return "In \(days) \(days == 1 ? "day" : "days") \(remHours) \(remHours == 1 ? "hour" : "hours")"
            }
            return "In \(days) \(days == 1 ? "day" : "days")"
        }
        if hours >= 1 {
            if minutes >= 10 {
                return "In \(hours) \(hours == 1 ? "hour" : "hours") \(minutes) min"
            }
            return "In \(hours) \(hours == 1 ? "hour" : "hours")"
        }
        return "In \(totalMinutes) \(totalMinutes == 1 ? "minute" : "minutes")"
    }
}

/// Request cost reported by Venice, split by billing currency (`usd` and `diem`).
///
/// Venice documents that `cost.usd` can include bundled credits and that `cost`
/// may be omitted entirely (e.g. for earned credits). Missing fields therefore
/// remain `nil` rather than turning into fabricated zeroes.
public struct VeniceCost: Codable, Sendable, Equatable {
    /// USD-denominated credits consumed (may include bundled credits), when reported.
    public let usd: Decimal?
    /// DIEM daily credits consumed (1 DIEM = $1 compute capacity), when reported.
    public let diem: Decimal?

    public init(usd: Decimal?, diem: Decimal?) {
        self.usd = usd
        self.diem = diem
    }

    /// True when Venice reported at least one billing component.
    public var hasReportedComponent: Bool {
        usd != nil || diem != nil
    }

    /// Combined compute value in USD (`usd + diem`), or `nil` if neither
    /// component was reported.
    public var computeValueUSD: Decimal? {
        guard hasReportedComponent else { return nil }
        return max(Decimal(0), usd ?? 0) + max(Decimal(0), diem ?? 0)
    }

    /// Exact integer micro-USD for the reported positive DIEM component (`1 DIEM = 1_000_000` micro-units).
    /// Returns `nil` when DIEM was not reported or zero.
    public var diemMicroUnits: UInt64? {
        guard let diem, diem > 0 else { return nil }
        return Self.microUnits(from: diem)
    }

    /// Exact integer micro-USD for the reported positive USD/bundled credit component.
    /// Returns `nil` when USD was not reported or zero.
    public var usdMicroUnits: UInt64? {
        guard let usd, usd > 0 else { return nil }
        return Self.microUnits(from: usd)
    }

    /// Combined compute usage value in micro-USD (`diem + usd`), or `nil` when absent.
    public var totalComputeMicroUSD: UInt64? {
        guard let computeValueUSD else { return nil }
        return Self.microUnits(from: computeValueUSD)
    }

    /// Plain-English breakdown distinguishing DIEM credits from USD/bundled credits.
    public var formattedSummary: String {
        let diemVal = diem ?? 0
        let usdVal = usd ?? 0
        let hasDiem = diemVal > 0
        let hasUsd = usdVal > 0
        if hasDiem && hasUsd {
            return "\(Self.formatDIEM(diemVal)) DIEM + \(Self.formatUSD(usdVal)) USD/bundled credits"
        }
        if hasDiem {
            return "\(Self.formatDIEM(diemVal)) DIEM (\(Self.formatUSD(diemVal)) compute value)"
        }
        if hasUsd {
            return "\(Self.formatUSD(usdVal)) USD/bundled credits"
        }
        if hasReportedComponent {
            return "$0.00 reported"
        }
        return "Usage cost not reported"
    }

    /// Parses top-level `cost: { usd, diem }` from a non-streaming Venice
    /// `/chat/completions` JSON payload. Returns `nil` when `cost` is absent or empty.
    public static func parse(fromCompletionJSON data: Data) -> VeniceCost? {
        struct Envelope: Decodable {
            let cost: RawCost?
            struct RawCost: Decodable {
                let usd: Decimal?
                let diem: Decimal?
            }
        }
        guard let raw = try? JSONDecoder().decode(Envelope.self, from: data).cost else {
            return nil
        }
        let parsed = VeniceCost(usd: raw.usd, diem: raw.diem)
        return parsed.hasReportedComponent ? parsed : nil
    }

    private static func microUnits(from decimal: Decimal) -> UInt64 {
        guard decimal > 0 else { return 0 }
        let scaled = NSDecimalNumber(decimal: decimal * Decimal(1_000_000))
        let rounded = scaled.rounding(accordingToBehavior: nil)
        let value = rounded.int64Value
        return value > 0 ? UInt64(value) : 0
    }

    public static func formatDIEM(_ value: Decimal) -> String {
        value.formatted(.number.precision(.fractionLength(2...4)))
    }

    public static func formatUSD(_ value: Decimal) -> String {
        if value > 0 && value < Decimal(string: "0.01")! {
            return "$\(value.formatted(.number.precision(.fractionLength(2...6))))"
        }
        return value.formatted(.currency(code: "USD"))
    }
}

/// One answer, read whole.
public struct VeniceAnswer: Sendable, Equatable {
    public let text: String
    /// `stop`, or `length` when it ran out of room.
    public let finish: String
    public let promptTokens: Int?
    public let answerTokens: Int?
    /// What Venice says it cost in USD credits (may include bundled credits).
    /// Prefer `usageCost` to preserve DIEM + USD components distinctly.
    public let cost: Decimal?
    /// Full reported cost split by billing currency (`usd` and `diem`); `nil`
    /// when Venice omitted `cost` (never fabricated as zero).
    public let usageCost: VeniceCost?
    /// The wallet's Venice credit left, in US dollars; for a wallet only.
    public let balance: Decimal?

    public init(
        text: String,
        finish: String,
        promptTokens: Int?,
        answerTokens: Int?,
        cost: Decimal?,
        usageCost: VeniceCost? = nil,
        balance: Decimal?
    ) {
        self.text = text
        self.finish = finish
        self.promptTokens = promptTokens
        self.answerTokens = answerTokens
        self.usageCost = usageCost ?? cost.map { VeniceCost(usd: $0, diem: nil) }
        self.cost = cost ?? usageCost?.usd
        self.balance = balance
    }
}

/// Why a request stopped, and whether it may have reached Venice.
public struct VeniceStop: Error, Sendable, Equatable {
    public enum Kind: String, Sendable, CaseIterable {
        /// Venice turned the key down (401).
        case key
        /// The keychain did not return the key or wallet address.
        case keychain
        /// Venice turned the wallet's sign-in down (401).
        case signIn
        /// The signer did not sign.
        case signing
        /// Too little balance or credit (402).
        case noBalance
        /// The key reached the spending limit set on it (402 with a limit
        /// code).
        case spendLimit
        /// Venice's top-up terms do not name USDC on Base.
        case notUSDC
        /// The amount requested is below Venice's minimum top-up.
        case belowLeast
        /// Venice did not take a top-up's payment (400, 401 or 402 to it).
        case paymentRefused
        /// Too many requests (429).
        case rateLimit
        /// The chat's model is not listed, or Venice may answer for it from
        /// another, or Venice says it is not there (404, or 400
        /// `INVALID_MODEL`).
        case gone
        /// The chat's model is listed at another tier than when the chat
        /// began.
        case tierChanged
        /// The answer came from a model other than the chat's.
        case otherModel
        /// Venice refused it (403, or 401 `PRO_ONLY_MODEL`).
        case refused
        /// A Cloudflare or WAF challenge blocked this Tor exit node (HTML 403 or 520–526).
        case torExitBlocked
        /// The chat is longer than its model takes (413, or 400 with a
        /// context code).
        case tooLong
        /// The model is offline, overloaded or full (503, 429
        /// `MODEL_OVERLOADED`, or the list says offline).
        case busy
        /// Venice could not be reached, or the connection broke.
        case unreachable
        /// Anything else, or an answer that did not read.
        case failed
        /// Its task was cancelled.
        case cancelled

        /// One or two words for the chat.
        public var title: String {
            switch self {
            case .key: "Key refused"
            case .keychain: "Keychain unavailable"
            case .signIn: "Sign-in refused"
            case .signing: "Not signed"
            case .noBalance: "No funds"
            case .spendLimit: "Spend limit"
            case .notUSDC: "Wrong asset"
            case .belowLeast: "Amount too small"
            case .paymentRefused: "Not paid"
            case .rateLimit: "Try later"
            case .gone: "Model gone"
            case .tierChanged: "Tier changed"
            case .otherModel: "Other model"
            case .refused: "Refused"
            case .torExitBlocked: "Tor exit blocked"
            case .tooLong: "Too long"
            case .busy: "Busy"
            case .unreachable: "Tor connection failed"
            case .failed: "No answer over Tor"
            case .cancelled: "Stopped"
            }
        }

        /// A sentence for the chat: what happened, and what to do.
        public var words: String {
            switch self {
            case .key: "Venice turned down your key. Check it in Funds."
            case .keychain: "Cloak couldn't read your Venice credentials from this Mac's keychain."
            case .signIn: "Venice turned down the wallet's sign-in. Send again."
            case .signing: "Cloak could not sign for the wallet. Send again."
            case .noBalance: "Your Venice balance is too low. Add funds, then send again."
            case .spendLimit: "Your key reached the spending limit set on it at Venice."
            case .notUSDC: "Venice no longer accepts USDC on Base for top-ups. Don't send funds."
            case .belowLeast: "Enter at least Venice's minimum top-up amount."
            case .paymentRefused: "Venice did not take the payment. Check the wallet's USDC on Base, then try again."
            case .rateLimit: "Venice is limiting requests. Wait a minute, then send again."
            case .gone: "Venice no longer offers this chat's model. Start a new chat."
            case .tierChanged: "Venice changed this model's tier since the chat began. Start a new chat."
            case .otherModel: "Venice answered from a different model, so the answer is not shown."
            case .refused: "Venice refused this request. Check your key or model access in Funds."
            case .torExitBlocked: "Venice's firewall blocked this Tor exit node. Send again to switch to a fresh Tor circuit."
            case .tooLong: "This chat is too long for its model. Start a new chat."
            case .busy: "This model is busy or offline at Venice. Send again in a minute."
            case .unreachable: "Tor couldn't reach Venice (slow or dropped Tor circuit). Send again for a fresh circuit."
            case .failed: "No complete answer came back over Tor. Send again for a fresh Tor circuit."
            case .cancelled: "You stopped this message."
            }
        }
    }

    public let kind: Kind
    /// Whether the request may have reached Venice.
    public let sent: Bool
    /// For the log: Venice's status and documented code, or Cloak's own
    /// step. Built from Cloak's own words alone, so never the key, a
    /// signature, a message, or words of Venice's.
    public let text: String

    public init(_ kind: Kind, sent: Bool, _ text: String) {
        self.kind = kind
        self.sent = sent
        self.text = text
    }

    /// The stop for a status other than 200, from the status, the
    /// documented `code` and whether the body is Venice's challenge for
    /// credentials, never Venice's message
    /// (docs.venice.ai/api-reference/error-codes). `auth` is nil for the
    /// model list and a top-up, which go without either.
    static func answered(_ status: Int, _ body: Data, auth: VeniceAuth?) -> VeniceStop {
        let failure = VeniceFailure(body)
        let refusedAuth: Kind =
            switch auth {
            case .key?: .key
            case .wallet?: .signIn
            case nil: .failed
            }
        let looksLikeWAFBlock: Bool = {
            if (520...526).contains(status) { return true }
            guard status == 403, failure.code == nil, !failure.challenge else { return false }
            let prefix = String(decoding: body.prefix(512), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return prefix.hasPrefix("<!doctype") || prefix.hasPrefix("<html") || prefix.contains("cloudflare") || prefix.contains("just a moment")
        }()
        let kind: Kind =
            if looksLikeWAFBlock {
                .torExitBlocked
            } else {
                switch (status, failure.code) {
                case (401, .proOnly?): .refused
                case (401, _): refusedAuth
                // Venice took no credentials from the request, whatever it sent.
                case (402, _) where failure.challenge: refusedAuth
                case (402, .usdLimit?), (402, .diemLimit?): .spendLimit
                case (402, _): .noBalance
                case (403, _): .refused
                case (404, _), (400, .invalidModel?): .gone
                case (413, _), (400, .tooManyTokens?), (400, .contextLength?): .tooLong
                case (429, .overloaded?): .busy
                case (429, _): .rateLimit
                case (503, _): .busy
                default: .failed
                }
            }
        return VeniceStop(
            kind, sent: true, "status \(status)" + (failure.code.map { " \($0.rawValue)" } ?? "") + (failure.challenge ? " asking for credentials" : ""))
    }

    /// The stop for an error Venice sent after the answer began.
    static func midway(_ code: VeniceCode?) -> VeniceStop {
        let kind: Kind =
            switch code {
            case .overloaded?, .atCapacity?, .offline?: .busy
            case .tooManyTokens?, .contextLength?: .tooLong
            default: .failed
            }
        return VeniceStop(kind, sent: true, "error in the stream" + (code.map { " \($0.rawValue)" } ?? ""))
    }
}

/// What in an error body changes which stop a status gives.
struct VeniceFailure: Decodable {
    /// The documented `code`, at the body's top or in its `error` object;
    /// nil for a code that changes no stop.
    let code: VeniceCode?
    /// The body is Venice's challenge to a request it took no credentials
    /// from: it names the ways to authenticate (`authOptions`).
    let challenge: Bool

    enum Keys: String, CodingKey { case code, error, authOptions }

    init(_ body: Data) {
        self = (try? JSONDecoder().decode(Self.self, from: body)) ?? VeniceFailure(code: nil, challenge: false)
    }

    private init(code: VeniceCode?, challenge: Bool) {
        self.code = code
        self.challenge = challenge
    }

    init(from decoder: any Decoder) throws {
        let top = try decoder.container(keyedBy: Keys.self)
        let inner = try? top.nestedContainer(keyedBy: Keys.self, forKey: .error)
        let text = (try? top.decode(String.self, forKey: .code)) ?? (try? inner?.decode(String.self, forKey: .code))
        code = text.flatMap(VeniceCode.init(rawValue:))
        challenge = top.contains(.authOptions)
    }
}

/// The codes Venice documents that change which stop a status gives.
enum VeniceCode: String, Sendable {
    case proOnly = "PRO_ONLY_MODEL"
    case usdLimit = "API_KEY_USD_SPEND_LIMIT_EXCEEDED"
    case diemLimit = "API_KEY_DIEM_SPEND_LIMIT_EXCEEDED"
    case invalidModel = "INVALID_MODEL"
    case tooManyTokens = "TOO_MANY_TOKENS"
    case contextLength = "context_length_exceeded"
    case overloaded = "MODEL_OVERLOADED"
    case atCapacity = "MODEL_AT_CAPACITY"
    case offline = "MODEL_OFFLINE"
}

/// Venice's API, for one way of paying.
public struct Venice: Sendable {
    public let auth: VeniceAuth
    let transport: VeniceTransport
    /// The time a sign-in or payment is signed at.
    let now: @Sendable () -> Date
    /// `count` random bytes, for a sign-in's or payment's nonce.
    let random: @Sendable (_ count: Int) -> [UInt8]

    public init(auth: VeniceAuth, transport: @escaping VeniceTransport) {
        self.init(auth: auth, transport: transport, now: Date.init, random: { count in (0..<count).map { _ in .random(in: .min ... .max) } })
    }

    init(
        auth: VeniceAuth, transport: @escaping VeniceTransport, now: @escaping @Sendable () -> Date,
        random: @escaping @Sendable (_ count: Int) -> [UInt8]
    ) {
        self.auth = auth
        self.transport = transport
        self.now = now
        self.random = random
    }

    static let base = "https://api.venice.ai/api/v1/"

    /// Venice's text models now. The list is public, so it goes without
    /// the key or a sign-in.
    public static func models(transport: VeniceTransport) async throws(VeniceStop) -> [VeniceModel] {
        let request = VeniceRequest(method: "GET", url: URL(string: base + "models?type=text")!, headers: [:], body: nil)
        let response = try await carry(request, transport)
        let body = try await whole(response)
        guard response.status == 200 else { throw VeniceStop.answered(response.status, body, auth: nil) }
        do {
            return try JSONDecoder().decode(Listed.self, from: body).models
        } catch {
            throw VeniceStop(.failed, sent: true, "the model list did not read")
        }
    }

    /// What the key, or the wallet, has to spend. Costs nothing.
    public func account() async throws(VeniceStop) -> VeniceAccount {
        let checkedAt = now()
        switch auth {
        case .key:
            let response = try await Self.carry(try await request("GET", "api_keys/rate_limits"), transport)
            let body = try await Self.whole(response)
            guard response.status == 200 else { throw VeniceStop.answered(response.status, body, auth: auth) }
            struct Limits: Decodable {
                let data: Account
                struct Account: Decodable {
                    let accessPermitted: Bool
                    let balances: Balances?
                    let nextEpochBegins: String?
                    let keyExpiration: String?
                    let rateLimits: [LossyRateLimit]?
                }
                struct Balances: Decodable {
                    let USD: Decimal?
                    let DIEM: Decimal?
                    let BUNDLED_CREDITS: Decimal?
                }
                struct LossyRateLimit: Decodable {
                    let entry: VeniceAccount.ModelRateLimit?

                    init(from decoder: any Decoder) throws {
                        guard let raw = try? RawModelLimit(from: decoder) else {
                            entry = nil
                            return
                        }
                        var rpm: Int?
                        var rpd: Int?
                        var tpm: Int?
                        var tpd: Int?
                        for item in raw.rateLimits ?? [] {
                            switch item.type.uppercased() {
                            case "RPM": rpm = item.amount
                            case "RPD": rpd = item.amount
                            case "TPM": tpm = item.amount
                            case "TPD": tpd = item.amount
                            default: break
                            }
                        }
                        entry = VeniceAccount.ModelRateLimit(
                            model: raw.apiModelId,
                            requestsPerMinute: rpm,
                            requestsPerDay: rpd,
                            tokensPerMinute: tpm,
                            tokensPerDay: tpd)
                    }

                    struct RawModelLimit: Decodable {
                        let apiModelId: String
                        let rateLimits: [LimitValue]?
                    }
                    struct LimitValue: Decodable {
                        let type: String
                        let amount: Int?
                    }
                }
            }
            guard let account = try? JSONDecoder().decode(Limits.self, from: body).data else {
                throw VeniceStop(.failed, sent: true, "the key's account did not read")
            }
            return VeniceAccount(
                usd: account.balances?.USD,
                diem: account.balances?.DIEM,
                canSpend: account.accessPermitted,
                bundledCredits: account.balances?.BUNDLED_CREDITS,
                nextEpochBegins: account.nextEpochBegins.flatMap(Self.parseISO8601),
                keyExpiration: account.keyExpiration.flatMap(Self.parseISO8601),
                rateLimits: (account.rateLimits ?? []).compactMap(\.entry),
                checkedAt: checkedAt)
        case .wallet(let signer):
            let response = try await Self.carry(try await request("GET", "x402/balance/\(signer.address)"), transport)
            let body = try await Self.whole(response)
            guard response.status == 200 else { throw VeniceStop.answered(response.status, body, auth: auth) }
            struct Balance: Decodable {
                let data: Wallet
                struct Wallet: Decodable {
                    let balanceUsd: Decimal
                    let canConsume: Bool
                }
            }
            guard let wallet = try? JSONDecoder().decode(Balance.self, from: body).data else {
                throw VeniceStop(.failed, sent: true, "the wallet's balance did not read")
            }
            return VeniceAccount(usd: wallet.balanceUsd, diem: nil, canSpend: wallet.canConsume, checkedAt: checkedAt)
        }
    }

    static func parseISO8601(_ raw: String) -> Date? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let withFractional = ISO8601DateFormatter()
        withFractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = withFractional.date(from: trimmed) { return date }
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        return plain.date(from: trimmed)
    }

    /// Sends `turn` of `conversation`, as its messages have it, to `chat`'s
    /// model, once Venice's list still has that model at the chat's tier,
    /// answering as itself; else sends nothing. Gives `partial` the answer
    /// so far as it arrives. Pass `cachedModels` to reuse a recently fetched
    /// model list without an extra Tor round-trip on every turn.
    public func ask(
        _ chat: VeniceChat, turn: UUID, in conversation: Conversation, cachedModels: [VeniceModel]? = nil,
        partial: @Sendable (String) -> Void
    ) async throws(VeniceStop) -> VeniceAnswer {
        let models = if let cachedModels { cachedModels } else { try await Self.models(transport: transport) }
        try chat.check(in: models)
        guard let messages = Remote.messages(for: turn, in: conversation) else {
            throw VeniceStop(.failed, sent: false, "the turn is not in the conversation")
        }
        let response = try await Self.carry(try await request("POST", "chat/completions", body: Self.body(model: chat.model, messages: messages)), transport)
        guard response.status == 200 else {
            throw VeniceStop.answered(response.status, try await Self.whole(response), auth: auth)
        }
        return try await Self.read(response, model: chat.model, partial: partial)
    }

    /// Sends an OpenAI `/v1/chat/completions` JSON payload directly to Venice
    /// (with `stream: false` and Venice privacy parameters applied) and returns
    /// the raw OpenAI completion JSON (used by `CloakDoor` Connected Apps).
    public func complete(body: Data) async throws(VeniceStop) -> Data {
        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            throw VeniceStop(.failed, sent: false, "request body did not read as JSON")
        }
        root["stream"] = false
        if root["venice_parameters"] == nil {
            root["venice_parameters"] = [
                "include_venice_system_prompt": false,
                "enable_web_search": "off",
            ]
        }
        guard let outbound = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) else {
            throw VeniceStop(.failed, sent: false, "request body could not be encoded")
        }
        let response = try await Self.carry(try await request("POST", "chat/completions", body: outbound), transport)
        let responseBody = try await Self.whole(response)
        guard response.status == 200 else {
            throw VeniceStop.answered(response.status, responseBody, auth: auth)
        }
        return responseBody
    }

    /// A chat request's body: these fields and no others. Venice adds no
    /// instruction of its own, keeps any thinking out of the answer, and
    /// searches nothing. Every stream ends with its usage unasked. Venice
    /// ignores a misspelled `venice_parameters` key, so each is spelled as
    /// its API reference has it.
    static func body(model: String, messages: [[String: String]]) -> Data {
        struct Body: Encodable {
            let model: String
            let messages: [[String: String]]
            let stream = true
            let venice_parameters = Parameters()

            struct Parameters: Encodable {
                let include_venice_system_prompt = false
                let strip_thinking_response = true
                let enable_web_search = "off"
            }
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        // Strings and booleans alone, which always encode.
        return try! encoder.encode(Body(model: model, messages: messages))
    }

    /// A request to `path` under the API, with the key, or a sign-in signed
    /// for it alone.
    func request(_ method: String, _ path: String, body: Data? = nil) async throws(VeniceStop) -> VeniceRequest {
        let url = URL(string: Self.base + path)!
        var headers = body == nil ? [:] : ["content-type": "application/json"]
        switch auth {
        case .key(let key): headers["authorization"] = "Bearer \(key)"
        case .wallet(let signer):
            headers["sign-in-with-x"] = try await VeniceWallet.signIn(
                for: url, signer: signer, now: now(), nonce: VeniceWallet.hex(random(16)))
        }
        return VeniceRequest(method: method, url: url, headers: headers, body: body)
    }

    static func carry(_ request: VeniceRequest, _ transport: VeniceTransport) async throws(VeniceStop) -> VeniceResponse {
        guard !Task.isCancelled else { throw VeniceStop(.cancelled, sent: false, "cancelled before sending") }
        do {
            return try await transport(request)
        } catch {
            if Task.isCancelled {
                throw VeniceStop(.cancelled, sent: error.sent, "cancelled while waiting")
            }
            throw VeniceStop(.unreachable, sent: error.sent, "the transport did not carry \(request)")
        }
    }

    /// A body read whole, up to a megabyte.
    static func whole(_ response: VeniceResponse) async throws(VeniceStop) -> Data {
        var body = Data()
        do {
            for try await piece in response.body {
                body += piece
                guard body.count <= 1 << 20 else { throw VeniceStop(.failed, sent: true, "the answer is over a megabyte") }
            }
        } catch let stop as VeniceStop {
            throw stop
        } catch {
            if Task.isCancelled { throw VeniceStop(.cancelled, sent: true, "cancelled while reading") }
            throw VeniceStop(.unreachable, sent: true, "the answer broke off")
        }
        guard !Task.isCancelled else { throw VeniceStop(.cancelled, sent: true, "cancelled while reading") }
        return body
    }

    /// A streamed answer, read to Venice's `[DONE]`.
    static func read(_ response: VeniceResponse, model: String, partial: @Sendable (String) -> Void) async throws(VeniceStop) -> VeniceAnswer {
        struct Chunk: Decodable {
            let model: String?
            let choices: [Choice]?
            let usage: Usage?
            let cost: Cost?
            let error: Failure?

            struct Choice: Decodable {
                let delta: Delta?
                let finish_reason: String?
            }
            struct Delta: Decodable {
                let content: String?
            }
            struct Usage: Decodable {
                let prompt_tokens: Int
                let completion_tokens: Int
            }
            struct Cost: Decodable {
                let usd: Decimal?
                let diem: Decimal?
            }
            struct Failure: Decodable {
                let code: String?
            }
        }

        var events = Events()
        var text = ""
        var finish: String?
        var usage: Chunk.Usage?
        var usageCost: VeniceCost?
        do {
            for try await piece in response.body {
                for event in events.add(piece) {
                    if event == "[DONE]" {
                        guard let finish, ["stop", "length"].contains(finish) else {
                            let named = finish.flatMap { ["tool_calls", "content_filter"].contains($0) ? $0 : nil }
                            throw VeniceStop(.failed, sent: true, "finish reason \(named ?? "missing or unknown")")
                        }
                        guard !text.unicodeScalars.allSatisfy(\.properties.isWhitespace) else { throw VeniceStop(.failed, sent: true, "no text") }
                        return VeniceAnswer(
                            text: text, finish: finish, promptTokens: usage?.prompt_tokens, answerTokens: usage?.completion_tokens,
                            cost: usageCost?.computeValueUSD, usageCost: usageCost,
                            balance: response.headers["x-balance-remaining"].flatMap { Decimal(string: $0, locale: Locale(identifier: "en_US_POSIX")) })
                    }
                    guard let chunk = try? JSONDecoder().decode(Chunk.self, from: Data(event.utf8)) else {
                        throw VeniceStop(.failed, sent: true, "a chunk did not read")
                    }
                    if let failure = chunk.error { throw VeniceStop.midway(failure.code.flatMap(VeniceCode.init(rawValue:))) }
                    guard chunk.model == nil || chunk.model == model else { throw VeniceStop(.otherModel, sent: true, "a chunk named another model") }
                    for choice in chunk.choices ?? [] {
                        if let content = choice.delta?.content, !content.isEmpty {
                            text += content
                            partial(text)
                        }
                        if let reason = choice.finish_reason { finish = reason }
                    }
                    if let used = chunk.usage { usage = used }
                    if let spent = chunk.cost {
                        let parsed = VeniceCost(usd: spent.usd, diem: spent.diem)
                        if parsed.hasReportedComponent { usageCost = parsed }
                    }
                }
            }
        } catch let stop as VeniceStop {
            throw stop
        } catch {
            if Task.isCancelled { throw VeniceStop(.cancelled, sent: true, "cancelled while reading") }
            throw VeniceStop(.unreachable, sent: true, "the answer broke off")
        }
        guard !Task.isCancelled else { throw VeniceStop(.cancelled, sent: true, "cancelled while answering") }
        throw VeniceStop(.failed, sent: true, "the answer ended before [DONE]")
    }
}

/// Server-sent events, from bytes as they arrive: each event's data lines,
/// joined by line feeds. Comments and other fields are left out.
struct Events {
    private var line = Data()
    private var data: [String] = []

    mutating func add(_ bytes: Data) -> [String] {
        var complete: [String] = []
        for byte in bytes {
            guard byte == UInt8(ascii: "\n") else {
                line.append(byte)
                continue
            }
            if line.last == UInt8(ascii: "\r") { line.removeLast() }
            let text = String(decoding: line, as: UTF8.self)
            line.removeAll(keepingCapacity: true)
            if text.isEmpty {
                if !data.isEmpty { complete.append(data.joined(separator: "\n")) }
                data.removeAll()
            } else if text.hasPrefix("data:") {
                let value = text.dropFirst(5)
                data.append(String(value.hasPrefix(" ") ? value.dropFirst() : value))
            }
        }
        return complete
    }
}

/// Venice's `GET /models` answer, decoded tolerantly per element so one new or
/// malformed model entry never breaks the entire list.
private struct Listed: Decodable {
    let data: [LossyEntry]

    struct LossyEntry: Decodable {
        let entry: Entry?

        init(from decoder: any Decoder) throws {
            entry = try? Entry(from: decoder)
        }
    }

    struct Entry: Decodable {
        let id: String
        let type: String
        let model_spec: Spec
    }

    struct Spec: Decodable {
        let name: String
        let privacy: Privacy
        let offline: Bool
        let availableContextTokens: Int
        let capabilities: Capabilities
        let pricing: Pricing
        let deprecation: Deprecation?
    }

    enum Privacy: String, Decodable {
        case `private`, anonymized
    }

    struct Capabilities: Decodable {
        let supportsTeeAttestation: Bool
    }

    struct Pricing: Decodable {
        let input: Price
        let output: Price
    }

    struct Price: Decodable {
        let usd: Decimal
    }

    struct Deprecation: Decodable {
        let autoRemap: Bool
    }

    var models: [VeniceModel] {
        data.compactMap(\.entry).filter { $0.type == "text" }.map { entry in
            let spec = entry.model_spec
            return VeniceModel(
                id: entry.id, name: spec.name,
                tier: spec.capabilities.supportsTeeAttestation ? .tee : spec.privacy == .private ? .private : .anonymous,
                offline: spec.offline, remapped: spec.deprecation?.autoRemap ?? false, context: spec.availableContextTokens,
                input: spec.pricing.input.usd, output: spec.pricing.output.usd)
        }
    }
}
