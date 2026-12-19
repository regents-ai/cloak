import CryptoKit
import Foundation

public struct CloudWireMessage: Codable, Identifiable, Sendable, Equatable {
    public let id: String, role: String, content: String
    public init(index: Int, role: String, content: String) { self.id = "\(index)-\(role)"; self.role = role; self.content = content }
}

public struct CloudRequestReplacement: Codable, Identifiable, Sendable, Equatable {
    public var id: String { alias }
    public let alias: String, original: String, kind: String
    public init(alias: String, original: String, kind: String) { self.alias = alias; self.original = original; self.kind = kind }

    public static func extract(from aliasMap: [String: String], in messages: [CloudWireMessage]) -> [CloudRequestReplacement] {
        guard !aliasMap.isEmpty, !messages.isEmpty else { return [] }
        let combined = messages.map(\.content).joined(separator: "\n")
        return aliasMap.compactMap { alias, original in
            guard combined.contains(alias) else { return nil }
            let trimmed = alias.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
            return CloudRequestReplacement(alias: alias, original: original, kind: trimmed.lastIndex(of: "_").map { String(trimmed[..<$0]) } ?? trimmed)
        }.sorted { $0.alias.localizedStandardCompare($1.alias) == .orderedAscending }
    }
}

public struct CloudIncludedContext: Codable, Sendable, Equatable {
    public let priorTurnCount: Int, projectName: String?, privateTermsCount: Int, localContextExcludedNote: String
    public init(priorTurnCount: Int, projectName: String? = nil, privateTermsCount: Int = 0,
                localContextExcludedNote: String = "Local files, USER.md, MEMORY.md, and approved folders are not included.") {
        self.priorTurnCount = priorTurnCount; self.projectName = projectName; self.privateTermsCount = privateTermsCount; self.localContextExcludedNote = localContextExcludedNote
    }
    public var summary: String { priorTurnCount == 0 ? "Current message only (no earlier turns included)." : "Current message plus \(priorTurnCount.formatted()) \(priorTurnCount == 1 ? "earlier turn" : "earlier turns") from this chat." }
}

public struct CloudUsageReceipt: Codable, Sendable, Equatable {
    public enum Status: String, Codable, Sendable, Equatable { case settled, estimated, unresolved }
    public let fundingKind: SpendFundingKind, costSource: SpendCostSource, status: Status
    public let computeValueMicroUSD: UInt64?, diemCreditsMicroUSD: UInt64?, usdCreditsMicroUSD: UInt64?, ethSpentGwei: UInt64?, railLabel: String?, note: String
    public let promptTokens: Int?, completionTokens: Int?, cachedInputTokens: Int?, cacheWriteTokens: Int?, cachedIncludedInPrompt: Bool?

    public init(
        fundingKind: SpendFundingKind, costSource: SpendCostSource, status: Status, computeValueMicroUSD: UInt64?,
        diemCreditsMicroUSD: UInt64? = nil, usdCreditsMicroUSD: UInt64? = nil, ethSpentGwei: UInt64? = nil, railLabel: String? = nil, note: String,
        promptTokens: Int? = nil, completionTokens: Int? = nil, cachedInputTokens: Int? = nil, cacheWriteTokens: Int? = nil, cachedIncludedInPrompt: Bool? = nil
    ) {
        self.fundingKind = fundingKind; self.costSource = costSource; self.status = status; self.computeValueMicroUSD = computeValueMicroUSD
        self.diemCreditsMicroUSD = diemCreditsMicroUSD; self.usdCreditsMicroUSD = usdCreditsMicroUSD; self.ethSpentGwei = ethSpentGwei; self.railLabel = railLabel; self.note = note
        self.promptTokens = promptTokens; self.completionTokens = completionTokens; self.cachedInputTokens = cachedInputTokens; self.cacheWriteTokens = cacheWriteTokens; self.cachedIncludedInPrompt = cachedIncludedInPrompt
    }

