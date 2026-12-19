import Foundation

public typealias SurplusRequest = VeniceRequest
public typealias SurplusResponse = VeniceResponse
public typealias SurplusTransport = VeniceTransport

public enum SurplusAuth: Sendable {
    case key(String), wallet(VeniceSigner, permit2Typed: (@Sendable (Data) async throws -> String)? = nil)
}

extension SurplusAuth: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { switch self { case .key: "key"; case .wallet: "wallet" } }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["auth": description]) }
}

public enum SurplusPrivacyLevel: String, Codable, Sendable, CaseIterable, Identifiable {
    case `default` = "none", protected = "seller_private", zeroRetention = "zero_retention", confidential = "confidential"
    public var id: Self { self }
    public var name: String { meta.0 }
    public var shortName: String { meta.1 }
    public var about: String { meta.2 }
    public var rank: Int { meta.3 }

    private var meta: (String, String, String, Int) {
        switch self {
        case .default: ("Default (Trusted sellers)", "Default", "Routes to Surplus's marketplace sellers (trusted providers by default). Cloak still strips secrets/PII locally and can hide your IP over Tor, but sellers' upstream accounts may log prompts under their provider policy.", 0)
        case .protected: ("Protected (Hidden from sellers)", "Protected", "Asks Surplus for `seller_private`: trusted providers reviewed by Surplus as hiding request content from sellers. Blocks requests if Surplus cannot enforce privacy levels.", 1)
        case .zeroRetention: ("Zero retention (ZDR)", "Zero retention", "Asks Surplus for `zero_retention` / ZDR providers whose published terms state prompts are not kept. Blocks requests if Surplus reports ZDR routing is unavailable.", 2)
        case .confidential: ("Confidential", "Confidential", "Asks Surplus for `confidential` enclave-backed providers. Blocks requests while Surplus reports no confidential supply.", 3)
        }
    }
}

public enum SurplusRouteObjective: String, Codable, Sendable, CaseIterable, Identifiable {
    case price, latency, reliability, cache
    public var id: Self { self }
    public var name: String { switch self { case .price: "Lowest price"; case .latency: "Lowest latency"; case .reliability: "Highest reliability"; case .cache: "Prompt cache affinity" } }
}

public struct SurplusModel: Sendable, Equatable, Identifiable {
    public let id: String, name: String, provider: String, context: Int, inputPerMillion: Decimal, outputPerMillion: Decimal
    public let bestDiscountPct: Double?, supportsReasoning: Bool, supportsTools: Bool, supportsStreaming: Bool
    public let createdAt: Date?
    public init(
        id: String, name: String, provider: String, context: Int, inputPerMillion: Decimal, outputPerMillion: Decimal,
        bestDiscountPct: Double? = nil, supportsReasoning: Bool = false, supportsTools: Bool = false, supportsStreaming: Bool = true,
        createdAt: Date? = nil
    ) {
        self.id = id; self.name = name; self.provider = provider; self.context = context; self.inputPerMillion = inputPerMillion
        self.outputPerMillion = outputPerMillion; self.bestDiscountPct = bestDiscountPct
        self.supportsReasoning = supportsReasoning; self.supportsTools = supportsTools; self.supportsStreaming = supportsStreaming
        self.createdAt = createdAt
    }

    /// Strict weak ordering for Surplus catalog display: highest finite discount first,
    /// then case-insensitive name, exact name, and `id` tie-break.
    public static func isOrderedBefore(_ lhs: SurplusModel, _ rhs: SurplusModel) -> Bool {
        let ld = lhs.bestDiscountPct.flatMap { $0.isFinite ? $0 : nil }
        let rd = rhs.bestDiscountPct.flatMap { $0.isFinite ? $0 : nil }
        switch (ld, rd) {
        case let (.some(a), .some(b)) where a != b:
            return a > b
        case (.some, .none):
            return true
        case (.none, .some):
            return false
        default:
            let nameOrder = lhs.name.localizedCaseInsensitiveCompare(rhs.name)
            if nameOrder != .orderedSame {
                return nameOrder == .orderedAscending
            }
            if lhs.name != rhs.name {
                return lhs.name < rhs.name
            }
            return lhs.id < rhs.id
        }
    }

    public static func sortByBestDiscount(_ models: [SurplusModel]) -> [SurplusModel] {
        models.sorted(by: isOrderedBefore)
    }
}

public struct SurplusUpstreamProvider: Sendable, Equatable, Identifiable {
    public let id: String, name: String, trusted: Bool, zdr: Bool, privacyLevel: String?
    public init(id: String, name: String, trusted: Bool, zdr: Bool, privacyLevel: String?) { self.id = id; self.name = name; self.trusted = trusted; self.zdr = zdr; self.privacyLevel = privacyLevel }
}

public struct SurplusProviderCatalog: Sendable, Equatable {
    public let zdrRoutingAvailable: Bool, minPrivacyAvailable: Bool, providers: [SurplusUpstreamProvider]
    public var trustedCount: Int { providers.filter(\.trusted).count }
    public init(zdrRoutingAvailable: Bool, minPrivacyAvailable: Bool = false, providers: [SurplusUpstreamProvider] = []) {
        self.zdrRoutingAvailable = zdrRoutingAvailable; self.minPrivacyAvailable = minPrivacyAvailable; self.providers = providers
    }
}

