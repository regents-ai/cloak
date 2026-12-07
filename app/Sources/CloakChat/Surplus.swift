import Foundation

// Surplus Intelligence (surplusintelligence.ai / @AskSurplus), a third provider
// inside Cloak's Private Cloud mode alongside Boundless and Venice.
//
// Each message is protected locally by Cloak's Privacy Shield and optional
// local prompt rewriting before leaving this Mac, carried through Tor (or
// direct HTTPS when toggled off), and paid either by the owner's Surplus buyer
// API key (`inf_...`) or keylessly per-request via x402 Base USDC.

/// One HTTP request to `https://api.surplusintelligence.ai`.
public struct SurplusRequest: Sendable, Equatable {
    public let method: String
    public let url: URL
    /// Lower-case header names. May hold an API key or signed x402 payment header.
    public let headers: [String: String]
    public let body: Data?

    public init(method: String, url: URL, headers: [String: String], body: Data?) {
        self.method = method
        self.url = url
        self.headers = headers
        self.body = body
    }
}

extension SurplusRequest: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    /// Method and path alone — never headers or body, so no key, signature, or prompt leaks into logs.
    public var description: String { "\(method) \(url.path)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["request": description]) }
}

/// Surplus Intelligence's streamed HTTP response.
public struct SurplusResponse: Sendable {
    public let status: Int
    /// Lower-case header names.
    public let headers: [String: String]
    public let body: AsyncThrowingStream<Data, any Error>

    public init(status: Int, headers: [String: String], body: AsyncThrowingStream<Data, any Error>) {
        self.status = status
        self.headers = headers
        self.body = body
    }
}

/// Transport failure; `sent` indicates whether any request bytes may have left the device.
public struct SurplusUnreachable: Error, Sendable {
    public let sent: Bool

    public init(sent: Bool) {
        self.sent = sent
    }
}

public typealias SurplusTransport = @Sendable (SurplusRequest) async throws(SurplusUnreachable) -> SurplusResponse

/// Payment / auth method for Surplus Intelligence.
public enum SurplusAuth: Sendable {
    case key(String)
    /// Keyless Base USDC x402 wallet signer. Provide `permit2Typed` to enable
    /// `upto` Permit2 exact-usage billing when on-chain Permit2 allowance is present.
    case wallet(VeniceSigner, permit2Typed: (@Sendable (Data) async throws -> String)? = nil)
}

extension SurplusAuth: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        switch self {
        case .key: "key"
        case .wallet: "wallet"
        }
    }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["auth": description]) }
}

/// Upstream privacy level advertised by Surplus Intelligence (`min_privacy`).
/// Cloak never overstates these levels: they reflect Surplus's provider-policy
/// review, not client-verifiable hardware attestation.
public enum SurplusPrivacyLevel: String, Codable, Sendable, CaseIterable, Identifiable {
    case `default` = "none"
    case protected = "seller_private"
    case zeroRetention = "zero_retention"
    case confidential = "confidential"

    public var id: Self { self }

    public var name: String {
        switch self {
        case .default: "Default (Trusted sellers)"
        case .protected: "Protected (Hidden from sellers)"
        case .zeroRetention: "Zero retention (ZDR)"
        case .confidential: "Confidential"
        }
    }

    public var shortName: String {
        switch self {
        case .default: "Default"
        case .protected: "Protected"
        case .zeroRetention: "Zero retention"
        case .confidential: "Confidential"
        }
    }

    public var about: String {
        switch self {
        case .default:
            "Routes to Surplus's marketplace sellers (trusted providers by default). Cloak still strips secrets/PII locally and can hide your IP over Tor, but sellers' upstream accounts may log prompts under their provider policy."
        case .protected:
            "Asks Surplus for `seller_private`: trusted providers reviewed by Surplus as hiding request content from sellers. Fails closed if Surplus cannot enforce privacy levels."
        case .zeroRetention:
            "Asks Surplus for `zero_retention` / ZDR providers whose published terms state prompts are not kept. Fails closed if Surplus reports ZDR routing is unavailable."
        case .confidential:
            "Asks Surplus for `confidential` enclave-backed providers. Fails closed while Surplus reports no confidential supply."
        }
    }

    public var rank: Int {
        switch self {
        case .default: 0
        case .protected: 1
        case .zeroRetention: 2
        case .confidential: 3
        }
    }
}

/// Routing optimization objective sent via `X-SI-Route-Objective`.
public enum SurplusRouteObjective: String, Codable, Sendable, CaseIterable, Identifiable {
    case price
    case latency
    case reliability
    case cache

    public var id: Self { self }

    public var name: String {
        switch self {
        case .price: "Lowest price"
        case .latency: "Lowest latency"
        case .reliability: "Highest reliability"
        case .cache: "Prompt cache affinity"
        }
    }
}

/// One text-capable model from `GET /v1/models` optionally enriched with live
/// market discount data from `GET /api/markets`.
public struct SurplusModel: Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public let provider: String
    public let context: Int
    /// Reference list prices in US dollars per million tokens.
    public let inputPerMillion: Decimal
    public let outputPerMillion: Decimal
    /// Live order-book best discount percentage (0...99.9), when available from `/api/markets`.
    public let bestDiscountPct: Double?
    public let supportsReasoning: Bool
    public let supportsTools: Bool
    public let supportsStreaming: Bool

    public init(
        id: String,
        name: String,
        provider: String,
        context: Int,
        inputPerMillion: Decimal,
        outputPerMillion: Decimal,
        bestDiscountPct: Double? = nil,
        supportsReasoning: Bool = false,
        supportsTools: Bool = false,
        supportsStreaming: Bool = true
    ) {
        self.id = id
        self.name = name
        self.provider = provider
        self.context = context
        self.inputPerMillion = inputPerMillion
        self.outputPerMillion = outputPerMillion
        self.bestDiscountPct = bestDiscountPct
        self.supportsReasoning = supportsReasoning
        self.supportsTools = supportsTools
        self.supportsStreaming = supportsStreaming
    }
}