    public func withTokens(prompt: Int?, completion: Int?, cachedInput: Int?, cacheWrite: Int?, cachedIncluded: Bool = true) -> CloudUsageReceipt {
        CloudUsageReceipt(
            fundingKind: fundingKind, costSource: costSource, status: status, computeValueMicroUSD: computeValueMicroUSD,
            diemCreditsMicroUSD: diemCreditsMicroUSD, usdCreditsMicroUSD: usdCreditsMicroUSD, ethSpentGwei: ethSpentGwei, railLabel: railLabel, note: note,
            promptTokens: prompt ?? promptTokens, completionTokens: completion ?? completionTokens,
            cachedInputTokens: cachedInput ?? cachedInputTokens, cacheWriteTokens: cacheWrite ?? cacheWriteTokens,
            cachedIncludedInPrompt: cachedIncluded
        )
    }

    public var cacheHitPercent: Int? {
        guard let cached = cachedInputTokens, cached > 0 else { return nil }
        let inc = cachedIncludedInPrompt ?? true
        let denom = inc ? max(promptTokens ?? 0, cached) : (promptTokens ?? 0) + cached + (cacheWriteTokens ?? 0)
        return denom > 0 ? min(100, (cached * 100) / denom) : nil
    }

    public var cacheSummaryText: String? {
        guard let cached = cachedInputTokens, cached > 0 else { return nil }
        let k = cached >= 1_000 ? String(format: "%.1fk", Double(cached) / 1000.0) : "\(cached)"
        return cacheHitPercent.map { "Cache hit \($0)% (\(k) tok)" } ?? "\(k) cached tok"
    }

    private static func estimatedMicroUSD(promptTokens: Int?, answerTokens: Int?, inputPerMillionUSD: Decimal?, outputPerMillionUSD: Decimal?) -> UInt64? {
        guard let p = promptTokens, let a = answerTokens, p > 0 || a > 0, let inR = inputPerMillionUSD, let outR = outputPerMillionUSD, inR >= 0, outR >= 0 else { return nil }
        return max(UInt64(1), UnifiedBalanceSummary.microUSD(fromDecimal: (Decimal(p) * inR + Decimal(a) * outR) / Decimal(1_000_000)))
    }

    private static func unresolved(fundingKind: SpendFundingKind, rail: String, subject: String, reason: String?) -> CloudUsageReceipt {
        let note = reason.map { "Interrupted before completion (\($0)) — exact \(subject) is unknown." } ?? "Interrupted before completion — exact \(subject) is unknown."
        return CloudUsageReceipt(fundingKind: fundingKind, costSource: .unknown, status: .unresolved, computeValueMicroUSD: nil, railLabel: rail, note: note)
    }

