import CryptoKit
import Foundation

/// One outbound message in the exact wire payload prepared for a cloud provider.
public struct CloudWireMessage: Codable, Identifiable, Sendable, Equatable {
    public let id: String
    public let role: String
    public let content: String

    public init(index: Int, role: String, content: String) {
        self.id = "\(index)-\(role)"
        self.role = role
        self.content = content
    }
}

/// One reversible placeholder mapping active in a cloud request.
/// Displayed one disclosure deeper in the request inspector (`[PERSON_1] → Morgan`).
public struct CloudRequestReplacement: Codable, Identifiable, Sendable, Equatable {
    public var id: String { alias }
    public let alias: String
    public let original: String
    public let kind: String

    public init(alias: String, original: String, kind: String) {
        self.alias = alias
        self.original = original
        self.kind = kind
    }

    /// Extracts only the aliases that actually appear in `messages`, ordered deterministically.
    public static func extract(
        from aliasMap: [String: String],
        in messages: [CloudWireMessage]
    ) -> [CloudRequestReplacement] {
        guard !aliasMap.isEmpty, !messages.isEmpty else { return [] }
        let combined = messages.map(\.content).joined(separator: "\n")
        return aliasMap.compactMap { alias, original in
            guard combined.contains(alias) else { return nil }
            let kind = Self.kindFromAlias(alias)
            return CloudRequestReplacement(alias: alias, original: original, kind: kind)
        }
        .sorted { $0.alias.localizedStandardCompare($1.alias) == .orderedAscending }
    }

    private static func kindFromAlias(_ alias: String) -> String {
        let trimmed = alias.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if let underscore = trimmed.lastIndex(of: "_") {
            return String(trimmed[..<underscore])
        }
        return trimmed
    }
}

/// Explicit summary of what conversation/project context is included in an outgoing cloud request.
public struct CloudIncludedContext: Codable, Sendable, Equatable {
    public let priorTurnCount: Int
    public let projectName: String?
    public let privateTermsCount: Int
    public let localContextExcludedNote: String

    public init(
        priorTurnCount: Int,
        projectName: String? = nil,
        privateTermsCount: Int = 0,
        localContextExcludedNote: String = "Local files, USER.md, MEMORY.md, and approved folders are not included."
    ) {
        self.priorTurnCount = priorTurnCount
        self.projectName = projectName
        self.privateTermsCount = privateTermsCount
        self.localContextExcludedNote = localContextExcludedNote
    }

    public var summary: String {
        if priorTurnCount == 0 {
            return "Current message only (no earlier turns included)."
        }
        let unit = priorTurnCount == 1 ? "earlier turn" : "earlier turns"
        return "Current message plus \(priorTurnCount) \(unit) from this chat."
    }
}

/// Normalized post-completion credit and compute usage attached to a
/// `SentCloudReceipt`. Keeps DIEM credits, USD/bundled credits, wallet
/// payments, estimates, and unknown/interrupted usage distinct.
public struct CloudUsageReceipt: Codable, Sendable, Equatable {
    public enum Status: String, Codable, Sendable, Equatable {
        case settled
        case estimated
        case unresolved
    }

    public let fundingKind: SpendFundingKind
    public let costSource: SpendCostSource
    public let status: Status
    /// Normalized compute usage value in micro-USD (`nil` when unknown).
    public let computeValueMicroUSD: UInt64?
    /// DIEM credits consumed in micro-units (`1 DIEM = 1_000_000`), when reported.
    public let diemCreditsMicroUSD: UInt64?
    /// USD-denominated credits consumed in micro-units (may include bundled credits), when reported.
    public let usdCreditsMicroUSD: UInt64?
    /// Actual ETH deducted from a zkAPI deposit in gwei, when observed.
    public let ethSpentGwei: UInt64?
    /// Human-readable payment method / rail label (e.g. `"Tempo USDC.e wallet (Boundless)"`,
    /// `"NEAR AI account (API key)"`, `"Ethereum ETH deposit (zkAPI)"`). Optional for
    /// backwards compatibility with earlier receipts.
    public let railLabel: String?
    public let note: String