/// Upstream provider entry from `GET /api/providers`.
public struct SurplusUpstreamProvider: Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public let trusted: Bool
    public let zdr: Bool
    public let privacyLevel: String?

    public init(id: String, name: String, trusted: Bool, zdr: Bool, privacyLevel: String?) {
        self.id = id
        self.name = name
        self.trusted = trusted
        self.zdr = zdr
        self.privacyLevel = privacyLevel
    }
}

/// Live capability & policy snapshot from `GET /api/providers`.
public struct SurplusProviderCatalog: Sendable, Equatable {
    public let zdrRoutingAvailable: Bool
    public let minPrivacyAvailable: Bool
    public let providers: [SurplusUpstreamProvider]

    public var trustedCount: Int { providers.filter(\.trusted).count }
    public var zdrCount: Int { providers.filter(\.zdr).count }

    public init(
        zdrRoutingAvailable: Bool,
        minPrivacyAvailable: Bool = false,
        providers: [SurplusUpstreamProvider] = []
    ) {
        self.zdrRoutingAvailable = zdrRoutingAvailable
        self.minPrivacyAvailable = minPrivacyAvailable
        self.providers = providers
    }
}

/// Pinned Surplus configuration stored on `Conversation.surplus` once the first
/// message leaves, ensuring a conversation never silently loosens privacy or
/// switches model/payment route mid-thread.
public struct SurplusChat: Codable, Sendable, Equatable {
    public enum Pays: String, Codable, Sendable, CaseIterable {
        case wallet
        case key
    }

    public let model: String
    public let pays: Pays
    public let privacyLevel: SurplusPrivacyLevel
    public let requireZDR: Bool
    public let trustedOnly: Bool
    public let routeObjective: SurplusRouteObjective
    public let providerPin: [String]?

    public init(
        model: String,
        pays: Pays = .wallet,
        privacyLevel: SurplusPrivacyLevel = .default,
        requireZDR: Bool = false,
        trustedOnly: Bool = true,
        routeObjective: SurplusRouteObjective = .price,
        providerPin: [String]? = nil
    ) {
        self.model = model
        self.pays = pays
        self.privacyLevel = privacyLevel
        self.requireZDR = requireZDR
        self.trustedOnly = trustedOnly
        self.routeObjective = routeObjective
        self.providerPin = providerPin
    }

    /// Fails closed before any bytes leave when the pinned model is gone or when
    /// a strict ZDR / privacy level cannot be enforced upstream.
    public func check(in models: [SurplusModel]?, providers: SurplusProviderCatalog?) throws(SurplusStop) {
        if let models, !models.contains(where: { $0.id == self.model }) {
            throw SurplusStop(.modelGone, sent: false, "model \(model) is no longer listed on Surplus Intelligence")
        }
        if requireZDR, let providers, !providers.zdrRoutingAvailable {
            throw SurplusStop(
                .zdrUnavailable,
                sent: false,
                "Surplus currently reports zdr_routing_available=false; refusing to downgrade to non-ZDR routing")
        }
        if privacyLevel != .default, let providers {
            if privacyLevel == .zeroRetention && !providers.zdrRoutingAvailable && !providers.minPrivacyAvailable {
                throw SurplusStop(
                    .privacyLevelUnavailable,
                    sent: false,
                    "Surplus currently does not enforce \(privacyLevel.rawValue); refusing to downgrade")
            }
            if !providers.minPrivacyAvailable {
                throw SurplusStop(
                    .privacyLevelUnavailable,
                    sent: false,
                    "Surplus currently reports min_privacy_available=false; refusing to downgrade")
            }
        }
    }
}

/// Saved per-turn route, privacy, cost/savings, and settlement metadata from
/// Surplus Intelligence response headers (zero prompt or secret text).
public struct SurplusTurnReceipt: Codable, Sendable, Equatable {
    public let requestID: String?
    public let servedBy: String?
    public let providerFamily: String?
    public let privacyLevel: String?
    public let attempts: Int?
    public let routingDecisionMs: Int?
    /// Actual buyer cost in micro-USD (`1_000_000 == $1.00`), when reported.
    public let buyerCostMicro: UInt64?
    /// Equivalent retail/list cost in micro-USD, when reported.
    public let listCostMicro: UInt64?
    public let adaptedParams: String?
    public let paymentTxHash: String?
    public let modelRequested: String
    public let timestamp: Date

    public init(
        requestID: String?,
        servedBy: String?,
        providerFamily: String?,
        privacyLevel: String?,
        attempts: Int?,
        routingDecisionMs: Int?,
        buyerCostMicro: UInt64?,
        listCostMicro: UInt64?,
        adaptedParams: String?,
        paymentTxHash: String?,
        modelRequested: String,
        timestamp: Date = .now
    ) {
        self.requestID = requestID
        self.servedBy = servedBy
        self.providerFamily = providerFamily
        self.privacyLevel = privacyLevel
        self.attempts = attempts
        self.routingDecisionMs = routingDecisionMs
        self.buyerCostMicro = buyerCostMicro
        self.listCostMicro = listCostMicro
        self.adaptedParams = adaptedParams
        self.paymentTxHash = paymentTxHash
        self.modelRequested = modelRequested
        self.timestamp = timestamp
    }

    public static func from(
        headers: [String: String],
        modelRequested: String,
        inlineBuyerCostMicro: UInt64? = nil,
        inlineListCostMicro: UInt64? = nil,
        now: Date = .now
    ) -> SurplusTurnReceipt {
        let payment = SurplusWallet.parsePaymentResponse(headers: headers)
        return SurplusTurnReceipt(
            requestID: headers["x-request-id"],
            servedBy: headers["x-si-served-by"],
            providerFamily: headers["x-si-provider-family"],
            privacyLevel: headers["x-si-privacy-level"],
            attempts: (headers["x-si-marketplace-attempts"] ?? headers["x-si-attempts"]).flatMap(Int.init),
            routingDecisionMs: headers["x-si-routing-decision-ms"].flatMap(Int.init),
            buyerCostMicro: inlineBuyerCostMicro ?? headers["x-si-buyer-cost-micro"].flatMap(UInt64.init),
            listCostMicro: inlineListCostMicro ?? headers["x-si-list-cost-micro"].flatMap(UInt64.init),
            adaptedParams: headers["x-si-adapted-params"],
            paymentTxHash: payment?.transaction,
            modelRequested: modelRequested,
            timestamp: now
        )
    }