    public static func forVeniceCompletion(pays: VeniceChat.Pays, usageCost: VeniceCost?, promptTokens: Int?, answerTokens: Int?, inputPerMillionUSD: Decimal? = nil, outputPerMillionUSD: Decimal? = nil) -> CloudUsageReceipt {
        let fk: SpendFundingKind = pays == .key ? .accountCredit : .walletPayment, rail = pays == .key ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)"
        if let u = usageCost, u.hasReportedComponent {
            return CloudUsageReceipt(fundingKind: fk, costSource: .reported, status: .settled, computeValueMicroUSD: u.totalComputeMicroUSD ?? 0,
                                     diemCreditsMicroUSD: u.diemMicroUnits, usdCreditsMicroUSD: u.usdMicroUnits, railLabel: rail,
                                     note: "\(u.formattedSummary) from \(pays == .key ? "your Venice account." : "your Venice x402 credit balance.")")
        }
        if let est = estimatedMicroUSD(promptTokens: promptTokens, answerTokens: answerTokens, inputPerMillionUSD: inputPerMillionUSD, outputPerMillionUSD: outputPerMillionUSD) {
            return CloudUsageReceipt(fundingKind: fk, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: rail,
                                     note: "Estimated \(ArcUSDC(microUnits: est).formattedUSD) compute value from token counts (Venice omitted cost; \(pays == .key ? "Venice account" : "Venice x402 credit")).")
        }
        return CloudUsageReceipt(fundingKind: fk, costSource: .unknown, status: .unresolved, computeValueMicroUSD: nil, railLabel: rail, note: "Venice did not return request cost; exact credit consumption is unknown.")
    }

    public static func unresolvedVenice(pays: VeniceChat.Pays, reason: String? = nil) -> CloudUsageReceipt {
        unresolved(fundingKind: pays == .key ? .accountCredit : .walletPayment, rail: pays == .key ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)", subject: "credit consumption", reason: reason)
    }

    public static func forBoundlessCompletion(voucherDeltaMicroUSD: UInt64?, promptTokens: Int?, answerTokens: Int?, inputPerMillionUSD: Decimal? = nil, outputPerMillionUSD: Decimal? = nil) -> CloudUsageReceipt {
        let rail = "Tempo USDC.e wallet (Boundless)"
        if let d = voucherDeltaMicroUSD, d > 0 { return CloudUsageReceipt(fundingKind: .walletPayment, costSource: .reported, status: .settled, computeValueMicroUSD: d, railLabel: rail, note: "\(ArcUSDC(microUnits: d).formattedUSD) USDC.e signed on your Tempo payment channel.") }
        if let est = estimatedMicroUSD(promptTokens: promptTokens, answerTokens: answerTokens, inputPerMillionUSD: inputPerMillionUSD, outputPerMillionUSD: outputPerMillionUSD) {
            return CloudUsageReceipt(fundingKind: .walletPayment, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: rail, note: "Estimated \(ArcUSDC(microUnits: est).formattedUSD) USDC.e from token counts on Tempo.")
        }
        return CloudUsageReceipt(fundingKind: .walletPayment, costSource: .unknown, status: .unresolved, computeValueMicroUSD: nil, railLabel: rail, note: "Boundless did not return voucher delta or token pricing; exact Tempo USDC.e spend is unknown.")
    }

    public static func unresolvedBoundless(reason: String? = nil) -> CloudUsageReceipt { unresolved(fundingKind: .walletPayment, rail: "Tempo USDC.e wallet (Boundless)", subject: "Tempo USDC.e charge", reason: reason) }
    public static func forSurplusCompletion(pays: SurplusChat.Pays, buyerCostMicro: UInt64?, promptTokens: Int?, answerTokens: Int?, inputPerMillionUSD: Decimal? = nil, outputPerMillionUSD: Decimal? = nil) -> CloudUsageReceipt {
        let fk: SpendFundingKind = pays == .key ? .accountCredit : .walletPayment, rail = pays == .key ? "Surplus API key" : "Base USDC wallet (Surplus x402)"
        if let cost = buyerCostMicro { return CloudUsageReceipt(fundingKind: fk, costSource: .reported, status: .settled, computeValueMicroUSD: cost, usdCreditsMicroUSD: pays == .key ? cost : nil, railLabel: rail, note: "\(ArcUSDC(microUnits: cost).formattedUSD) via Surplus (\(pays == .key ? "Surplus account" : "Base USDC x402")).") }
        if let est = estimatedMicroUSD(promptTokens: promptTokens, answerTokens: answerTokens, inputPerMillionUSD: inputPerMillionUSD, outputPerMillionUSD: outputPerMillionUSD) { return CloudUsageReceipt(fundingKind: fk, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: rail, note: "Estimated \(ArcUSDC(microUnits: est).formattedUSD) compute value from token counts (Surplus omitted cost).") }
        return CloudUsageReceipt(fundingKind: fk, costSource: .unknown, status: .unresolved, computeValueMicroUSD: nil, railLabel: rail, note: "Surplus did not return request cost; exact spend is unknown.")
    }
    public static func unresolvedSurplus(pays: SurplusChat.Pays = .wallet, reason: String? = nil) -> CloudUsageReceipt { unresolved(fundingKind: pays == .key ? .accountCredit : .walletPayment, rail: pays == .key ? "Surplus API key" : "Base USDC wallet (Surplus x402)", subject: "Surplus charge", reason: reason) }

    public static func forNearCompletion(promptTokens: Int?, answerTokens: Int?, inputPerMillionUSD: Decimal? = nil, outputPerMillionUSD: Decimal? = nil) -> CloudUsageReceipt {
        let rail = "NEAR AI account (API key)"
        if let est = estimatedMicroUSD(promptTokens: promptTokens, answerTokens: answerTokens, inputPerMillionUSD: inputPerMillionUSD, outputPerMillionUSD: outputPerMillionUSD) {
            return CloudUsageReceipt(fundingKind: .accountCredit, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: rail, note: "Estimated \(ArcUSDC(microUnits: est).formattedUSD) compute value from NEAR token counts (billed to your NEAR AI account; no wallet transfer).")
        }
        return CloudUsageReceipt(fundingKind: .accountCredit, costSource: .unknown, status: .unresolved, computeValueMicroUSD: nil, railLabel: rail, note: "NEAR did not return token counts or model pricing; exact account charge is unknown.")
    }

    public static func unresolvedNear(reason: String? = nil) -> CloudUsageReceipt { unresolved(fundingKind: .accountCredit, rail: "NEAR AI account (API key)", subject: "NEAR AI account charge", reason: reason) }

    public static func forZkAPICompletion(ethDeltaGwei: UInt64? = nil, promptTokens: Int?, answerTokens: Int?, inputPerMillionUSD: Decimal? = nil, outputPerMillionUSD: Decimal? = nil) -> CloudUsageReceipt {
        let rail = "Ethereum ETH deposit (zkAPI)", est = estimatedMicroUSD(promptTokens: promptTokens, answerTokens: answerTokens, inputPerMillionUSD: inputPerMillionUSD, outputPerMillionUSD: outputPerMillionUSD)
        if let gwei = ethDeltaGwei, gwei > 0 {
            return CloudUsageReceipt(fundingKind: .walletPayment, costSource: .reported, status: .settled, computeValueMicroUSD: est, ethSpentGwei: gwei, railLabel: rail,
                                     note: "\(UnifiedBalanceSummary.formatETH(gwei: gwei)) deducted from your zkAPI ETH deposit\(est.map { " (~\(ArcUSDC(microUnits: $0).formattedUSD) est. compute)" } ?? "").")
        }
        if let est { return CloudUsageReceipt(fundingKind: .walletPayment, costSource: .estimated, status: .estimated, computeValueMicroUSD: est, railLabel: rail, note: "Estimated \(ArcUSDC(microUnits: est).formattedUSD) compute value from token counts (settled in ETH from your zkAPI deposit).") }
        return CloudUsageReceipt(fundingKind: .walletPayment, costSource: .unknown, status: .unresolved, computeValueMicroUSD: nil, railLabel: rail, note: "Anon Inference did not return token counts or pricing; exact ETH settlement is unknown.")
    }

    public static func unresolvedZkAPI(reason: String? = nil) -> CloudUsageReceipt { unresolved(fundingKind: .walletPayment, rail: "Ethereum ETH deposit (zkAPI)", subject: "zkAPI ETH charge", reason: reason) }
    public static func forProviderCompletion(
        rail: String,
        fundingKind: SpendFundingKind = .accountCredit,
        promptTokens: Int?,
        answerTokens: Int?,
        cachedInputTokens: Int? = nil,
        inputPerMillionUSD: Decimal? = nil,
        outputPerMillionUSD: Decimal? = nil
    ) -> CloudUsageReceipt {
        if let est = estimatedMicroUSD(
            promptTokens: promptTokens,
            answerTokens: answerTokens,
            inputPerMillionUSD: inputPerMillionUSD,
            outputPerMillionUSD: outputPerMillionUSD
        ) {
            return CloudUsageReceipt(
                fundingKind: fundingKind,
                costSource: .estimated,
                status: .estimated,
                computeValueMicroUSD: est,
                railLabel: rail,
                note: "Estimated \(ArcUSDC(microUnits: est).formattedUSD) compute value from token counts (\(rail)).",
                promptTokens: promptTokens,
                completionTokens: answerTokens,
                cachedInputTokens: cachedInputTokens
            )
        }
        let tokNote = (promptTokens != nil || answerTokens != nil)
            ? " (\(promptTokens ?? 0) in / \(answerTokens ?? 0) out tokens)"
            : ""
        return CloudUsageReceipt(
            fundingKind: fundingKind,
            costSource: .unknown,
            status: .unresolved,
            computeValueMicroUSD: nil,
            railLabel: rail,
            note: "\(rail) did not report request cost\(tokNote).",
            promptTokens: promptTokens,
            completionTokens: answerTokens,
            cachedInputTokens: cachedInputTokens
        )
    }
    public static func unresolvedProvider(
        rail: String,
        fundingKind: SpendFundingKind = .accountCredit,
        reason: String? = nil
    ) -> CloudUsageReceipt {
        unresolved(fundingKind: fundingKind, rail: rail, subject: "provider charge", reason: reason)
    }

    public var spendingSummaryMethod: String { railLabel.flatMap { $0.isEmpty ? nil : $0 } ?? (fundingKind == .accountCredit ? "Venice account — DIEM / credits" : "Base USDC wallet (Venice x402)") }
    public var fundingLabel: String {
        if let railLabel, !railLabel.isEmpty { return fundingKind == .accountCredit ? "\(railLabel) (no wallet transfer)" : railLabel }
        return fundingKind == .accountCredit ? "Venice account credits (no wallet transfer)" : "Wallet-funded x402 credit (Base USDC)"
    }
    public var statusLabel: String {
        switch (status, costSource) { case (.settled, .reported): "Provider / channel reported"; case (.estimated, _), (_, .estimated): "Estimated from tokens"; case (.unresolved, _), (_, .unknown): "Unknown / unresolved" }
    }
    public var shortBadgeText: String {
        if status == .unresolved || costSource == .unknown { return "Cost unknown" }
        if let gwei = ethSpentGwei, gwei > 0 { return UnifiedBalanceSummary.formatETH(gwei: gwei) }
        if costSource == .estimated { return computeValueMicroUSD.map { "~\(ArcUSDC(microUnits: $0).formattedUSD) est." } ?? "Estimated" }
        let parts = [diemCreditsMicroUSD.flatMap { $0 > 0 ? "\(SpendReceipt.formatDIEM(microUnits: $0)) DIEM" : nil },
                     usdCreditsMicroUSD.flatMap { $0 > 0 ? "\(ArcUSDC(microUnits: $0).formattedUSD) credit" : nil }].compactMap { $0 }
        return !parts.isEmpty ? parts.joined(separator: " + ") : (computeValueMicroUSD.map { ArcUSDC(microUnits: $0).formattedUSD } ?? "Cost unknown")
    }
}