    public init(
        fundingKind: SpendFundingKind,
        costSource: SpendCostSource,
        status: Status,
        computeValueMicroUSD: UInt64?,
        diemCreditsMicroUSD: UInt64? = nil,
        usdCreditsMicroUSD: UInt64? = nil,
        ethSpentGwei: UInt64? = nil,
        railLabel: String? = nil,
        note: String
    ) {
        self.fundingKind = fundingKind
        self.costSource = costSource
        self.status = status
        self.computeValueMicroUSD = computeValueMicroUSD
        self.diemCreditsMicroUSD = diemCreditsMicroUSD
        self.usdCreditsMicroUSD = usdCreditsMicroUSD
        self.ethSpentGwei = ethSpentGwei
        self.railLabel = railLabel
        self.note = note
    }

    private static func estimatedMicroUSD(
        promptTokens: Int?,
        answerTokens: Int?,
        inputPerMillionUSD: Decimal?,
        outputPerMillionUSD: Decimal?
    ) -> UInt64? {
        guard let promptTokens, let answerTokens, promptTokens > 0 || answerTokens > 0,
            let inRate = inputPerMillionUSD, let outRate = outputPerMillionUSD,
            inRate >= 0, outRate >= 0
        else { return nil }
        let inputUSD = (Decimal(promptTokens) * inRate) / Decimal(1_000_000)
        let outputUSD = (Decimal(answerTokens) * outRate) / Decimal(1_000_000)
        return max(UInt64(1), UnifiedBalanceSummary.microUSD(fromDecimal: inputUSD + outputUSD))
    }