public struct SurplusChat: Codable, Sendable, Equatable {
    public enum Pays: String, Codable, Sendable, CaseIterable { case wallet, key }
    public let model: String, pays: Pays, privacyLevel: SurplusPrivacyLevel, requireZDR: Bool, trustedOnly: Bool, routeObjective: SurplusRouteObjective, providerPin: [String]?

    public init(
        model: String, pays: Pays = .wallet, privacyLevel: SurplusPrivacyLevel = .default, requireZDR: Bool = false,
        trustedOnly: Bool = true, routeObjective: SurplusRouteObjective = .price, providerPin: [String]? = nil
    ) {
        self.model = model; self.pays = pays; self.privacyLevel = privacyLevel; self.requireZDR = requireZDR
        self.trustedOnly = trustedOnly; self.routeObjective = routeObjective; self.providerPin = providerPin
    }

    public var privacySummary: String {
        if requireZDR { return "ZDR required" }
        if privacyLevel != .default { return privacyLevel.shortName }
        return trustedOnly ? "Trusted sellers" : "All sellers"
    }

    public func check(in models: [SurplusModel]?, providers: SurplusProviderCatalog?) throws(SurplusStop) {
        if let models, !models.contains(where: { $0.id == self.model }) { throw SurplusStop(.modelGone, sent: false, "model \(model) is no longer listed on Surplus Intelligence") }
        if requireZDR, let providers, !providers.zdrRoutingAvailable { throw SurplusStop(.zdrUnavailable, sent: false, "Surplus currently reports zdr_routing_available=false; refusing to downgrade to non-ZDR routing") }
        if privacyLevel != .default, let providers {
            if privacyLevel == .zeroRetention && !providers.zdrRoutingAvailable && !providers.minPrivacyAvailable {
                throw SurplusStop(.privacyLevelUnavailable, sent: false, "Surplus currently does not enforce \(privacyLevel.rawValue); refusing to downgrade")
            }
            if !providers.minPrivacyAvailable { throw SurplusStop(.privacyLevelUnavailable, sent: false, "Surplus currently reports min_privacy_available=false; refusing to downgrade") }
        }
    }
}

public struct SurplusTurnReceipt: Codable, Sendable, Equatable {
    public let requestID: String?, servedBy: String?, providerFamily: String?, privacyLevel: String?
    public let attempts: Int?, routingDecisionMs: Int?, buyerCostMicro: UInt64?, listCostMicro: UInt64?
    public let adaptedParams: String?, paymentTxHash: String?, modelRequested: String, timestamp: Date

    public init(
        requestID: String?, servedBy: String?, providerFamily: String?, privacyLevel: String?, attempts: Int?, routingDecisionMs: Int?,
        buyerCostMicro: UInt64?, listCostMicro: UInt64?, adaptedParams: String?, paymentTxHash: String?, modelRequested: String, timestamp: Date = .now
    ) {
        self.requestID = requestID; self.servedBy = servedBy; self.providerFamily = providerFamily; self.privacyLevel = privacyLevel
        self.attempts = attempts; self.routingDecisionMs = routingDecisionMs; self.buyerCostMicro = buyerCostMicro; self.listCostMicro = listCostMicro
        self.adaptedParams = adaptedParams; self.paymentTxHash = paymentTxHash; self.modelRequested = modelRequested; self.timestamp = timestamp
    }

    public static func from(headers: [String: String], modelRequested: String, inlineBuyerCostMicro: UInt64? = nil, inlineListCostMicro: UInt64? = nil, now: Date = .now) -> SurplusTurnReceipt {
        let h = Dictionary(headers.map { ($0.key.lowercased(), $0.value) }, uniquingKeysWith: { _, latest in latest })
        return SurplusTurnReceipt(
            requestID: h["x-request-id"], servedBy: h["x-si-served-by"], providerFamily: h["x-si-provider-family"],
            privacyLevel: h["x-si-privacy-level"], attempts: (h["x-si-marketplace-attempts"] ?? h["x-si-attempts"]).flatMap(Int.init),
            routingDecisionMs: h["x-si-routing-decision-ms"].flatMap(Int.init),
            buyerCostMicro: inlineBuyerCostMicro ?? h["x-si-buyer-cost-micro"].flatMap(UInt64.init),
            listCostMicro: inlineListCostMicro ?? h["x-si-list-cost-micro"].flatMap(UInt64.init), adaptedParams: h["x-si-adapted-params"],
            paymentTxHash: SurplusWallet.parsePaymentResponse(headers: h)?.transaction, modelRequested: modelRequested, timestamp: now)
    }

    public var savingsPercent: Int? {
        guard let buyer = buyerCostMicro, let list = listCostMicro, list > buyer else { return nil }
        let pct = Int((Double(list - buyer) / Double(list) * 100.0).rounded())
        return pct > 0 ? pct : nil
    }