public struct CloudCostEstimate: Codable, Sendable, Equatable {
    public let estimatedInputTokens: Int, inputPerMillionUSD: Decimal?, outputPerMillionUSD: Decimal?
    public let estimatedInputMicroUSD: UInt64?, estimatedReplyLowMicroUSD: UInt64?, estimatedReplyHighMicroUSD: UInt64?
    public let protocolMaxHoldMicroUSD: UInt64?, fundingKind: SpendFundingKind, availableCapacityNote: String?, isCapacityWarning: Bool

    public static func approximateTokenCount(for wireMessages: [CloudWireMessage]) -> Int {
        wireMessages.isEmpty ? 0 : max(1, wireMessages.reduce(0) { $0 + ($1.content.isEmpty ? 0 : max(1, ($1.content.count + 3) / 4)) + 4 })
    }

    public static func estimate(wireMessages: [CloudWireMessage], inputPerMillionUSD: Decimal?, outputPerMillionUSD: Decimal?, protocolMaxHoldMicroUSD: UInt64? = nil, fundingKind: SpendFundingKind, availableCapacityNote: String? = nil, isCapacityWarning: Bool = false) -> CloudCostEstimate {
        let inputTokens = approximateTokenCount(for: wireMessages); var inM: UInt64?, lowM: UInt64?, highM: UInt64?
        if let inR = inputPerMillionUSD, let outR = outputPerMillionUSD, inR >= 0, outR >= 0 {
            let promptUSD = (Decimal(inputTokens) * inR) / Decimal(1_000_000)
            inM = UnifiedBalanceSummary.microUSD(fromDecimal: promptUSD)
            lowM = max(UInt64(1), UnifiedBalanceSummary.microUSD(fromDecimal: promptUSD + (Decimal(250) * outR) / Decimal(1_000_000)))
            highM = max(lowM ?? 1, UnifiedBalanceSummary.microUSD(fromDecimal: promptUSD + (Decimal(1_000) * outR) / Decimal(1_000_000)))
        }
        return CloudCostEstimate(estimatedInputTokens: inputTokens, inputPerMillionUSD: inputPerMillionUSD, outputPerMillionUSD: outputPerMillionUSD,
                                 estimatedInputMicroUSD: inM, estimatedReplyLowMicroUSD: lowM, estimatedReplyHighMicroUSD: highM,
                                 protocolMaxHoldMicroUSD: protocolMaxHoldMicroUSD, fundingKind: fundingKind, availableCapacityNote: availableCapacityNote, isCapacityWarning: isCapacityWarning)
    }