    /// Normalizes a completed Venice turn from provider-reported `VeniceCost` or,
    /// when Venice omits `cost` (e.g. earned-credit completions), from token counts
    /// and model pricing. Missing cost never turns into a fabricated zero.
    public static func forVeniceCompletion(
        pays: VeniceChat.Pays,
        usageCost: VeniceCost?,
        promptTokens: Int?,
        answerTokens: Int?,
        inputPerMillionUSD: Decimal? = nil,
        outputPerMillionUSD: Decimal? = nil
    ) -> CloudUsageReceipt {
        let fundingKind: SpendFundingKind = pays == .key ? .accountCredit : .walletPayment
        let rail = pays == .key ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)"
        if let usageCost, usageCost.hasReportedComponent {
            let computeMicro = usageCost.totalComputeMicroUSD ?? 0
            let diemMicro = usageCost.diemMicroUnits
            let usdMicro = usageCost.usdMicroUnits
            let note: String = switch pays {
            case .key:
                "\(usageCost.formattedSummary) from your Venice account."
            case .wallet:
                "\(usageCost.formattedSummary) from your Venice x402 credit balance."
            }
            return CloudUsageReceipt(
                fundingKind: fundingKind,
                costSource: .reported,
                status: .settled,
                computeValueMicroUSD: computeMicro,
                diemCreditsMicroUSD: diemMicro,
                usdCreditsMicroUSD: usdMicro,
                railLabel: rail,
                note: note)
        }
        if let estMicro = estimatedMicroUSD(
            promptTokens: promptTokens,
            answerTokens: answerTokens,
            inputPerMillionUSD: inputPerMillionUSD,
            outputPerMillionUSD: outputPerMillionUSD)
        {
            let routeNote = pays == .key ? "Venice account" : "Venice x402 credit"
            return CloudUsageReceipt(
                fundingKind: fundingKind,
                costSource: .estimated,
                status: .estimated,
                computeValueMicroUSD: estMicro,
                railLabel: rail,
                note: "Estimated \(ArcUSDC(microUnits: estMicro).formattedUSD) compute value from token counts (Venice omitted cost; \(routeNote)).")
        }
        return CloudUsageReceipt(
            fundingKind: fundingKind,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: rail,
            note: "Venice did not return request cost; exact credit consumption is unknown.")
    }

    /// Explicit unresolved usage state when a Venice request may have reached
    /// the provider before stopping or failing mid-stream.
    public static func unresolvedVenice(pays: VeniceChat.Pays, reason: String? = nil) -> CloudUsageReceipt {
        let detail = reason.map { "Interrupted before completion (\($0)) — exact credit consumption is unknown." }
            ?? "Interrupted before completion — exact credit consumption is unknown."
        return CloudUsageReceipt(
            fundingKind: pays == .key ? .accountCredit : .walletPayment,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: pays == .key ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)",
            note: detail)
    }

    /// Normalizes a completed Boundless (Tempo USDC.e MPP) turn using the exact
    /// Tempo payment-channel voucher delta when available, falling back to token
    /// estimation, or explicit unknown when neither is available.
    public static func forBoundlessCompletion(
        voucherDeltaMicroUSD: UInt64?,
        promptTokens: Int?,
        answerTokens: Int?,
        inputPerMillionUSD: Decimal? = nil,
        outputPerMillionUSD: Decimal? = nil
    ) -> CloudUsageReceipt {
        let rail = "Tempo USDC.e wallet (Boundless)"
        if let delta = voucherDeltaMicroUSD, delta > 0 {
            return CloudUsageReceipt(
                fundingKind: .walletPayment,
                costSource: .reported,
                status: .settled,
                computeValueMicroUSD: delta,
                railLabel: rail,
                note: "\(ArcUSDC(microUnits: delta).formattedUSD) USDC.e signed on your Tempo payment channel.")
        }
        if let estMicro = estimatedMicroUSD(
            promptTokens: promptTokens,
            answerTokens: answerTokens,
            inputPerMillionUSD: inputPerMillionUSD,
            outputPerMillionUSD: outputPerMillionUSD)
        {
            return CloudUsageReceipt(
                fundingKind: .walletPayment,
                costSource: .estimated,
                status: .estimated,
                computeValueMicroUSD: estMicro,
                railLabel: rail,
                note: "Estimated \(ArcUSDC(microUnits: estMicro).formattedUSD) USDC.e from token counts on Tempo.")
        }
        return CloudUsageReceipt(
            fundingKind: .walletPayment,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: rail,
            note: "Boundless did not return voucher delta or token pricing; exact Tempo USDC.e spend is unknown.")
    }

    /// Explicit unresolved usage state when a Boundless request may have reached
    /// the provider or signed a voucher before stopping.
    public static func unresolvedBoundless(reason: String? = nil) -> CloudUsageReceipt {
        let detail = reason.map { "Interrupted before completion (\($0)) — exact Tempo USDC.e charge is unknown." }
            ?? "Interrupted before completion — exact Tempo USDC.e charge is unknown."
        return CloudUsageReceipt(
            fundingKind: .walletPayment,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: "Tempo USDC.e wallet (Boundless)",
            note: detail)
    }

    public static func unresolvedSurplus(reason: String? = nil) -> CloudUsageReceipt {
        let detail = reason.map { "Interrupted before completion (\($0)) — exact Surplus charge is unknown." }
            ?? "Interrupted before completion — exact Surplus charge is unknown."
        return CloudUsageReceipt(
            fundingKind: .walletPayment,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: "Surplus · Base USDC x402 / Key",
            note: detail)
    }

    /// Normalizes a completed NEAR AI Cloud (API key, Confidential TEE) turn from
    /// token counts and model pricing. Always marked `.accountCredit` (no wallet transfer).
    public static func forNearCompletion(
        promptTokens: Int?,
        answerTokens: Int?,
        inputPerMillionUSD: Decimal? = nil,
        outputPerMillionUSD: Decimal? = nil
    ) -> CloudUsageReceipt {
        let rail = "NEAR AI account (API key)"
        if let estMicro = estimatedMicroUSD(
            promptTokens: promptTokens,
            answerTokens: answerTokens,
            inputPerMillionUSD: inputPerMillionUSD,
            outputPerMillionUSD: outputPerMillionUSD)
        {
            return CloudUsageReceipt(
                fundingKind: .accountCredit,
                costSource: .estimated,
                status: .estimated,
                computeValueMicroUSD: estMicro,
                railLabel: rail,
                note: "Estimated \(ArcUSDC(microUnits: estMicro).formattedUSD) compute value from NEAR token counts (billed to your NEAR AI account; no wallet transfer).")
        }
        return CloudUsageReceipt(
            fundingKind: .accountCredit,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: rail,
            note: "NEAR did not return token counts or model pricing; exact account charge is unknown.")
    }

    /// Explicit unresolved usage state when a NEAR AI request may have reached
    /// the enclave before failing.
    public static func unresolvedNear(reason: String? = nil) -> CloudUsageReceipt {
        let detail = reason.map { "Interrupted before completion (\($0)) — exact NEAR AI account charge is unknown." }
            ?? "Interrupted before completion — exact NEAR AI account charge is unknown."
        return CloudUsageReceipt(
            fundingKind: .accountCredit,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: "NEAR AI account (API key)",
            note: detail)
    }

    /// Normalizes a completed Anon Inference (zkAPI Ethereum ETH deposit) turn from
    /// observed deposit ETH delta and/or token counts + model pricing. Never conflates
    /// ETH deposit deductions with on-chain USD stablecoin transfers.
    public static func forZkAPICompletion(
        ethDeltaGwei: UInt64? = nil,
        promptTokens: Int?,
        answerTokens: Int?,
        inputPerMillionUSD: Decimal? = nil,
        outputPerMillionUSD: Decimal? = nil
    ) -> CloudUsageReceipt {
        let rail = "Ethereum ETH deposit (zkAPI)"
        let estMicro = estimatedMicroUSD(
            promptTokens: promptTokens,
            answerTokens: answerTokens,
            inputPerMillionUSD: inputPerMillionUSD,
            outputPerMillionUSD: outputPerMillionUSD)
        if let ethDeltaGwei, ethDeltaGwei > 0 {
            let ethText = UnifiedBalanceSummary.formatETH(gwei: ethDeltaGwei)
            let estSuffix = estMicro.map { " (~\(ArcUSDC(microUnits: $0).formattedUSD) est. compute)" } ?? ""
            return CloudUsageReceipt(
                fundingKind: .walletPayment,
                costSource: .reported,
                status: .settled,
                computeValueMicroUSD: estMicro,
                ethSpentGwei: ethDeltaGwei,
                railLabel: rail,
                note: "\(ethText) deducted from your zkAPI ETH deposit\(estSuffix).")
        }
        if let estMicro {
            return CloudUsageReceipt(
                fundingKind: .walletPayment,
                costSource: .estimated,
                status: .estimated,
                computeValueMicroUSD: estMicro,
                railLabel: rail,
                note: "Estimated \(ArcUSDC(microUnits: estMicro).formattedUSD) compute value from token counts (settled in ETH from your zkAPI deposit).")
        }
        return CloudUsageReceipt(
            fundingKind: .walletPayment,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: rail,
            note: "Anon Inference did not return token counts or pricing; exact ETH settlement is unknown.")
    }

    /// Explicit unresolved usage state when a zkAPI request may have been charged
    /// before timing out, dropping, or failing.
    public static func unresolvedZkAPI(reason: String? = nil) -> CloudUsageReceipt {
        let detail = reason.map { "Interrupted before completion (\($0)) — exact zkAPI ETH charge is unknown." }
            ?? "Interrupted before completion — exact zkAPI ETH charge is unknown."
        return CloudUsageReceipt(
            fundingKind: .walletPayment,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: "Ethereum ETH deposit (zkAPI)",
            note: detail)
    }

    public var spendingSummaryMethod: String {
        if let railLabel, !railLabel.isEmpty {
            return railLabel
        }
        switch fundingKind {
        case .accountCredit:
            return "Venice account — DIEM / credits"
        case .walletPayment:
            return "Base USDC wallet (Venice x402)"
        }
    }

    public var fundingLabel: String {
        if let railLabel, !railLabel.isEmpty {
            return fundingKind == .accountCredit
                ? "\(railLabel) (no wallet transfer)"
                : railLabel
        }
        switch fundingKind {
        case .accountCredit:
            return "Venice account credits (no wallet transfer)"
        case .walletPayment:
            return "Wallet-funded x402 credit (Base USDC)"
        }
    }

    public var statusLabel: String {
        switch (status, costSource) {
        case (.settled, .reported):
            "Provider / channel reported"
        case (.estimated, _), (_, .estimated):
            "Estimated from tokens"
        case (.unresolved, _), (_, .unknown):
            "Unknown / unresolved"
        }
    }

    /// Compact turn-level label (e.g. `"0.25 DIEM"`, `"$0.0024"`, `"~$0.0012 est."`, `"Cost unknown"`).
    public var shortBadgeText: String {
        if status == .unresolved || costSource == .unknown {
            return "Cost unknown"
        }
        if let ethSpentGwei, ethSpentGwei > 0 {
            return UnifiedBalanceSummary.formatETH(gwei: ethSpentGwei)
        }
        if costSource == .estimated {
            if let compute = computeValueMicroUSD {
                return "~\(ArcUSDC(microUnits: compute).formattedUSD) est."
            }
            return "Estimated"
        }
        var parts: [String] = []
        if let diem = diemCreditsMicroUSD, diem > 0 {
            parts.append("\(SpendReceipt.formatDIEM(microUnits: diem)) DIEM")
        }
        if let usd = usdCreditsMicroUSD, usd > 0 {
            parts.append("\(ArcUSDC(microUnits: usd).formattedUSD) credit")
        }
        if !parts.isEmpty {
            return parts.joined(separator: " + ")
        }
        if let compute = computeValueMicroUSD {
            return ArcUSDC(microUnits: compute).formattedUSD
        }
        return "Cost unknown"
    }
}