    public func mismatchReportText() -> String {
        """
        Surplus Intelligence Model Mismatch Report (generated by Cloak)
        - x-request-id: \(requestID ?? "unavailable")
        - x-si-served-by: \(servedBy ?? "unavailable")
        - x-si-provider-family: \(providerFamily ?? "unavailable")
        - x-si-marketplace-attempts: \(attempts.map(String.init) ?? "unavailable")
        - x-si-privacy-level: \(privacyLevel ?? "unavailable")
        - model requested: \(modelRequested)
        - timestamp (UTC): \(ISO8601DateFormatter().string(from: timestamp))
        - note: Prompt text, API keys, and wallet credentials are omitted by Cloak.
        """
    }
}

public struct SurplusAnswer: Sendable, Equatable {
    public let text: String, finish: String, promptTokens: Int?, answerTokens: Int?, receipt: SurplusTurnReceipt
}

public struct SurplusAccount: Sendable, Equatable {
    public let usd: Decimal?, canSpend: Bool, minPrivacyAvailable: Bool, zdrRoutingAvailable: Bool
    public init(usd: Decimal?, canSpend: Bool, minPrivacyAvailable: Bool = false, zdrRoutingAvailable: Bool = false) {
        self.usd = usd; self.canSpend = canSpend; self.minPrivacyAvailable = minPrivacyAvailable; self.zdrRoutingAvailable = zdrRoutingAvailable
    }
}

public struct SurplusProbeResult: Sendable, Equatable {
    public let modelRequested: String, echoedModel: String?, modelMatched: Bool, answerSnippet: String, receipt: SurplusTurnReceipt
    public init(modelRequested: String, echoedModel: String?, modelMatched: Bool, answerSnippet: String, receipt: SurplusTurnReceipt) {
        self.modelRequested = modelRequested; self.echoedModel = echoedModel; self.modelMatched = modelMatched; self.answerSnippet = answerSnippet; self.receipt = receipt
    }
}

public struct SurplusStop: Error, Sendable, Equatable {
    public enum Kind: String, Sendable, Equatable {
        case badKey, noFunds, exceedsTurnSpendCap, networkNotAllowed, uncertainPaymentPending, zdrUnavailable, privacyLevelUnavailable
        case noHealthyTrustedSellers, modelGone, notUSDC, permit2AllowanceRequired, torExitBlocked, rateLimited, busy, unreachable, signing, cancelled, failed
    }

    public enum WalletPayment: Sendable { case unsigned, submitted }
    public let kind: Kind, sent: Bool, text: String
    public var walletPayment: WalletPayment?
    public init(_ kind: Kind, sent: Bool, _ text: String) { self.kind = kind; self.sent = sent; self.text = text }
    public var title: String { walletPayment == .submitted ? "Payment unconfirmed" : copy.0 }
    public var message: String {
        walletPayment == .submitted
            ? "The signed Base USDC payment may still settle. Check its status before retrying."
            : copy.1
    }

    private var copy: (String, String) {
        switch kind {
        case .badKey: ("Surplus API key refused", "Check your Surplus buyer API key (`inf_...`) in Settings → Cloud → Surplus.")
        case .noFunds: ("Not enough funds for Surplus", "Add Base USDC to your Surplus wallet or top up your Surplus account balance.")
        case .exceedsTurnSpendCap: ("Above per-turn spend cap", text)
        case .networkNotAllowed: ("Blocked by Spend Guardrails", text)
        case .uncertainPaymentPending: ("Previous payment still settling", "An earlier signed Base USDC payment may still settle. Wait for it to clear before retrying.")
        case .zdrUnavailable: ("Zero Data Retention unavailable", "Surplus cannot enforce Zero Data Retention for this request right now. Cloak blocked sending rather than downgrading.")
        case .privacyLevelUnavailable: ("Privacy level unavailable", "Surplus cannot enforce your chosen privacy level right now. Cloak blocked sending rather than downgrading.")
        case .noHealthyTrustedSellers: ("No healthy trusted sellers", "No healthy trusted seller is available for this model right now. Try again shortly or pick another model.")
        case .modelGone: ("Model unavailable", "This model is no longer listed on Surplus Intelligence. Choose another model in the picker.")
        case .notUSDC: ("Unexpected payment terms", "Surplus returned payment terms that did not match Base mainnet USDC. Nothing was signed.")
        case .permit2AllowanceRequired: ("Permit2 approval needed", "Permit2 USDC allowance on Base is below this turn's ceiling. Refresh balances or increase Permit2 allowance in Settings → Cloud → Surplus.")
        case .torExitBlocked: ("Tor exit blocked by Cloudflare", "Cloudflare challenged this Tor exit. Retry to rotate to a fresh Tor circuit, or switch Connection to Direct.")
        case .rateLimited: ("Rate limited", "Surplus rate-limited this request. Wait a moment and try again.")
        case .busy: ("Surplus sellers busy", "Surplus sellers are temporarily unavailable for this model. Try again shortly.")
        case .unreachable: ("Couldn't reach Surplus", "Could not reach api.surplusintelligence.ai. Check your connection or Tor status.")
        case .signing: ("Could not sign payment", "Cloak could not sign the Base USDC x402 payment locally.")
        case .cancelled: ("Cancelled", "Request was cancelled.")
        case .failed: ("Surplus request failed", "Surplus could not complete this request (\(text)).")
        }
    }