    /// Integer percentage saved vs direct list price, when both costs are present.
    public var savingsPercent: Int? {
        guard let buyer = buyerCostMicro, let list = listCostMicro, list > 0, list >= buyer else { return nil }
        let saved = Double(list - buyer) / Double(list) * 100.0
        return Int(saved.rounded())
    }

    /// Non-sensitive mismatch report matching Surplus Intelligence's
    /// `provider-verification.md` template. Never includes prompts, API keys,
    /// or wallet secrets.
    public func mismatchReportText() -> String {
        let iso = ISO8601DateFormatter().string(from: timestamp)
        return """
        Surplus Intelligence Model Mismatch Report (generated by Cloak)
        - x-request-id: \(requestID ?? "unavailable")
        - x-si-served-by: \(servedBy ?? "unavailable")
        - x-si-provider-family: \(providerFamily ?? "unavailable")
        - x-si-marketplace-attempts: \(attempts.map(String.init) ?? "unavailable")
        - x-si-privacy-level: \(privacyLevel ?? "unavailable")
        - model requested: \(modelRequested)
        - timestamp (UTC): \(iso)
        - note: Prompt text, API keys, and wallet credentials are omitted by Cloak.
        """
    }
}

/// Completed Surplus Intelligence answer + receipt.
public struct SurplusAnswer: Sendable, Equatable {
    public let text: String
    public let finish: String
    public let promptTokens: Int?
    public let answerTokens: Int?
    public let receipt: SurplusTurnReceipt

    public init(
        text: String,
        finish: String,
        promptTokens: Int?,
        answerTokens: Int?,
        receipt: SurplusTurnReceipt
    ) {
        self.text = text
        self.finish = finish
        self.promptTokens = promptTokens
        self.answerTokens = answerTokens
        self.receipt = receipt
    }
}

/// Buyer account balance & live policy capability snapshot for API-key billing.
public struct SurplusAccount: Sendable, Equatable {
    public let usd: Decimal?
    public let canSpend: Bool
    public let minPrivacyAvailable: Bool
    public let zdrRoutingAvailable: Bool

    public init(
        usd: Decimal?,
        canSpend: Bool,
        minPrivacyAvailable: Bool = false,
        zdrRoutingAvailable: Bool = false
    ) {
        self.usd = usd
        self.canSpend = canSpend
        self.minPrivacyAvailable = minPrivacyAvailable
        self.zdrRoutingAvailable = zdrRoutingAvailable
    }
}

/// Result of an opt-in zero-PII "Test route & model integrity" diagnostic probe.
public struct SurplusProbeResult: Sendable, Equatable {
    public let modelRequested: String
    public let echoedModel: String?
    public let modelMatched: Bool
    public let answerSnippet: String
    public let receipt: SurplusTurnReceipt

    public init(
        modelRequested: String,
        echoedModel: String?,
        modelMatched: Bool,
        answerSnippet: String,
        receipt: SurplusTurnReceipt
    ) {
        self.modelRequested = modelRequested
        self.echoedModel = echoedModel
        self.modelMatched = modelMatched
        self.answerSnippet = answerSnippet
        self.receipt = receipt
    }
}

/// Typed failure reason for Surplus Intelligence operations.
/// Never carries prompt text, API keys, or signed payment payloads.
public struct SurplusStop: Error, Sendable, Equatable {
    public enum Kind: String, Sendable, Equatable {
        case badKey
        case noFunds
        case exceedsTurnSpendCap
        case uncertainPaymentPending
        case zdrUnavailable
        case privacyLevelUnavailable
        case noHealthyTrustedSellers
        case modelGone
        case notUSDC
        case permit2AllowanceRequired
        case torExitBlocked
        case rateLimited
        case busy
        case unreachable
        case signing
        case cancelled
        case failed
    }

    public let kind: Kind
    /// True only when request bytes (or a signed payment) may have left the Mac.
    public let sent: Bool
    /// Sanitized diagnostic text for logs (never raw user prompts or keys).
    public let text: String

    public init(_ kind: Kind, sent: Bool, _ text: String) {
        self.kind = kind
        self.sent = sent
        self.text = text
    }

    public var title: String {
        switch kind {
        case .badKey: "Surplus API key refused"
        case .noFunds: "Not enough funds for Surplus"
        case .exceedsTurnSpendCap: "Above per-turn spend cap"
        case .uncertainPaymentPending: "Previous payment still settling"
        case .zdrUnavailable: "Zero Data Retention unavailable"
        case .privacyLevelUnavailable: "Privacy level unavailable"
        case .noHealthyTrustedSellers: "No healthy trusted sellers"
        case .modelGone: "Model unavailable"
        case .notUSDC: "Unexpected payment terms"
        case .permit2AllowanceRequired: "Permit2 approval needed"
        case .torExitBlocked: "Tor exit blocked by Cloudflare"
        case .rateLimited: "Rate limited"
        case .busy: "Surplus sellers busy"
        case .unreachable: "Couldn't reach Surplus"
        case .signing: "Could not sign payment"
        case .cancelled: "Cancelled"
        case .failed: "Surplus request failed"
        }
    }