/// Pre-send cost and available-capacity estimate shown inside **Review request**
/// before the user approves a cloud send. Always framed honestly as an estimate;
/// actual cost depends on reply length and provider billing.
public struct CloudCostEstimate: Codable, Sendable, Equatable {
    public let estimatedInputTokens: Int
    public let inputPerMillionUSD: Decimal?
    public let outputPerMillionUSD: Decimal?
    public let estimatedInputMicroUSD: UInt64?
    /// Estimated total request cost (input + 250 reply tokens) in micro-USD.
    public let estimatedReplyLowMicroUSD: UInt64?
    /// Estimated total request cost (input + 1,000 reply tokens) in micro-USD.
    public let estimatedReplyHighMicroUSD: UInt64?
    /// Optional provider protocol hold cap (e.g. zkAPI `oaRequestLimitMicroUsd`).
    public let protocolMaxHoldMicroUSD: UInt64?
    public let fundingKind: SpendFundingKind
    /// Optional live capacity/balance note (e.g. `"3.72 DIEM available · In 5 hours 15 min"`).
    public let availableCapacityNote: String?
    /// True when the capacity note represents an expired key, depleted balance, or expiry warning.
    public let isCapacityWarning: Bool

    public init(
        estimatedInputTokens: Int,
        inputPerMillionUSD: Decimal? = nil,
        outputPerMillionUSD: Decimal? = nil,
        estimatedInputMicroUSD: UInt64? = nil,
        estimatedReplyLowMicroUSD: UInt64? = nil,
        estimatedReplyHighMicroUSD: UInt64? = nil,
        protocolMaxHoldMicroUSD: UInt64? = nil,
        fundingKind: SpendFundingKind,
        availableCapacityNote: String? = nil,
        isCapacityWarning: Bool = false
    ) {
        self.estimatedInputTokens = estimatedInputTokens
        self.inputPerMillionUSD = inputPerMillionUSD
        self.outputPerMillionUSD = outputPerMillionUSD
        self.estimatedInputMicroUSD = estimatedInputMicroUSD
        self.estimatedReplyLowMicroUSD = estimatedReplyLowMicroUSD
        self.estimatedReplyHighMicroUSD = estimatedReplyHighMicroUSD
        self.protocolMaxHoldMicroUSD = protocolMaxHoldMicroUSD
        self.fundingKind = fundingKind
        self.availableCapacityNote = availableCapacityNote
        self.isCapacityWarning = isCapacityWarning
    }