    static func answered(status: Int, headers: [String: String], body: Data, auth: SurplusAuth?) -> SurplusStop {
        let p = String(decoding: body.prefix(1024), as: UTF8.self).lowercased()
        let cfMitigated = headers.first { $0.key.lowercased() == "cf-mitigated" } != nil
        if cfMitigated || (status == 403 && (p.contains("just a moment") || p.contains("cf-browser-verification") || p.contains("challenge-platform"))) {
            return SurplusStop(.torExitBlocked, sent: true, "HTTP \(status) Cloudflare challenge")
        }
        let obj = try? JSONSerialization.jsonObject(with: body) as? [String: Any]
        let code = (obj?["error"] as? [String: Any])?["code"] as? String ?? obj?["code"] as? String
        if code == "zdr_unavailable" || code == "zdr_routing_unavailable" { return SurplusStop(.zdrUnavailable, sent: true, "HTTP \(status) \(code ?? "")") }
        if ["privacy_level_unavailable", "privacy_level_capacity_unavailable", "privacy_levels_not_enabled"].contains(code ?? "") { return SurplusStop(.privacyLevelUnavailable, sent: true, "HTTP \(status) \(code ?? "")") }
        if code == "no_healthy_trusted_sellers" { return SurplusStop(.noHealthyTrustedSellers, sent: true, "HTTP \(status) no_healthy_trusted_sellers") }
        if code == "no_sellers_for_model" || code == "unsupported_model" { return SurplusStop(.modelGone, sent: true, "HTTP \(status) \(code ?? "")") }
        switch status {
        case 401, 403: if case .key = auth { return SurplusStop(.badKey, sent: true, "HTTP \(status) \(code ?? "unauthorized")") }; return SurplusStop(.failed, sent: true, "HTTP \(status) \(code ?? "forbidden")")
        case 402: return SurplusStop(.noFunds, sent: true, "HTTP 402 \(code ?? "payment_required")")
        case 412: return code?.uppercased() == "PERMIT2_ALLOWANCE_REQUIRED" ? SurplusStop(.permit2AllowanceRequired, sent: true, "HTTP 412 PERMIT2_ALLOWANCE_REQUIRED") : SurplusStop(.failed, sent: true, "HTTP 412 \(code ?? "precondition_failed")")
        case 429: return SurplusStop(.rateLimited, sent: true, "HTTP 429 \(code ?? "rate_limited")")
        case 502, 503, 504: return SurplusStop(.busy, sent: true, "HTTP \(status) \(code ?? "unavailable")")
        default: return SurplusStop(.failed, sent: true, "HTTP \(status) \(code ?? "error")")
        }
    }
}

public struct Surplus: Sendable {
    public static let base = "https://api.surplusintelligence.ai", defaultModelID = "claude-sonnet-4.5"
    public let auth: SurplusAuth, transport: SurplusTransport, now: @Sendable () -> Date, random: @Sendable (Int) -> [UInt8]

    public init(
        auth: SurplusAuth, transport: @escaping SurplusTransport, now: @escaping @Sendable () -> Date = { .now },
        random: @escaping @Sendable (Int) -> [UInt8] = CloakRandom.bytes
    ) { self.auth = auth; self.transport = transport; self.now = now; self.random = random }

    public static func models(transport: SurplusTransport) async throws(SurplusStop) -> [SurplusModel] {
        let body = try await getBody(path: "/v1/models", maxBytes: 8 << 20, transport: transport)
        return try decodeModels(from: body, discounts: (try? await marketDiscounts(transport: transport)) ?? [:])
    }

    public static func providers(transport: SurplusTransport) async throws(SurplusStop) -> SurplusProviderCatalog {
        guard let root = try? JSONSerialization.jsonObject(with: try await getBody(path: "/api/providers", maxBytes: 4 << 20, transport: transport)) as? [String: Any] else {
            throw SurplusStop(.failed, sent: true, "Surplus provider catalog did not read")
        }
        let parsed: [SurplusUpstreamProvider] = ((root["providers"] as? [[String: Any]]) ?? (root["data"] as? [[String: Any]]) ?? []).compactMap { r in
            guard let id = (r["id"] as? String) ?? (r["name"] as? String), !id.isEmpty else { return nil }
            return SurplusUpstreamProvider(id: id, name: (r["name"] as? String) ?? id, trusted: (r["trusted"] as? Bool) ?? false,
                                           zdr: (r["zdr"] as? Bool) ?? false, privacyLevel: (r["privacy_level"] as? String) ?? (r["privacyLevel"] as? String))
        }
        return SurplusProviderCatalog(zdrRoutingAvailable: (root["zdr_routing_available"] as? Bool) ?? false, minPrivacyAvailable: (root["min_privacy_available"] as? Bool) ?? false, providers: parsed)
    }