    public var message: String {
        switch kind {
        case .badKey: "Check your Surplus buyer API key (`inf_...`) in Settings → Cloud → Surplus."
        case .noFunds: "Add Base USDC to your Surplus wallet or top up your Surplus account balance."
        case .exceedsTurnSpendCap: text
        case .uncertainPaymentPending: "An earlier signed Base USDC payment may still settle. Wait for it to clear before retrying."
        case .zdrUnavailable: "Surplus cannot enforce Zero Data Retention for this request right now. Cloak blocked sending rather than downgrading."
        case .privacyLevelUnavailable: "Surplus cannot enforce your chosen privacy level right now. Cloak blocked sending rather than downgrading."
        case .noHealthyTrustedSellers: "No healthy trusted seller is available for this model right now. Try again shortly or pick another model."
        case .modelGone: "This model is no longer listed on Surplus Intelligence. Choose another model in the picker."
        case .notUSDC: "Surplus returned payment terms that did not match Base mainnet USDC. Nothing was signed."
        case .permit2AllowanceRequired: "Permit2 USDC allowance on Base is below this turn's ceiling. Refresh balances or increase Permit2 allowance in Settings → Cloud → Surplus."
        case .torExitBlocked: "Cloudflare challenged this Tor exit. Retry to rotate to a fresh Tor circuit, or switch Connection to Direct."
        case .rateLimited: "Surplus rate-limited this request. Wait a moment and try again."
        case .busy: "Surplus sellers are temporarily unavailable for this model. Try again shortly."
        case .unreachable: "Could not reach api.surplusintelligence.ai. Check your connection or Tor status."
        case .signing: "Cloak could not sign the Base USDC x402 payment locally."
        case .cancelled: "Request was cancelled."
        case .failed: "Surplus could not complete this request (\(text))."
        }
    }

    static func answered(status: Int, headers: [String: String], body: Data, auth: SurplusAuth?) -> SurplusStop {
        if headers["cf-mitigated"] != nil || (status == 403 && looksLikeCloudflareChallenge(body)) {
            return SurplusStop(.torExitBlocked, sent: true, "HTTP \(status) Cloudflare challenge")
        }
        let code = parseErrorCode(body)
        if code == "zdr_unavailable" || code == "zdr_routing_unavailable" {
            return SurplusStop(.zdrUnavailable, sent: true, "HTTP \(status) \(code ?? "")")
        }
        if code == "privacy_level_unavailable" || code == "privacy_level_capacity_unavailable" || code == "privacy_levels_not_enabled" {
            return SurplusStop(.privacyLevelUnavailable, sent: true, "HTTP \(status) \(code ?? "")")
        }
        if code == "no_healthy_trusted_sellers" {
            return SurplusStop(.noHealthyTrustedSellers, sent: true, "HTTP \(status) no_healthy_trusted_sellers")
        }
        if code == "no_sellers_for_model" || code == "unsupported_model" {
            return SurplusStop(.modelGone, sent: true, "HTTP \(status) \(code ?? "")")
        }
        switch status {
        case 401, 403:
            if case .key = auth {
                return SurplusStop(.badKey, sent: true, "HTTP \(status) \(code ?? "unauthorized")")
            }
            return SurplusStop(.failed, sent: true, "HTTP \(status) \(code ?? "forbidden")")
        case 402:
            return SurplusStop(.noFunds, sent: true, "HTTP 402 \(code ?? "payment_required")")
        case 412:
            if code?.uppercased() == "PERMIT2_ALLOWANCE_REQUIRED" {
                return SurplusStop(.permit2AllowanceRequired, sent: true, "HTTP 412 PERMIT2_ALLOWANCE_REQUIRED")
            }
            return SurplusStop(.failed, sent: true, "HTTP 412 \(code ?? "precondition_failed")")
        case 429:
            return SurplusStop(.rateLimited, sent: true, "HTTP 429 \(code ?? "rate_limited")")
        case 502, 503, 504:
            return SurplusStop(.busy, sent: true, "HTTP \(status) \(code ?? "unavailable")")
        default:
            return SurplusStop(.failed, sent: true, "HTTP \(status) \(code ?? "error")")
        }
    }

    private static func parseErrorCode(_ body: Data) -> String? {
        guard let obj = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else { return nil }
        if let err = obj["error"] as? [String: Any], let code = err["code"] as? String {
            return code
        }
        return obj["code"] as? String
    }

    private static func looksLikeCloudflareChallenge(_ body: Data) -> Bool {
        let prefix = String(decoding: body.prefix(1024), as: UTF8.self).lowercased()
        return prefix.contains("just a moment") || prefix.contains("cf-browser-verification") || prefix.contains("challenge-platform")
    }
}

/// Surplus Intelligence HTTP + x402 client.
public struct Surplus: Sendable {
    public static let base = "https://api.surplusintelligence.ai"
    public static let defaultModelID = "claude-sonnet-4.5"

    public let auth: SurplusAuth
    public let transport: SurplusTransport
    public let now: @Sendable () -> Date
    public let random: @Sendable (Int) -> [UInt8]

    public init(
        auth: SurplusAuth,
        transport: @escaping SurplusTransport,
        now: @escaping @Sendable () -> Date = { .now },
        random: @escaping @Sendable (Int) -> [UInt8] = { count in
            var bytes = [UInt8](repeating: 0, count: count)
            _ = SecRandomCopyBytes(kSecRandomDefault, count, &bytes)
            return bytes
        }
    ) {
        self.auth = auth
        self.transport = transport
        self.now = now
        self.random = random
    }

    /// Public live model catalog (`GET /v1/models`), optionally enriched with
    /// live order-book discount percentages from `GET /api/markets`.
    public static func models(transport: SurplusTransport) async throws(SurplusStop) -> [SurplusModel] {
        let req = SurplusRequest(
            method: "GET",
            url: URL(string: base + "/v1/models")!,
            headers: ["x-si-support-hint": "off"],
            body: nil
        )
        let res = try await carry(req, transport)
        let body = try await whole(res, maxBytes: 8 << 20)
        guard res.status == 200 else {
            throw SurplusStop.answered(status: res.status, headers: res.headers, body: body, auth: nil)
        }
        let discounts = (try? await marketDiscounts(transport: transport)) ?? [:]
        return try decodeModels(from: body, discounts: discounts)
    }