    /// Deterministic local token approximation (~4 UTF-8 characters per token plus
    /// 4 framing tokens per message). Never makes a network call.
    public static func approximateTokenCount(for wireMessages: [CloudWireMessage]) -> Int {
        guard !wireMessages.isEmpty else { return 0 }
        var total = 0
        for msg in wireMessages {
            let chars = msg.content.count
            let contentTokens = chars == 0 ? 0 : max(1, (chars + 3) / 4)
            total += contentTokens + 4
        }
        return max(1, total)
    }

    /// Builds a pre-send estimate from outbound wire messages and model pricing.
    public static func estimate(
        wireMessages: [CloudWireMessage],
        inputPerMillionUSD: Decimal?,
        outputPerMillionUSD: Decimal?,
        protocolMaxHoldMicroUSD: UInt64? = nil,
        fundingKind: SpendFundingKind,
        availableCapacityNote: String? = nil,
        isCapacityWarning: Bool = false
    ) -> CloudCostEstimate {
        let inputTokens = approximateTokenCount(for: wireMessages)
        let inputMicro: UInt64?
        let lowMicro: UInt64?
        let highMicro: UInt64?
        if let inRate = inputPerMillionUSD, let outRate = outputPerMillionUSD, inRate >= 0, outRate >= 0 {
            let promptUSD = (Decimal(inputTokens) * inRate) / Decimal(1_000_000)
            let lowOutUSD = (Decimal(250) * outRate) / Decimal(1_000_000)
            let highOutUSD = (Decimal(1_000) * outRate) / Decimal(1_000_000)
            inputMicro = UnifiedBalanceSummary.microUSD(fromDecimal: promptUSD)
            lowMicro = max(UInt64(1), UnifiedBalanceSummary.microUSD(fromDecimal: promptUSD + lowOutUSD))
            highMicro = max(lowMicro ?? 1, UnifiedBalanceSummary.microUSD(fromDecimal: promptUSD + highOutUSD))
        } else {
            inputMicro = nil
            lowMicro = nil
            highMicro = nil
        }
        return CloudCostEstimate(
            estimatedInputTokens: inputTokens,
            inputPerMillionUSD: inputPerMillionUSD,
            outputPerMillionUSD: outputPerMillionUSD,
            estimatedInputMicroUSD: inputMicro,
            estimatedReplyLowMicroUSD: lowMicro,
            estimatedReplyHighMicroUSD: highMicro,
            protocolMaxHoldMicroUSD: protocolMaxHoldMicroUSD,
            fundingKind: fundingKind,
            availableCapacityNote: availableCapacityNote,
            isCapacityWarning: isCapacityWarning)
    }