    public var formattedRate: String? {
        inputPerMillionUSD.flatMap { i in outputPerMillionUSD.map { "\(i.formatted(.currency(code: "USD").precision(.fractionLength(2...4)))) in / \($0.formatted(.currency(code: "USD").precision(.fractionLength(2...4)))) out per 1M" } }
    }
    public var formattedEstimatedRange: String? {
        guard let l = estimatedReplyLowMicroUSD, let h = estimatedReplyHighMicroUSD else { return nil }
        let lt = Self.formatMicroUSDCompact(l), ht = Self.formatMicroUSDCompact(h)
        return lt == ht ? "~\(lt) (typical reply)" : "~\(lt) – \(ht) (250–1,000 reply tokens)"
    }
    public var formattedProtocolMaxHold: String? { protocolMaxHoldMicroUSD.flatMap { $0 > 0 ? "Up to \(ArcUSDC(microUnits: $0).formattedUSD) temporary hold" : nil } }
    public static func formatMicroUSDCompact(_ microUSD: UInt64) -> String {
        if microUSD < 100 { return "<$0.0001" }
        let d = Decimal(microUSD) / Decimal(1_000_000)
        return microUSD < 10_000 ? d.formatted(.currency(code: "USD").precision(.fractionLength(4))) : d.formatted(.currency(code: "USD").precision(.fractionLength(2...4)))
    }
}