    public func account() async throws(SurplusStop) -> SurplusAccount {
        guard case .key(let apiKey) = auth else { return SurplusAccount(usd: nil, canSpend: true) }
        guard let root = try? JSONSerialization.jsonObject(with: try await Self.getBody(path: "/v1/buyer/me", apiKey: apiKey, transport: transport, auth: auth)) as? [String: Any] else {
            throw SurplusStop(.failed, sent: true, "Surplus buyer account did not read")
        }
        let balanceUSD: Decimal? = (root["balance_micro"] as? NSNumber).map { Decimal($0.int64Value) / Decimal(1_000_000) }
            ?? (root["balance_usd"] as? NSNumber)?.decimalValue ?? (root["balance"] as? NSNumber)?.decimalValue
            ?? ((root["balance_usd"] as? String) ?? (root["balance"] as? String)).flatMap { Decimal(string: $0, locale: Locale(identifier: "en_US_POSIX")) }
        let pref = (try? await Self.getBody(path: "/v1/buyer/preferences", apiKey: apiKey, transport: transport, auth: auth)).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        return SurplusAccount(usd: balanceUSD, canSpend: (balanceUSD ?? Decimal(1)) > 0, minPrivacyAvailable: (pref?["min_privacy_available"] as? Bool) ?? false, zdrRoutingAvailable: (pref?["zdr_routing_available"] as? Bool) ?? false)
    }

    public static func enforceSpendPolicy(_ policy: SpendPolicy?, amountMicroUSD: UInt64? = nil, payTo: String? = nil) throws(SurplusStop) {
        guard let policy, policy.enabled else { return }
        guard policy.allowedNetworks.contains(.base) else { throw SurplusStop(.networkNotAllowed, sent: false, "Blocked by Spend Guardrails: Base is disabled under Settings → Connected Apps → Allowed networks.") }
        if !policy.allowedProviders.isEmpty, !policy.allowedProviders.contains("surplus") { throw SurplusStop(.networkNotAllowed, sent: false, SpendRejection.providerNotAllowed("surplus").message) }
        if let amountMicroUSD, amountMicroUSD > policy.perCallLimitMicroUSD { throw SurplusStop(.exceedsTurnSpendCap, sent: false, SpendRejection.exceedsPerCallLimit(requested: amountMicroUSD, limit: policy.perCallLimitMicroUSD).message) }
        if let payTo, !policy.allowedRecipients.isEmpty, !policy.allowedRecipients.contains(payTo.lowercased()) { throw SurplusStop(.networkNotAllowed, sent: false, SpendRejection.recipientNotAllowed(payTo).message) }
    }

    public func ask(
        _ chat: SurplusChat, turn: UUID, in conversation: Conversation, cachedModels: [SurplusModel]? = nil,
        providers: SurplusProviderCatalog? = nil, maxTurnCapMicroUSD: UInt64 = SurplusWallet.defaultMaxTurnMicroUSD,
        spendPolicy: SpendPolicy? = nil, preferPermit2Upto: Bool = false, permit2AllowanceMicroUSD: UInt64 = 0,
        onSigning: (@Sendable (SurplusX402Terms) async -> Void)? = nil, partial: @Sendable (String) -> Void
    ) async throws(SurplusStop) -> SurplusAnswer {
        try chat.check(in: cachedModels, providers: providers)
        guard let messages = Remote.messages(for: turn, in: conversation) else { throw SurplusStop(.failed, sent: false, "the turn is not in the conversation") }
        let res = try await sendInference(chat: chat, body: Self.chatBody(chat: chat, messages: messages, stream: true, maxTokens: nil), maxTurnCapMicroUSD: maxTurnCapMicroUSD,
                                          spendPolicy: spendPolicy, preferPermit2Upto: preferPermit2Upto, permit2AllowanceMicroUSD: permit2AllowanceMicroUSD, onSigning: onSigning)
        return try await Self.readStream(res, model: chat.model, now: now(), partial: partial)
    }