    /// Formatted model pricing line (e.g. `"$0.25 in / $1.00 out per 1M tokens"`).
    public var formattedRate: String? {
        guard let inRate = inputPerMillionUSD, let outRate = outputPerMillionUSD else { return nil }
        let inText = inRate.formatted(.currency(code: "USD").precision(.fractionLength(2...4)))
        let outText = outRate.formatted(.currency(code: "USD").precision(.fractionLength(2...4)))
        return "\(inText) in / \(outText) out per 1M"
    }

    /// Formatted pre-send cost range for a typical 250–1,000 token reply.
    public var formattedEstimatedRange: String? {
        guard let low = estimatedReplyLowMicroUSD, let high = estimatedReplyHighMicroUSD else { return nil }
        let lowText = Self.formatMicroUSDCompact(low)
        let highText = Self.formatMicroUSDCompact(high)
        if lowText == highText {
            return "~\(lowText) (typical reply)"
        }
        return "~\(lowText) – \(highText) (250–1,000 reply tokens)"
    }

    /// Formatted protocol maximum hold ceiling (e.g. `"Up to $2.00 temporary hold"`).
    public var formattedProtocolMaxHold: String? {
        guard let cap = protocolMaxHoldMicroUSD, cap > 0 else { return nil }
        return "Up to \(ArcUSDC(microUnits: cap).formattedUSD) temporary hold"
    }

    public static func formatMicroUSDCompact(_ microUSD: UInt64) -> String {
        if microUSD < 100 {
            return "<$0.0001"
        }
        let decimal = Decimal(microUSD) / Decimal(1_000_000)
        if microUSD < 10_000 {
            return decimal.formatted(.currency(code: "USD").precision(.fractionLength(4)))
        }
        return decimal.formatted(.currency(code: "USD").precision(.fractionLength(2...4)))
    }
}

/// Payment / spending information for an outgoing cloud request.
public struct CloudSpendingSummary: Codable, Sendable, Equatable {
    public let method: String
    public let detail: String

    public init(method: String, detail: String) {
        self.method = method
        self.detail = detail
    }
}

/// The exact outbound cloud request prepared for review and dispatch.
///
/// The same `PreparedCloudRequest` is shown in **Review cloud request** and checked by
/// `fingerprint` before dispatch so changes to text, model, destination, or included context
/// invalidate the review instead of sending a different payload than the user inspected.
public struct PreparedCloudRequest: Identifiable, Sendable, Equatable {
    public let id: UUID
    public let fingerprint: String
    public let conversationID: UUID
    public let turnID: UUID
    public let providerName: String
    public let modelName: String
    public let destination: String
    public let transport: String
    public let outgoingText: String
    public let wireMessages: [CloudWireMessage]
    public let replacements: [CloudRequestReplacement]
    public let replacementCount: Int
    public let includedContext: CloudIncludedContext
    public var spending: CloudSpendingSummary
    /// Optional pre-send cost & capacity estimate shown inside **Review request**.
    /// Excluded from `fingerprint` so background balance ticks never invalidate an approved review.
    public var costEstimate: CloudCostEstimate?
    public let rewrittenLocally: Bool
    public let restoresInReply: Bool
    public let degradedNotice: String?
    public let preparedAt: Date