public struct CloudSpendingSummary: Codable, Sendable, Equatable {
    public let method: String, detail: String
    public init(method: String, detail: String) { self.method = method; self.detail = detail }
}

public struct PreparedCloudRequest: Identifiable, Sendable, Equatable {
    public let id: UUID, fingerprint: String, conversationID: UUID, turnID: UUID, providerName: String, modelName: String, destination: String, transport: String, outgoingText: String
    public let wireMessages: [CloudWireMessage], replacements: [CloudRequestReplacement], replacementCount: Int, includedContext: CloudIncludedContext
    public var spending: CloudSpendingSummary, costEstimate: CloudCostEstimate?
    public let requiresQuote: Bool
    public let rewrittenLocally: Bool, restoresInReply: Bool, degradedNotice: String?, preparedAt: Date

    public init(
        id: UUID = UUID(), conversationID: UUID, turnID: UUID, providerName: String, modelName: String, destination: String, transport: String, outgoingText: String,
        wireMessages: [CloudWireMessage], replacements: [CloudRequestReplacement], replacementCount: Int, includedContext: CloudIncludedContext,
        spending: CloudSpendingSummary, costEstimate: CloudCostEstimate? = nil, rewrittenLocally: Bool, restoresInReply: Bool,
        degradedNotice: String? = nil, preparedAt: Date = .now,
        approvalFields: [String] = [], requiresQuote: Bool = false
    ) {
        self.requiresQuote = requiresQuote
        self.id = id; self.conversationID = conversationID; self.turnID = turnID; self.providerName = providerName; self.modelName = modelName
        self.destination = destination; self.transport = transport; self.outgoingText = outgoingText; self.wireMessages = wireMessages
        self.replacements = replacements; self.replacementCount = replacementCount; self.includedContext = includedContext; self.spending = spending
        self.costEstimate = costEstimate; self.rewrittenLocally = rewrittenLocally; self.restoresInReply = restoresInReply; self.degradedNotice = degradedNotice; self.preparedAt = preparedAt
        self.fingerprint = Self.computeFingerprint(conversationID: conversationID, turnID: turnID, destination: destination, transport: transport, wireMessages: wireMessages,
            rewrittenLocally: rewrittenLocally, restoresInReply: restoresInReply, degradedNotice: degradedNotice,
            approvalFields: [providerName, modelName, spending.method, spending.detail] + approvalFields
                + (requiresQuote ? ["quote"] : []))
    }