    private static func prepareDoorBody(_ body: Data, chat: SurplusChat, stream: Bool) throws(SurplusStop) -> (data: Data, model: String) {
        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else { throw SurplusStop(.failed, sent: false, "request body did not read as JSON") }
        root["stream"] = stream
        if stream, root["stream_options"] == nil { root["stream_options"] = ["include_usage": true] }
        if chat.privacyLevel != .default { root["min_privacy"] = chat.privacyLevel.rawValue }
        if let pin = chat.providerPin, !pin.isEmpty { root["provider"] = pin.count == 1 ? pin[0] : pin }
        guard let outbound = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) else { throw SurplusStop(.failed, sent: false, "request body could not be encoded") }
        return (outbound, (root["model"] as? String) ?? chat.model)
    }

    public func complete(
        body: Data, chat: SurplusChat, providers: SurplusProviderCatalog? = nil, maxTurnCapMicroUSD: UInt64 = SurplusWallet.defaultMaxTurnMicroUSD,
        spendPolicy: SpendPolicy? = nil, preferPermit2Upto: Bool = false, permit2AllowanceMicroUSD: UInt64 = 0, onSigning: (@Sendable (SurplusX402Terms) async -> Void)? = nil
    ) async throws(SurplusStop) -> (data: Data, receipt: SurplusTurnReceipt) {
        try chat.check(in: nil, providers: providers)
        let (outbound, model) = try Self.prepareDoorBody(body, chat: chat, stream: false)
        let res = try await sendInference(chat: chat, body: outbound, maxTurnCapMicroUSD: maxTurnCapMicroUSD, spendPolicy: spendPolicy, preferPermit2Upto: preferPermit2Upto,
                                          permit2AllowanceMicroUSD: permit2AllowanceMicroUSD, onSigning: onSigning)
        return (try await Self.whole(res, maxBytes: 4 << 20), SurplusTurnReceipt.from(headers: res.headers, modelRequested: model, now: now()))
    }

    public func openStream(
        body: Data, chat: SurplusChat, providers: SurplusProviderCatalog? = nil, maxTurnCapMicroUSD: UInt64 = SurplusWallet.defaultMaxTurnMicroUSD,
        spendPolicy: SpendPolicy? = nil, preferPermit2Upto: Bool = false, permit2AllowanceMicroUSD: UInt64 = 0, onSigning: (@Sendable (SurplusX402Terms) async -> Void)? = nil
    ) async throws(SurplusStop) -> (response: SurplusResponse, receipt: SurplusTurnReceipt) {
        try chat.check(in: nil, providers: providers)
        let (outbound, model) = try Self.prepareDoorBody(body, chat: chat, stream: true)
        let res = try await sendInference(chat: chat, body: outbound, maxTurnCapMicroUSD: maxTurnCapMicroUSD, spendPolicy: spendPolicy, preferPermit2Upto: preferPermit2Upto,
                                          permit2AllowanceMicroUSD: permit2AllowanceMicroUSD, onSigning: onSigning)
        return (res, SurplusTurnReceipt.from(headers: res.headers, modelRequested: model, now: now()))
    }

    public func probeRoute(
        chat: SurplusChat, providers: SurplusProviderCatalog? = nil, maxTurnCapMicroUSD: UInt64 = SurplusWallet.defaultMaxTurnMicroUSD,
        spendPolicy: SpendPolicy? = nil, preferPermit2Upto: Bool = false, permit2AllowanceMicroUSD: UInt64 = 0, onSigning: (@Sendable (SurplusX402Terms) async -> Void)? = nil
    ) async throws(SurplusStop) -> SurplusProbeResult {
        try chat.check(in: nil, providers: providers)
        let body = Self.chatBody(chat: chat, messages: [["role": "user", "content": "Reply with exactly one word: PONG"]], stream: false, maxTokens: 24)
        let res = try await sendInference(chat: chat, body: body, maxTurnCapMicroUSD: maxTurnCapMicroUSD, spendPolicy: spendPolicy, preferPermit2Upto: preferPermit2Upto,
                                          permit2AllowanceMicroUSD: permit2AllowanceMicroUSD, onSigning: onSigning)
        let obj = (try? JSONSerialization.jsonObject(with: try await Self.whole(res)) as? [String: Any]) ?? [:]
        let echoedModel = obj["model"] as? String
        let content = (((obj["choices"] as? [[String: Any]])?.first?["message"] as? [String: Any])?["content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let matched = echoedModel == nil || echoedModel == chat.model || (echoedModel?.lowercased().contains(chat.model.lowercased()) == true)
        return SurplusProbeResult(modelRequested: chat.model, echoedModel: echoedModel, modelMatched: matched, answerSnippet: String(content.prefix(80)),
                                  receipt: SurplusTurnReceipt.from(headers: res.headers, modelRequested: chat.model, now: now()))
    }

    private func sendInference(
        chat: SurplusChat, body: Data, maxTurnCapMicroUSD: UInt64, spendPolicy: SpendPolicy?, preferPermit2Upto: Bool,
        permit2AllowanceMicroUSD: UInt64, onSigning: (@Sendable (SurplusX402Terms) async -> Void)?
    ) async throws(SurplusStop) -> SurplusResponse {
        let url = URL(string: Self.base + (chat.requireZDR ? "/zdr/v1/chat/completions" : "/v1/chat/completions"))!
        var headers = ["content-type": "application/json", "x-si-support-hint": "off", "x-si-route-objective": chat.routeObjective.rawValue]
        if chat.requireZDR { headers["x-si-require"] = "data.zdr" }
        switch auth {
        case .key(let apiKey):
            headers["authorization"] = "Bearer \(apiKey)"
            let res = try await Self.carry(SurplusRequest(method: "POST", url: url, headers: headers, body: body), transport)
            guard res.status == 200 else { throw SurplusStop.answered(status: res.status, headers: res.headers, body: try await Self.whole(res), auth: auth) }
            return res
        case .wallet(let signer, let permit2Typed):
            try Self.enforceSpendPolicy(spendPolicy)
            let challengeRes = try await Self.carry(SurplusRequest(method: "POST", url: url, headers: headers, body: body), transport)
            if challengeRes.status == 200 { return challengeRes }
            let challengeBody = try await Self.whole(challengeRes)
            guard challengeRes.status == 402 else { throw SurplusStop.answered(status: challengeRes.status, headers: challengeRes.headers, body: challengeBody, auth: auth) }
            let wantUpto = preferPermit2Upto && permit2Typed != nil && permit2AllowanceMicroUSD > 0
            var terms = try SurplusWallet.parseChallenge(headers: challengeRes.headers, body: challengeBody, preferUpto: wantUpto)
            if terms.scheme == "upto", (terms.amount.units > permit2AllowanceMicroUSD || terms.facilitatorAddress == nil || permit2Typed == nil) {
                if let exact = try? SurplusWallet.parseChallenge(headers: challengeRes.headers, body: challengeBody, preferUpto: false), exact.scheme == "exact" {
                    terms = exact
                } else {
                    let low = terms.amount.units > permit2AllowanceMicroUSD
                    throw SurplusStop(low ? .permit2AllowanceRequired : .notUSDC, sent: false, low ? "Permit2 USDC allowance on Base is below this turn's ceiling." : "Surplus upto challenge requires Permit2 signing and a valid facilitator.")
                }
            }
            if terms.amount.units > maxTurnCapMicroUSD {
                throw SurplusStop(.exceedsTurnSpendCap, sent: false, "Surplus quoted \(UnifiedBalanceSummary.formatUSD(terms.amount.units)) for this turn, exceeding your \(UnifiedBalanceSummary.formatUSD(maxTurnCapMicroUSD)) per-turn cap. Nothing was signed.")
            }
            try Self.enforceSpendPolicy(spendPolicy, amountMicroUSD: terms.amount.units, payTo: terms.payTo)
            let epoch = Int(now().timeIntervalSince1970), paymentHeader: String, signedNonce: String
            if terms.scheme == "upto" {
                guard let facilitator = terms.facilitatorAddress, let signPermit2 = permit2Typed else {
                    throw SurplusStop(.notUSDC, sent: false, "Surplus upto challenge requires Permit2 signing and a valid facilitator.")
                }
                let nonce = SurplusWallet.decimalUint256(from: random(32))
                let transfer = SurplusPermit2Transfer(from: signer.address, token: terms.asset, amount: terms.amount, spender: SurplusWallet.uptoPermit2Proxy,
                                                      nonce: nonce, deadline: epoch + terms.maxTimeoutSeconds, to: terms.payTo, facilitator: facilitator, validAfter: 0)
                let sig: String; do { sig = try await signPermit2(SurplusWallet.permit2Authorization(transfer)) } catch { throw SurplusStop(.signing, sent: false, "Base USDC Permit2 signer refused x402 upto authorization") }
                paymentHeader = try SurplusWallet.permit2PaymentSignatureHeader(transfer, signature: sig, terms: terms); signedNonce = nonce
            } else {
                let nonce = "0x" + VeniceWallet.hex(random(32))
                let transfer = VeniceTransfer(from: signer.address, to: terms.payTo, value: terms.amount, validAfter: epoch - 600, validBefore: epoch + terms.maxTimeoutSeconds, nonce: nonce)
                let sig: String; do { sig = try await signer.typed(SurplusWallet.authorization(transfer, terms: terms)) } catch { throw SurplusStop(.signing, sent: false, "Base USDC signer refused x402 authorization") }
                paymentHeader = try SurplusWallet.paymentSignatureHeader(transfer, signature: sig, terms: terms); signedNonce = nonce
            }
            if let onSigning { var signedTerms = terms; signedTerms.signedNonce = signedNonce; await onSigning(signedTerms) }
            var paidHeaders = headers; paidHeaders["payment-signature"] = paymentHeader
            let paidRes = try await Self.carry(SurplusRequest(method: "POST", url: url, headers: paidHeaders, body: body), transport)
            guard paidRes.status == 200 else { throw SurplusStop.answered(status: paidRes.status, headers: paidRes.headers, body: try await Self.whole(paidRes), auth: auth) }
            return paidRes
        }
    }

    private static func getBody(path: String, apiKey: String? = nil, maxBytes: Int = 1 << 20, transport: SurplusTransport, auth: SurplusAuth? = nil) async throws(SurplusStop) -> Data {
        var headers = ["x-si-support-hint": "off"]; if let apiKey { headers["authorization"] = "Bearer \(apiKey)" }
        let res = try await carry(SurplusRequest(method: "GET", url: URL(string: base + path)!, headers: headers, body: nil), transport)
        let body = try await whole(res, maxBytes: maxBytes)
        guard res.status == 200 else { throw SurplusStop.answered(status: res.status, headers: res.headers, body: body, auth: auth) }
        return body
    }

    static func chatBody(chat: SurplusChat, messages: [[String: String]], stream: Bool, maxTokens: Int?) -> Data {
        var root: [String: Any] = ["model": chat.model, "messages": messages, "stream": stream]
        if stream { root["stream_options"] = ["include_usage": true] }
        if let maxTokens { root["max_tokens"] = maxTokens }
        if chat.privacyLevel != .default { root["min_privacy"] = chat.privacyLevel.rawValue }
        if let pin = chat.providerPin, !pin.isEmpty { root["provider"] = pin.count == 1 ? pin[0] : pin }
        return (try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data()
    }

    private static func marketDiscounts(transport: SurplusTransport) async throws(SurplusStop) -> [String: Double] {
        guard let root = try? JSONSerialization.jsonObject(with: try await getBody(path: "/api/markets", maxBytes: 8 << 20, transport: transport)) as? [String: Any],
              let markets = root["markets"] as? [[String: Any]] else { return [:] }
        var out: [String: Double] = [:]
        for item in markets {
            if let id = (item["model"] as? String) ?? (item["id"] as? String),
               let pct = (item["best_trusted_offer_discount_pct"] as? Double) ?? (item["best_live_discount_pct"] as? Double) ?? (item["best_discount_pct"] as? Double) { out[id] = pct }
        }
        return out
    }

    static func decodeModels(from body: Data, discounts: [String: Double]) throws(SurplusStop) -> [SurplusModel] {
        guard let rows = (try? JSONSerialization.jsonObject(with: body) as? [String: Any])?["data"] as? [[String: Any]] else {
            throw SurplusStop(.failed, sent: true, "Surplus model catalog did not read")
        }
        let million = Decimal(1_000_000), posix = Locale(identifier: "en_US_POSIX")
        return rows.compactMap { r in
            guard let id = r["id"] as? String, !id.isEmpty else { return nil }
            if let outs = (r["architecture"] as? [String: Any])?["output_modalities"] as? [String], !outs.contains("text") { return nil }
            let pricing = r["pricing"] as? [String: Any], features = Set((r["supported_features"] as? [String]) ?? [])
            let prompt = (pricing?["prompt"] as? String).flatMap { Decimal(string: $0, locale: posix) } ?? 0
            let completion = (pricing?["completion"] as? String).flatMap { Decimal(string: $0, locale: posix) } ?? 0
            let context = (r["context_length"] as? Int) ?? ((r["top_provider"] as? [String: Any])?["context_length"] as? Int) ?? 128_000
            return SurplusModel(id: id, name: (r["name"] as? String) ?? id, provider: (r["provider"] as? String) ?? "Marketplace", context: context,
                                inputPerMillion: prompt * million, outputPerMillion: completion * million, bestDiscountPct: discounts[id],
                                supportsReasoning: features.contains("reasoning") || r["reasoning"] != nil, supportsTools: features.contains("tools"),
                                supportsStreaming: features.isEmpty || features.contains("streaming"),
                                createdAt: CloudModelFreshness.parseTimestamp(r["created"] ?? r["created_at"]))
        }
    }

    static func carry(_ request: SurplusRequest, _ transport: SurplusTransport) async throws(SurplusStop) -> SurplusResponse {
        try await StreamHTTP.carry(request, transport) { sent, cancelled, detail in
            SurplusStop(cancelled ? .cancelled : .unreachable, sent: sent, detail)
        }
    }

    static func whole(_ response: SurplusResponse, maxBytes: Int = 1 << 20) async throws(SurplusStop) -> Data {
        try await StreamHTTP.whole(response, maxBytes: maxBytes) { kind, detail in
            switch kind { case .tooLarge: SurplusStop(.failed, sent: true, detail); case .cancelled: SurplusStop(.cancelled, sent: true, detail); case .broken: SurplusStop(.unreachable, sent: true, detail) }
        }
    }

    static func readStream(_ response: SurplusResponse, model: String, now: Date, partial: @Sendable (String) -> Void) async throws(SurplusStop) -> SurplusAnswer {
        struct Chunk: Decodable {
            struct Choice: Decodable { struct Delta: Decodable { let content: String? }; let delta: Delta?; let finish_reason: String? }
            struct Usage: Decodable { let prompt_tokens: Int?; let completion_tokens: Int? }
            struct Failure: Decodable { let code: String? }
            let choices: [Choice]?, usage: Usage?, buyer_cost_micro: UInt64?, list_cost_micro: UInt64?, error: Failure?
        }
        let decoder = JSONDecoder()
        var events = Events(), text = "", finish: String?, usage: Chunk.Usage?, buyerCost: UInt64?, listCost: UInt64?
        func makeAnswer(_ resolvedFinish: String) -> SurplusAnswer {
            SurplusAnswer(text: text, finish: resolvedFinish, promptTokens: usage?.prompt_tokens, answerTokens: usage?.completion_tokens,
                          receipt: SurplusTurnReceipt.from(headers: response.headers, modelRequested: model, inlineBuyerCostMicro: buyerCost, inlineListCostMicro: listCost, now: now))
        }
        do {
            for try await piece in response.body {
                let batch: [String]
                do { batch = try events.addChecked(piece) } catch { throw SurplusStop(.failed, sent: true, "stream line exceeded safety limit") }
                for event in batch {
                    if event == "[DONE]" {
                        guard !text.unicodeScalars.allSatisfy(\.properties.isWhitespace) else { throw SurplusStop(.failed, sent: true, "empty answer") }
                        return makeAnswer(finish ?? "stop")
                    }
                    guard let chunk = try? decoder.decode(Chunk.self, from: Data(event.utf8)) else { continue }
                    if let failure = chunk.error { throw SurplusStop(.failed, sent: true, "stream error \(failure.code ?? "unknown")") }
                    for choice in chunk.choices ?? [] {
                        if let c = choice.delta?.content, !c.isEmpty { text += c; partial(text) }
                        if let r = choice.finish_reason { finish = r }
                    }
                    if let u = chunk.usage { usage = u }; if let c = chunk.buyer_cost_micro { buyerCost = c }; if let l = chunk.list_cost_micro { listCost = l }
                }
            }
        } catch let stop as SurplusStop { throw stop } catch {
            throw Task.isCancelled ? SurplusStop(.cancelled, sent: true, "cancelled while reading") : SurplusStop(.unreachable, sent: true, "the stream broke off")
        }
        if !text.unicodeScalars.allSatisfy(\.properties.isWhitespace), let finish { return makeAnswer(finish) }
        throw SurplusStop(.failed, sent: true, "stream ended before completion")
    }
}