    public init(
        id: UUID = UUID(),
        conversationID: UUID,
        turnID: UUID,
        providerName: String,
        modelName: String,
        destination: String,
        transport: String,
        outgoingText: String,
        wireMessages: [CloudWireMessage],
        replacements: [CloudRequestReplacement],
        replacementCount: Int,
        includedContext: CloudIncludedContext,
        spending: CloudSpendingSummary,
        costEstimate: CloudCostEstimate? = nil,
        rewrittenLocally: Bool,
        restoresInReply: Bool,
        degradedNotice: String? = nil,
        preparedAt: Date = .now
    ) {
        self.id = id
        self.conversationID = conversationID
        self.turnID = turnID
        self.providerName = providerName
        self.modelName = modelName
        self.destination = destination
        self.transport = transport
        self.outgoingText = outgoingText
        self.wireMessages = wireMessages
        self.replacements = replacements
        self.replacementCount = replacementCount
        self.includedContext = includedContext
        self.spending = spending
        self.costEstimate = costEstimate
        self.rewrittenLocally = rewrittenLocally
        self.restoresInReply = restoresInReply
        self.degradedNotice = degradedNotice
        self.preparedAt = preparedAt
        self.fingerprint = Self.computeFingerprint(
            conversationID: conversationID,
            turnID: turnID,
            destination: destination,
            transport: transport,
            wireMessages: wireMessages,
            rewrittenLocally: rewrittenLocally,
            restoresInReply: restoresInReply,
            degradedNotice: degradedNotice)
    }