    public static func computeFingerprint(
        conversationID: UUID, turnID: UUID, destination: String, transport: String, wireMessages: [CloudWireMessage],
        rewrittenLocally: Bool, restoresInReply: Bool, degradedNotice: String?, approvalFields: [String] = []
    ) -> String {
        var h = SHA256()
        func feed(_ value: String) {
            h.update(data: Data("\(value.utf8.count):".utf8))
            h.update(data: Data(value.utf8))
        }
        feed(String(approvalFields.count))
        for field in approvalFields { feed(field) }
        for s in [conversationID.uuidString, turnID.uuidString, destination, transport, rewrittenLocally ? "rewritten" : "raw", restoresInReply ? "restore" : "norestore", degradedNotice ?? ""] { feed(s) }
        for m in wireMessages { feed(m.role); feed(m.content) }
        return h.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

public struct SentCloudReceipt: Codable, Identifiable, Sendable, Equatable {
    public var id: UUID { turnID }
    public let conversationID: UUID, turnID: UUID, providerName: String, modelName: String, destination: String, transport: String, outgoingText: String
    public let wireMessages: [CloudWireMessage], replacements: [CloudRequestReplacement], replacementCount: Int, includedContext: CloudIncludedContext
    public var spending: CloudSpendingSummary
    public let rewrittenLocally: Bool, degradedNotice: String?, sentAt: Date
    public var nearProof: NearProof?
    public var restoredPlaceholderCount: Int
    public var nearSignature: NearResponseSignature?
    public var usage: CloudUsageReceipt?
    public var surplusReceipt: SurplusTurnReceipt?
    public var phala: PhalaEvidence?
    public var providerEvidenceNote: String?

    public init(
        from prepared: PreparedCloudRequest, sentAt: Date = .now, restoredPlaceholderCount: Int = 0,
        nearSignature: NearResponseSignature? = nil, nearProof: NearProof? = nil, usage: CloudUsageReceipt? = nil,
        surplusReceipt: SurplusTurnReceipt? = nil, providerEvidenceNote: String? = nil
    ) {
        conversationID = prepared.conversationID
        turnID = prepared.turnID
        providerName = prepared.providerName
        modelName = prepared.modelName
        destination = prepared.destination
        transport = prepared.transport
        outgoingText = prepared.outgoingText
        wireMessages = prepared.wireMessages
        replacements = prepared.replacements
        replacementCount = prepared.replacementCount
        includedContext = prepared.includedContext
        spending = prepared.spending
        rewrittenLocally = prepared.rewrittenLocally
        degradedNotice = prepared.degradedNotice
        self.sentAt = sentAt
        self.restoredPlaceholderCount = restoredPlaceholderCount
        self.nearSignature = nearSignature
        self.nearProof = nearProof
        self.usage = usage
        self.surplusReceipt = surplusReceipt
        self.providerEvidenceNote = providerEvidenceNote
    }
}

public enum CloudRequestInspector {
    public static let explanation = "Cloak replaces selected or detected details before sending, then restores recognized placeholders in the reply you see."
    public static func replacementSummary(count: Int) -> String { count == 0 ? "No personal details replaced" : (count == 1 ? "1 detail replaced" : "\(count.formatted()) details replaced") }
    public static func replacementPillLabel(count: Int) -> String { count == 1 ? "1 detail replaced · View" : "\(count.formatted()) details replaced · View" }
    public static func secretBlockedMessage(kinds: [String]) -> String {
        let cleaned = kinds.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        guard let first = cleaned.first else { return "Possible credential detected. Nothing sent." }
        return cleaned.count == 1 ? "Possible \(first) detected. Nothing sent." : "Possible \(cleaned.joined(separator: ", ")) detected. Nothing sent."
    }

    public static func parseCompatEvidenceNote(from postprocessJSON: Data) -> String? {
        guard let root = try? JSONSerialization.jsonObject(with: postprocessJSON) as? [String: Any],
              let ev = root["evidenceStatus"] as? [String: Any],
              (ev["status"] as? String) == "proofReceivedUnverified" else { return nil }
        let kind = ((ev["kind"] as? String) ?? "proof").uppercased()
        let note = (ev["note"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return note.isEmpty
            ? "\(kind) proof received (not locally verified)."
            : "\(kind) proof received (not locally verified) — \(note)"
    }

    public static func buildLinkedContinuation(question: String, localAnswerExcerpt: String? = nil, sourceConversation: Conversation, sourceTurn: Turn) -> (conversation: Conversation, draft: String, includedContext: CloudIncludedContext) {
        let q = question.trimmingCharacters(in: .whitespacesAndNewlines), ex = localAnswerExcerpt?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let draft = ex.isEmpty ? q : "\(q)\n\nFor comparison, here is an earlier draft answer I want you to improve or check:\n\(ex)"
        let omitted = [!(sourceTurn.attachments ?? []).isEmpty ? "local attachments" : nil, sourceConversation.turns.count > 1 ? "earlier local turns" : nil, "USER.md, MEMORY.md, and approved folders"].compactMap { $0 }
        var linked = Conversation(continuedFromLocalID: sourceConversation.id, continuedFromTitle: sourceConversation.title)
        linked.continuedFromTurnID = sourceTurn.id
        linked.taskmarketTitle = sourceConversation.taskmarketTitle.map { $0.hasPrefix("Linked · ") ? $0 : "Linked · \($0)" }
        if sourceConversation.omitLocalContext == true { linked.omitLocalContext = true }
        return (linked, draft,
                CloudIncludedContext(priorTurnCount: 0, projectName: nil, privateTermsCount: 0, localContextExcludedNote: "Continued from local chat “\(sourceConversation.title)”. Not copied: \(omitted.joined(separator: ", "))."))
    }

    public static func wireMessages(from wire: Conversation, targetTurn: UUID) -> [CloudWireMessage] {
        guard let targetIndex = wire.turns.firstIndex(where: { $0.id == targetTurn }) else { return [] }
        var out: [CloudWireMessage] = [], idx = 0
        for turn in wire.turns[..<targetIndex] {
            guard let answer = turn.answer else { continue }
            out.append(CloudWireMessage(index: idx, role: "user", content: turn.sent)); idx += 1
            out.append(CloudWireMessage(index: idx, role: "assistant", content: answer)); idx += 1
        }
        out.append(CloudWireMessage(index: idx, role: "user", content: wire.turns[targetIndex].sent))
        return out
    }
}