    /// Public upstream provider capability snapshot (`GET /api/providers`).
    public static func providers(transport: SurplusTransport) async throws(SurplusStop) -> SurplusProviderCatalog {
        let req = SurplusRequest(
            method: "GET",
            url: URL(string: base + "/api/providers")!,
            headers: ["x-si-support-hint": "off"],
            body: nil
        )
        let res = try await carry(req, transport)
        let body = try await whole(res, maxBytes: 4 << 20)
        guard res.status == 200 else {
            throw SurplusStop.answered(status: res.status, headers: res.headers, body: body, auth: nil)
        }
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            throw SurplusStop(.failed, sent: true, "Surplus provider catalog did not read")
        }
        let zdrAvailable = (root["zdr_routing_available"] as? Bool) ?? false
        let minPrivacyAvailable = (root["min_privacy_available"] as? Bool) ?? false
        let rawList = (root["providers"] as? [[String: Any]]) ?? (root["data"] as? [[String: Any]]) ?? []
        let parsed: [SurplusUpstreamProvider] = rawList.compactMap { row in
            guard let id = (row["id"] as? String) ?? (row["name"] as? String), !id.isEmpty else { return nil }
            let name = (row["name"] as? String) ?? id
            let trusted = (row["trusted"] as? Bool) ?? false
            let zdr = (row["zdr"] as? Bool) ?? false
            let level = (row["privacy_level"] as? String) ?? (row["privacyLevel"] as? String)
            return SurplusUpstreamProvider(id: id, name: name, trusted: trusted, zdr: zdr, privacyLevel: level)
        }
        return SurplusProviderCatalog(
            zdrRoutingAvailable: zdrAvailable,
            minPrivacyAvailable: minPrivacyAvailable,
            providers: parsed
        )
    }

    /// Reads buyer balance & live preference flags for API-key billing (`GET /v1/buyer/me`).
    public func account() async throws(SurplusStop) -> SurplusAccount {
        guard case .key(let apiKey) = auth else {
            return SurplusAccount(usd: nil, canSpend: true)
        }
        let req = SurplusRequest(
            method: "GET",
            url: URL(string: Self.base + "/v1/buyer/me")!,
            headers: [
                "authorization": "Bearer \(apiKey)",
                "x-si-support-hint": "off",
            ],
            body: nil
        )
        let res = try await Self.carry(req, transport)
        let body = try await Self.whole(res)
        guard res.status == 200 else {
            throw SurplusStop.answered(status: res.status, headers: res.headers, body: body, auth: auth)
        }
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            throw SurplusStop(.failed, sent: true, "Surplus buyer account did not read")
        }
        let balanceUSD: Decimal? = {
            if let micro = root["balance_micro"] as? NSNumber {
                return Decimal(micro.int64Value) / Decimal(1_000_000)
            }
            if let usd = root["balance_usd"] as? NSNumber {
                return usd.decimalValue
            }
            if let balance = root["balance"] as? NSNumber {
                return balance.decimalValue
            }
            if let str = (root["balance_usd"] as? String) ?? (root["balance"] as? String) {
                return Decimal(string: str, locale: Locale(identifier: "en_US_POSIX"))
            }
            return nil
        }()
        let canSpend = (balanceUSD ?? Decimal(1)) > 0
        // Best-effort read of live preference flags if supported by this key.
        var minPrivacyAvailable = false
        var zdrAvailable = false
        let prefReq = SurplusRequest(
            method: "GET",
            url: URL(string: Self.base + "/v1/buyer/preferences")!,
            headers: [
                "authorization": "Bearer \(apiKey)",
                "x-si-support-hint": "off",
            ],
            body: nil
        )
        if let prefRes = try? await Self.carry(prefReq, transport), prefRes.status == 200,
           let prefBody = try? await Self.whole(prefRes),
           let prefObj = try? JSONSerialization.jsonObject(with: prefBody) as? [String: Any] {
            minPrivacyAvailable = (prefObj["min_privacy_available"] as? Bool) ?? false
            zdrAvailable = (prefObj["zdr_routing_available"] as? Bool) ?? false
        }
        return SurplusAccount(
            usd: balanceUSD,
            canSpend: canSpend,
            minPrivacyAvailable: minPrivacyAvailable,
            zdrRoutingAvailable: zdrAvailable
        )
    }

    /// Streams one chat turn through Surplus Intelligence, handling either API key
    /// auth or keyless x402 v2 Base USDC payment (`402` → strict cap check →
    /// Permit2 `upto` when approved or EIP-3009 `exact` fallback → `onSigning`
    /// persistence → paid retry).
    public func ask(
        _ chat: SurplusChat,
        turn: UUID,
        in conversation: Conversation,
        cachedModels: [SurplusModel]? = nil,
        providers: SurplusProviderCatalog? = nil,
        maxTurnCapMicroUSD: UInt64 = SurplusWallet.defaultMaxTurnMicroUSD,
        preferPermit2Upto: Bool = false,
        permit2AllowanceMicroUSD: UInt64 = 0,
        onSigning: (@Sendable (SurplusX402Terms) async -> Void)? = nil,
        partial: @Sendable (String) -> Void
    ) async throws(SurplusStop) -> SurplusAnswer {
        try chat.check(in: cachedModels, providers: providers)
        guard let messages = Remote.messages(for: turn, in: conversation) else {
            throw SurplusStop(.failed, sent: false, "the turn is not in the conversation")
        }
        let body = Self.chatBody(chat: chat, messages: messages, stream: true, maxTokens: nil)
        let response = try await sendInference(
            chat: chat,
            body: body,
            maxTurnCapMicroUSD: maxTurnCapMicroUSD,
            preferPermit2Upto: preferPermit2Upto,
            permit2AllowanceMicroUSD: permit2AllowanceMicroUSD,
            onSigning: onSigning
        )
        return try await Self.readStream(response, model: chat.model, now: now(), partial: partial)
    }

    /// Executes a non-streaming OpenAI `/v1/chat/completions` JSON request through
    /// Surplus Intelligence (used by `CloakDoor` Connected Apps).
    public func complete(
        body: Data,
        chat: SurplusChat,
        providers: SurplusProviderCatalog? = nil,
        maxTurnCapMicroUSD: UInt64 = SurplusWallet.defaultMaxTurnMicroUSD,
        preferPermit2Upto: Bool = false,
        permit2AllowanceMicroUSD: UInt64 = 0,
        onSigning: (@Sendable (SurplusX402Terms) async -> Void)? = nil
    ) async throws(SurplusStop) -> (data: Data, receipt: SurplusTurnReceipt) {
        try chat.check(in: nil, providers: providers)
        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            throw SurplusStop(.failed, sent: false, "request body did not read as JSON")
        }
        root["stream"] = false
        if chat.privacyLevel != .default {
            root["min_privacy"] = chat.privacyLevel.rawValue
        }
        if let pin = chat.providerPin, !pin.isEmpty {
            root["provider"] = pin.count == 1 ? pin[0] : pin
        }
        guard let outbound = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) else {
            throw SurplusStop(.failed, sent: false, "request body could not be encoded")
        }
        let response = try await sendInference(
            chat: chat,
            body: outbound,
            maxTurnCapMicroUSD: maxTurnCapMicroUSD,
            preferPermit2Upto: preferPermit2Upto,
            permit2AllowanceMicroUSD: permit2AllowanceMicroUSD,
            onSigning: onSigning
        )
        let responseBody = try await Self.whole(response, maxBytes: 4 << 20)
        let requestedModel = (root["model"] as? String) ?? chat.model
        let receipt = SurplusTurnReceipt.from(headers: response.headers, modelRequested: requestedModel, now: now())
        return (responseBody, receipt)
    }

    /// Runs a zero-PII diagnostic route & model-echo sanity check (`max_tokens: 24`).
    public func probeRoute(
        chat: SurplusChat,
        providers: SurplusProviderCatalog? = nil,
        maxTurnCapMicroUSD: UInt64 = SurplusWallet.defaultMaxTurnMicroUSD,
        preferPermit2Upto: Bool = false,
        permit2AllowanceMicroUSD: UInt64 = 0,
        onSigning: (@Sendable (SurplusX402Terms) async -> Void)? = nil
    ) async throws(SurplusStop) -> SurplusProbeResult {
        try chat.check(in: nil, providers: providers)
        let messages: [[String: String]] = [
            ["role": "user", "content": "Reply with exactly one word: PONG"],
        ]
        let body = Self.chatBody(chat: chat, messages: messages, stream: false, maxTokens: 24)
        let response = try await sendInference(
            chat: chat,
            body: body,
            maxTurnCapMicroUSD: maxTurnCapMicroUSD,
            preferPermit2Upto: preferPermit2Upto,
            permit2AllowanceMicroUSD: permit2AllowanceMicroUSD,
            onSigning: onSigning
        )
        let responseBody = try await Self.whole(response)
        let obj = (try? JSONSerialization.jsonObject(with: responseBody) as? [String: Any]) ?? [:]
        let echoedModel = obj["model"] as? String
        let choices = obj["choices"] as? [[String: Any]]
        let content = ((choices?.first?["message"] as? [String: Any])?["content"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let matched = echoedModel == nil || echoedModel == chat.model || (echoedModel?.lowercased().contains(chat.model.lowercased()) == true)
        let receipt = SurplusTurnReceipt.from(headers: response.headers, modelRequested: chat.model, now: now())
        return SurplusProbeResult(
            modelRequested: chat.model,
            echoedModel: echoedModel,
            modelMatched: matched,
            answerSnippet: String(content.prefix(80)),
            receipt: receipt
        )
    }

    // MARK: - Inference Dispatch (API Key or Keyless x402 Base USDC)

    private func sendInference(
        chat: SurplusChat,
        body: Data,
        maxTurnCapMicroUSD: UInt64,
        preferPermit2Upto: Bool,
        permit2AllowanceMicroUSD: UInt64,
        onSigning: (@Sendable (SurplusX402Terms) async -> Void)?
    ) async throws(SurplusStop) -> SurplusResponse {
        let path = chat.requireZDR ? "/zdr/v1/chat/completions" : "/v1/chat/completions"
        let url = URL(string: Self.base + path)!
        var headers: [String: String] = [
            "content-type": "application/json",
            "x-si-support-hint": "off",
            "x-si-route-objective": chat.routeObjective.rawValue,
        ]
        if chat.requireZDR {
            headers["x-si-require"] = "data.zdr"
        }

        switch auth {
        case .key(let apiKey):
            headers["authorization"] = "Bearer \(apiKey)"
            let req = SurplusRequest(method: "POST", url: url, headers: headers, body: body)
            let res = try await Self.carry(req, transport)
            guard res.status == 200 else {
                let errBody = try await Self.whole(res)
                throw SurplusStop.answered(status: res.status, headers: res.headers, body: errBody, auth: auth)
            }
            return res

        case .wallet(let signer, let permit2Typed):
            // Step 1: Bare POST to receive the live x402 402 pricing challenge (nothing signed yet).
            let challengeReq = SurplusRequest(method: "POST", url: url, headers: headers, body: body)
            let challengeRes = try await Self.carry(challengeReq, transport)
            if challengeRes.status == 200 {
                // Free / zero-cost route (e.g. $0 model) succeeded without a payment signature.
                return challengeRes
            }
            let challengeBody = try await Self.whole(challengeRes)
            guard challengeRes.status == 402 else {
                throw SurplusStop.answered(status: challengeRes.status, headers: challengeRes.headers, body: challengeBody, auth: auth)
            }

            let wantUpto = preferPermit2Upto && permit2Typed != nil && permit2AllowanceMicroUSD > 0
            var terms = try SurplusWallet.parseChallenge(
                headers: challengeRes.headers,
                body: challengeBody,
                preferUpto: wantUpto
            )
            // If `upto` was selected but the quote exceeds our current on-chain Permit2 allowance,
            // fall back cleanly to gasless EIP-3009 `exact` (which requires zero Permit2 allowance).
            if terms.scheme == "upto", terms.amount.units > permit2AllowanceMicroUSD {
                terms = try SurplusWallet.parseChallenge(
                    headers: challengeRes.headers,
                    body: challengeBody,
                    preferUpto: false
                )
            }

            // Fail closed BEFORE signing if the 402 quote exceeds the local SpendGuard per-turn ceiling.
            if terms.amount.units > maxTurnCapMicroUSD {
                let quotedStr = UnifiedBalanceSummary.formatUSD(terms.amount.units)
                let capStr = UnifiedBalanceSummary.formatUSD(maxTurnCapMicroUSD)
                throw SurplusStop(
                    .exceedsTurnSpendCap,
                    sent: false,
                    "Surplus quoted \(quotedStr) for this turn, exceeding your \(capStr) per-turn cap. Nothing was signed.")
            }

            // Step 2: Sign Permit2 `upto` (exact-usage settlement) or EIP-3009 `exact`.
            let epoch = Int(now().timeIntervalSince1970)
            let paymentHeader: String
            let signedNonce: String
            if terms.scheme == "upto",
               let facilitator = terms.facilitatorAddress,
               let signPermit2 = permit2Typed {
                let permit2Nonce = SurplusWallet.decimalUint256(from: random(32))
                let permit2Transfer = SurplusPermit2Transfer(
                    from: signer.address,
                    token: terms.asset,
                    amount: terms.amount,
                    spender: SurplusWallet.uptoPermit2Proxy,
                    nonce: permit2Nonce,
                    deadline: epoch + terms.maxTimeoutSeconds,
                    to: terms.payTo,
                    facilitator: facilitator,
                    validAfter: 0
                )
                let signature: String
                do {
                    signature = try await signPermit2(SurplusWallet.permit2Authorization(permit2Transfer))
                } catch {
                    throw SurplusStop(.signing, sent: false, "Base USDC Permit2 signer refused x402 upto authorization")
                }
                paymentHeader = try SurplusWallet.permit2PaymentSignatureHeader(
                    permit2Transfer,
                    signature: signature,
                    terms: terms
                )
                signedNonce = permit2Nonce
            } else {
                let eip3009Nonce = "0x" + VeniceWallet.hex(random(32))
                let transfer = VeniceTransfer(
                    from: signer.address,
                    to: terms.payTo,
                    value: terms.amount,
                    validAfter: epoch - 600,
                    validBefore: epoch + terms.maxTimeoutSeconds,
                    nonce: eip3009Nonce
                )
                let signature: String
                do {
                    signature = try await signer.typed(SurplusWallet.authorization(transfer, terms: terms))
                } catch {
                    throw SurplusStop(.signing, sent: false, "Base USDC signer refused x402 authorization")
                }
                paymentHeader = try SurplusWallet.paymentSignatureHeader(transfer, signature: signature, terms: terms)
                signedNonce = eip3009Nonce
            }

            // Persist the uncertain-payment guard BEFORE sending the signed authorization over the wire.
            if let onSigning {
                var signedTerms = terms
                signedTerms.signedNonce = signedNonce
                await onSigning(signedTerms)
            }

            // Step 3: Retry identical request body with PAYMENT-SIGNATURE header.
            var paidHeaders = headers
            paidHeaders["payment-signature"] = paymentHeader
            let paidReq = SurplusRequest(method: "POST", url: url, headers: paidHeaders, body: body)
            let paidRes = try await Self.carry(paidReq, transport)
            guard paidRes.status == 200 else {
                let errBody = try await Self.whole(paidRes)
                throw SurplusStop.answered(status: paidRes.status, headers: paidRes.headers, body: errBody, auth: auth)
            }
            return paidRes
        }
    }

    // MARK: - Request & Response Codecs

    static func chatBody(
        chat: SurplusChat,
        messages: [[String: String]],
        stream: Bool,
        maxTokens: Int?
    ) -> Data {
        var root: [String: Any] = [
            "model": chat.model,
            "messages": messages,
            "stream": stream,
        ]
        if stream {
            root["stream_options"] = ["include_usage": true]
        }
        if let maxTokens {
            root["max_tokens"] = maxTokens
        }
        if chat.privacyLevel != .default {
            root["min_privacy"] = chat.privacyLevel.rawValue
        }
        if let pin = chat.providerPin, !pin.isEmpty {
            root["provider"] = pin.count == 1 ? pin[0] : pin
        }
        return (try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data()
    }

    private static func marketDiscounts(transport: SurplusTransport) async throws(SurplusStop) -> [String: Double] {
        let req = SurplusRequest(
            method: "GET",
            url: URL(string: base + "/api/markets")!,
            headers: ["x-si-support-hint": "off"],
            body: nil
        )
        let res = try await carry(req, transport)
        let body = try await whole(res, maxBytes: 8 << 20)
        guard res.status == 200,
              let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
              let markets = root["markets"] as? [[String: Any]] else {
            return [:]
        }
        var out: [String: Double] = [:]
        for item in markets {
            guard let id = (item["model"] as? String) ?? (item["id"] as? String) else { continue }
            if let pct = (item["best_trusted_offer_discount_pct"] as? Double)
                ?? (item["best_live_discount_pct"] as? Double)
                ?? (item["best_discount_pct"] as? Double) {
                out[id] = pct
            }
        }
        return out
    }

    static func decodeModels(from body: Data, discounts: [String: Double]) throws(SurplusStop) -> [SurplusModel] {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
              let rows = root["data"] as? [[String: Any]] else {
            throw SurplusStop(.failed, sent: true, "Surplus model catalog did not read")
        }
        let million = Decimal(1_000_000)
        let posix = Locale(identifier: "en_US_POSIX")
        var result: [SurplusModel] = []
        result.reserveCapacity(rows.count)
        for row in rows {
            guard let id = row["id"] as? String, !id.isEmpty else { continue }
            // Keep text chat models only.
            if let arch = row["architecture"] as? [String: Any],
               let outputs = arch["output_modalities"] as? [String],
               !outputs.contains("text") {
                continue
            }
            let name = (row["name"] as? String) ?? id
            let provider = (row["provider"] as? String) ?? "Marketplace"
            let context = (row["context_length"] as? Int)
                ?? ((row["top_provider"] as? [String: Any])?["context_length"] as? Int)
                ?? 128_000
            let pricing = row["pricing"] as? [String: Any]
            let promptPerToken = (pricing?["prompt"] as? String).flatMap { Decimal(string: $0, locale: posix) } ?? 0
            let completionPerToken = (pricing?["completion"] as? String).flatMap { Decimal(string: $0, locale: posix) } ?? 0
            let features = Set((row["supported_features"] as? [String]) ?? [])
            result.append(SurplusModel(
                id: id,
                name: name,
                provider: provider,
                context: context,
                inputPerMillion: promptPerToken * million,
                outputPerMillion: completionPerToken * million,
                bestDiscountPct: discounts[id],
                supportsReasoning: features.contains("reasoning") || row["reasoning"] != nil,
                supportsTools: features.contains("tools"),
                supportsStreaming: features.isEmpty || features.contains("streaming")
            ))
        }
        return result
    }

    static func carry(_ request: SurplusRequest, _ transport: SurplusTransport) async throws(SurplusStop) -> SurplusResponse {
        guard !Task.isCancelled else { throw SurplusStop(.cancelled, sent: false, "cancelled before sending") }
        do {
            return try await transport(request)
        } catch {
            if Task.isCancelled {
                throw SurplusStop(.cancelled, sent: error.sent, "cancelled while waiting")
            }
            throw SurplusStop(.unreachable, sent: error.sent, "transport did not carry \(request)")
        }
    }

    static func whole(_ response: SurplusResponse, maxBytes: Int = 1 << 20) async throws(SurplusStop) -> Data {
        var body = Data()
        do {
            for try await piece in response.body {
                body += piece
                guard body.count <= maxBytes else {
                    throw SurplusStop(.failed, sent: true, "response exceeded \(maxBytes) bytes")
                }
            }
        } catch let stop as SurplusStop {
            throw stop
        } catch {
            if Task.isCancelled { throw SurplusStop(.cancelled, sent: true, "cancelled while reading") }
            throw SurplusStop(.unreachable, sent: true, "the response broke off")
        }
        guard !Task.isCancelled else { throw SurplusStop(.cancelled, sent: true, "cancelled while reading") }
        return body
    }

    static func readStream(
        _ response: SurplusResponse,
        model: String,
        now: Date,
        partial: @Sendable (String) -> Void
    ) async throws(SurplusStop) -> SurplusAnswer {
        struct Chunk: Decodable {
            let choices: [Choice]?
            let usage: Usage?
            let buyer_cost_micro: UInt64?
            let list_cost_micro: UInt64?
            let error: Failure?

            struct Choice: Decodable {
                let delta: Delta?
                let finish_reason: String?
            }
            struct Delta: Decodable {
                let content: String?
            }
            struct Usage: Decodable {
                let prompt_tokens: Int?
                let completion_tokens: Int?
            }
            struct Failure: Decodable {
                let code: String?
            }
        }

        var events = Events()
        var text = ""
        var finish: String?
        var usage: Chunk.Usage?
        var buyerCostMicro: UInt64?
        var listCostMicro: UInt64?

        do {
            for try await piece in response.body {
                for event in events.add(piece) {
                    if event == "[DONE]" {
                        let resolvedFinish = finish ?? "stop"
                        guard !text.unicodeScalars.allSatisfy(\.properties.isWhitespace) else {
                            throw SurplusStop(.failed, sent: true, "empty answer")
                        }
                        let receipt = SurplusTurnReceipt.from(
                            headers: response.headers,
                            modelRequested: model,
                            inlineBuyerCostMicro: buyerCostMicro,
                            inlineListCostMicro: listCostMicro,
                            now: now
                        )
                        return SurplusAnswer(
                            text: text,
                            finish: resolvedFinish,
                            promptTokens: usage?.prompt_tokens,
                            answerTokens: usage?.completion_tokens,
                            receipt: receipt
                        )
                    }
                    guard let chunk = try? JSONDecoder().decode(Chunk.self, from: Data(event.utf8)) else {
                        continue
                    }
                    if let failure = chunk.error {
                        throw SurplusStop(.failed, sent: true, "stream error \(failure.code ?? "unknown")")
                    }
                    for choice in chunk.choices ?? [] {
                        if let content = choice.delta?.content, !content.isEmpty {
                            text += content
                            partial(text)
                        }
                        if let reason = choice.finish_reason { finish = reason }
                    }
                    if let u = chunk.usage { usage = u }
                    if let c = chunk.buyer_cost_micro { buyerCostMicro = c }
                    if let l = chunk.list_cost_micro { listCostMicro = l }
                }
            }
        } catch let stop as SurplusStop {
            throw stop
        } catch {
            if Task.isCancelled { throw SurplusStop(.cancelled, sent: true, "cancelled while reading") }
            throw SurplusStop(.unreachable, sent: true, "the stream broke off")
        }

        // Some providers close SSE cleanly after finish_reason without emitting [DONE].
        if !text.unicodeScalars.allSatisfy(\.properties.isWhitespace), let finish {
            let receipt = SurplusTurnReceipt.from(
                headers: response.headers,
                modelRequested: model,
                inlineBuyerCostMicro: buyerCostMicro,
                inlineListCostMicro: listCostMicro,
                now: now
            )
            return SurplusAnswer(
                text: text,
                finish: finish,
                promptTokens: usage?.prompt_tokens,
                answerTokens: usage?.completion_tokens,
                receipt: receipt
            )
        }
        throw SurplusStop(.failed, sent: true, "stream ended before completion")
    }
}