    public static func computeFingerprint(
        conversationID: UUID,
        turnID: UUID,
        destination: String,
        transport: String,
        wireMessages: [CloudWireMessage],
        rewrittenLocally: Bool,
        restoresInReply: Bool,
        degradedNotice: String?
    ) -> String {
        var hasher = SHA256()
        func feed(_ s: String) {
            hasher.update(data: Data(s.utf8))
            hasher.update(data: Data([0]))
        }
        feed(conversationID.uuidString)
        feed(turnID.uuidString)
        feed(destination)
        feed(transport)
        feed(rewrittenLocally ? "rewritten" : "raw")
        feed(restoresInReply ? "restore" : "norestore")
        feed(degradedNotice ?? "")
        for msg in wireMessages {
            feed(msg.role)
            feed(msg.content)
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

/// Immutable post-dispatch receipt captured from the exact `PreparedCloudRequest` that went out.
/// Never reconstructed from the mutable conversation after the fact.
public struct SentCloudReceipt: Codable, Identifiable, Sendable, Equatable {
    public var id: UUID { turnID }
    public let conversationID: UUID
    public let turnID: UUID
    public let providerName: String
    public let modelName: String
    public let destination: String
    public let transport: String
    public let outgoingText: String
    public let wireMessages: [CloudWireMessage]
    public let replacements: [CloudRequestReplacement]
    public let replacementCount: Int
    public let includedContext: CloudIncludedContext
    public var spending: CloudSpendingSummary
    public let rewrittenLocally: Bool
    public let degradedNotice: String?
    public let sentAt: Date
    /// Number of placeholder tokens actually restored locally in the displayed reply.
    public var restoredPlaceholderCount: Int
    /// Cryptographic NEAR response signature outcome attached once the reply is verified.
    public var nearSignature: NearResponseSignature?
    /// Normalized credit/usage consumption attached once a reply finishes or stops mid-stream.
    public var usage: CloudUsageReceipt?
    /// Route, privacy-level, cost/savings, and x402 settlement metadata returned by Surplus Intelligence.
    public var surplusReceipt: SurplusTurnReceipt?

    public init(
        from prepared: PreparedCloudRequest,
        sentAt: Date = .now,
        restoredPlaceholderCount: Int = 0,
        nearSignature: NearResponseSignature? = nil,
        usage: CloudUsageReceipt? = nil,
        surplusReceipt: SurplusTurnReceipt? = nil
    ) {
        self.conversationID = prepared.conversationID
        self.turnID = prepared.turnID
        self.providerName = prepared.providerName
        self.modelName = prepared.modelName
        self.destination = prepared.destination
        self.transport = prepared.transport
        self.outgoingText = prepared.outgoingText
        self.wireMessages = prepared.wireMessages
        self.replacements = prepared.replacements
        self.replacementCount = prepared.replacementCount
        self.includedContext = prepared.includedContext
        self.spending = prepared.spending
        self.rewrittenLocally = prepared.rewrittenLocally
        self.degradedNotice = prepared.degradedNotice
        self.sentAt = sentAt
        self.restoredPlaceholderCount = restoredPlaceholderCount
        self.nearSignature = nearSignature
        self.usage = usage
        self.surplusReceipt = surplusReceipt
    }
}

/// Shared copy and helper utilities for cloud request inspection and receipts.
public enum CloudRequestInspector {
    public static let explanation =
        "Cloak replaces selected or detected details before sending, then restores recognized placeholders in the reply you see."

    public static func replacementSummary(count: Int) -> String {
        if count == 0 {
            return "No personal details replaced"
        }
        return count == 1 ? "1 detail replaced" : "\(count) details replaced"
    }

    public static func replacementPillLabel(count: Int) -> String {
        count == 1 ? "1 detail replaced · View" : "\(count) details replaced · View"
    }

    public static func secretBlockedMessage(kinds: [String]) -> String {
        let cleaned = kinds.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        guard let first = cleaned.first else {
            return "Possible credential detected. Nothing sent."
        }
        if cleaned.count == 1 {
            return "Possible \(first) detected. Nothing sent."
        }
        return "Possible \(cleaned.joined(separator: ", ")) detected. Nothing sent."
    }

    /// Builds an explicit, isolated cloud continuation draft from a local turn.
    /// Never copies local attachments, `USER.md`, `MEMORY.md`, approved folders,
    /// or prior local turns — only the chosen question (plus an optional
    /// user-selected local answer excerpt).
    public static func buildLinkedContinuation(
        question: String,
        localAnswerExcerpt: String? = nil,
        sourceConversation: Conversation,
        sourceTurn: Turn
    ) -> (conversation: Conversation, draft: String, includedContext: CloudIncludedContext) {
        let trimmedQuestion = question.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedExcerpt = localAnswerExcerpt?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let draft: String
        if trimmedExcerpt.isEmpty {
            draft = trimmedQuestion
        } else {
            draft = """
            \(trimmedQuestion)

            For comparison, here is an earlier draft answer I want you to improve or check:
            \(trimmedExcerpt)
            """
        }
        let hadAttachments = !(sourceTurn.attachments ?? []).isEmpty
        let hadPriorTurns = sourceConversation.turns.count > 1
        var omitted: [String] = []
        if hadAttachments { omitted.append("local attachments") }
        if hadPriorTurns { omitted.append("earlier local turns") }
        omitted.append("USER.md, MEMORY.md, and approved folders")
        let note = "Continued from local chat “\(sourceConversation.title)”. Not copied: \(omitted.joined(separator: ", "))."
        let linked = Conversation(
            continuedFromLocalID: sourceConversation.id,
            continuedFromTitle: sourceConversation.title)
        let context = CloudIncludedContext(
            priorTurnCount: 0,
            projectName: nil,
            privateTermsCount: 0,
            localContextExcludedNote: note)
        return (linked, draft, context)
    }

    /// Builds ordered `CloudWireMessage` items from a masked wire `Conversation` up through `targetTurn`.
    public static func wireMessages(from wire: Conversation, targetTurn: UUID) -> [CloudWireMessage] {
        guard let targetIndex = wire.turns.firstIndex(where: { $0.id == targetTurn }) else { return [] }
        var out: [CloudWireMessage] = []
        var idx = 0
        for i in 0..<targetIndex {
            let turn = wire.turns[i]
            guard let answer = turn.answer else { continue }
            out.append(CloudWireMessage(index: idx, role: "user", content: turn.sent))
            idx += 1
            out.append(CloudWireMessage(index: idx, role: "assistant", content: answer))
            idx += 1
        }
        out.append(CloudWireMessage(index: idx, role: "user", content: wire.turns[targetIndex].sent))
        return out
    }
}
