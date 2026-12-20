import Foundation

public struct Conversation: Codable, Identifiable, Sendable, Equatable {
    public let id: UUID
    public let created: Date
    public var turns: [Turn]
    public var handoffThreadID: UUID?
    public var handoffTitle: String?
    public var taskmarketTitle: String?
    public var omitLocalContext: Bool?
    /// Local attribution. Only the chosen model goes in a model request.
    public var visaWorkKey: String?
    public var visaBriefVersion: String?
    public var visaBoundlessModel: String?
    public var token: Bool?
    public var venice: VeniceChat?
    public var surplus: SurplusChat?
    public var tokenProvider: String?
    public var near: Bool?
    public var nearModel: String?
    public var llama: Bool?
    public var continuedFromLocalID: UUID?
    public var continuedFromTurnID: UUID?
    private var continuationModel: String?
    public var baseDraftModel: String? {
        get { visaWorkKey == nil ? continuationModel : visaBoundlessModel }
        set {
            if visaWorkKey == nil { continuationModel = newValue }
            else { visaBoundlessModel = newValue }
        }
    }
    public var continuedFromTitle: String?
    public var compactedSummary: String?
    public var compactedThroughTurnID: UUID?
    public var compactedTurnCount: Int?
    public var draft: String?

    public enum Mode: Equatable, Sendable {
        case llama, near, token, zkapi
    }

    public init(
        id: UUID = UUID(), created: Date = .now, turns: [Turn] = [],
        continuedFromLocalID: UUID? = nil, continuedFromTitle: String? = nil
    ) {
        self.id = id; self.created = created; self.turns = turns
        self.continuedFromLocalID = continuedFromLocalID; self.continuedFromTitle = continuedFromTitle
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(UUID.self, forKey: .id)
        created = try c.decode(Date.self, forKey: .created)
        turns = try c.decode([Turn].self, forKey: .turns)
        handoffThreadID = try c.decodeIfPresent(UUID.self, forKey: .handoffThreadID)
        handoffTitle = try c.decodeIfPresent(String.self, forKey: .handoffTitle)
        taskmarketTitle = try c.decodeIfPresent(String.self, forKey: .taskmarketTitle)
        omitLocalContext = try c.decodeIfPresent(Bool.self, forKey: .omitLocalContext) == true ? true : nil
        visaWorkKey = try c.decodeIfPresent(String.self, forKey: .visaWorkKey)
        visaBriefVersion = try c.decodeIfPresent(String.self, forKey: .visaBriefVersion)
        visaBoundlessModel = try c.decodeIfPresent(String.self, forKey: .visaBoundlessModel)
        let decodedToken = try c.decodeIfPresent(Bool.self, forKey: .token)
        let decodedNear = try c.decodeIfPresent(Bool.self, forKey: .near)
        let decodedLlama = try c.decodeIfPresent(Bool.self, forKey: .llama)
        token = decodedToken == true ? true : nil
        near = decodedNear == true ? true : nil
        llama = decodedLlama == true ? true : nil
        venice = try c.decodeIfPresent(VeniceChat.self, forKey: .venice)
        surplus = try c.decodeIfPresent(SurplusChat.self, forKey: .surplus)
        tokenProvider = try c.decodeIfPresent(String.self, forKey: .tokenProvider)
        nearModel = try c.decodeIfPresent(String.self, forKey: .nearModel)
        continuedFromLocalID = try c.decodeIfPresent(UUID.self, forKey: .continuedFromLocalID)
        continuedFromTurnID = try c.decodeIfPresent(UUID.self, forKey: .continuedFromTurnID)
        continuationModel = try c.decodeIfPresent(String.self, forKey: .continuationModel)
        continuedFromTitle = try c.decodeIfPresent(String.self, forKey: .continuedFromTitle)
        compactedSummary = try c.decodeIfPresent(String.self, forKey: .compactedSummary)
        compactedThroughTurnID = try c.decodeIfPresent(UUID.self, forKey: .compactedThroughTurnID)
        compactedTurnCount = try c.decodeIfPresent(Int.self, forKey: .compactedTurnCount)
        draft = try c.decodeIfPresent(String.self, forKey: .draft)

        let activeModeCount = [token == true, near == true, llama == true].count(where: { $0 })
        if activeModeCount > 1 {
            throw DecodingError.dataCorrupted(.init(
                codingPath: decoder.codingPath,
                debugDescription: "Conversation cannot combine multiple mutually exclusive modes (token/near/llama)."))
        }
        let hasTokenMetadata = venice != nil || surplus != nil || (tokenProvider?.isEmpty == false)
        if hasTokenMetadata && token != true {
            throw DecodingError.dataCorrupted(.init(
                codingPath: decoder.codingPath,
                debugDescription: "Conversation carries token-provider metadata without token mode enabled."))
        }
        if nearModel != nil && near != true {
            throw DecodingError.dataCorrupted(.init(
                codingPath: decoder.codingPath,
                debugDescription: "Conversation carries nearModel without NEAR mode enabled."))
        }
    }

    public var mode: Mode {
        if isNear { return .near }
        if isLlama { return .llama }
        return isToken ? .token : .zkapi
    }

    public var title: String {
        if let taskmarketTitle { return taskmarketTitle }
        if let handoffTitle { return handoffTitle }
        guard let first = turns.first else { return "New chat" }
        let words = first.handoffAssistantOnly == true ? first.answer ?? "" : first.original
        return words.split(whereSeparator: \.isWhitespace).prefix(16).joined(separator: " ")
    }

    public var isAgent: Bool { turns.first?.steps != nil }
    public var isToken: Bool { token == true }
    public var isVenice: Bool { venice != nil }
    public var isSurplus: Bool { surplus != nil }
    public var isNear: Bool { near == true }
    public var isLlama: Bool { llama == true }
    public var isContextIsolated: Bool { taskmarketTitle != nil || omitLocalContext == true }
    public var isLocalTask: Bool { taskmarketTitle != nil && isLlama }
    public var isIsolatedLocal: Bool { isContextIsolated && isLlama }

    /// Formatted checkpoint header prepended ahead of uncompacted turns when resuming a compacted thread.
    public var compactedCheckpointHeader: String? {
        guard let summary = compactedSummary?.trimmingCharacters(in: .whitespacesAndNewlines),
              !summary.isEmpty else { return nil }
        let count = max(0, compactedTurnCount ?? 0)
        return "[Compacted checkpoint of \(count) earlier turns]\n\(summary)"
    }

    /// First turn index not yet subsumed by a saved compaction checkpoint.
    public var activeTurnStartIndex: Int {
        guard compactedCheckpointHeader != nil,
              let throughID = compactedThroughTurnID,
              let idx = turns.firstIndex(where: { $0.id == throughID }) else { return 0 }
        return min(idx + 1, turns.count)
    }

    public static func isBlankText(_ text: String) -> Bool {
        text.unicodeScalars.allSatisfy(\.properties.isWhitespace)
    }

    /// True when the conversation carries a non-blank draft persisted on the conversation record.
    public var hasPersistedDraft: Bool {
        draft.map { !Self.isBlankText($0) } ?? false
    }

    /// Evaluates whether this conversation holds an unsent draft given live editor state.
    /// For the currently selected conversation, the active composer is authoritative so clearing
    /// the editor immediately makes the thread reusable; for non-selected conversations, both
    /// in-memory suspended drafts and persisted non-blank drafts count.
    public func hasUnsentDraft(
        selectedID: UUID?,
        selectedDraft: String,
        selectedAttachmentCount: Int = 0,
        hasSuspendedDraft: Bool = false
    ) -> Bool {
        if id == selectedID {
            return !Self.isBlankText(selectedDraft) || selectedAttachmentCount > 0
        }
        return hasSuspendedDraft || hasPersistedDraft
    }

    /// True when this empty conversation can be hidden from the sidebar and reused as a blank "New Chat".
    public func isReusableAsBlankChat(
        selectedID: UUID?,
        selectedDraft: String,
        selectedAttachmentCount: Int = 0,
        hasSuspendedDraft: Bool = false,
        hasActiveWork: Bool = false
    ) -> Bool {
        turns.isEmpty
            && !isContextIsolated
            && !hasActiveWork
            && !hasUnsentDraft(
                selectedID: selectedID,
                selectedDraft: selectedDraft,
                selectedAttachmentCount: selectedAttachmentCount,
                hasSuspendedDraft: hasSuspendedDraft
            )
    }

    public var lastTokenProvider: String? {
        guard isToken, !isAgent, !turns.isEmpty else { return nil }
        if let tokenProvider, !tokenProvider.isEmpty { return tokenProvider }
        if isSurplus { return "surplus" }
        if isVenice { return "venice" }
        // Only completed legacy turns without a provider stamp imply Tempo.
        return turns.contains(where: { $0.answer != nil }) ? "boundless" : nil
    }

    public var tokens: Tokens? {
        let counted = turns.compactMap(\.tokens)
        guard !counted.isEmpty else { return nil }
        return Tokens(input: counted.map(\.input).reduce(0, +), output: counted.map(\.output).reduce(0, +))
    }

    public var cloudUsageSummary: ConversationUsageSummary? {
        ConversationUsageSummary.summarize(turns.compactMap(\.cloudUsage), tokens: tokens)
    }
}

public struct ConversationUsageSummary: Equatable, Sendable {
    public static func summarize(_ usages: [CloudUsageReceipt], tokens: Tokens? = nil) -> Self? {
        guard !usages.isEmpty else { return nil }
        var reported = 0, estimated = 0, unresolved = 0
        var diem: UInt64 = 0, usd: UInt64 = 0, compute: UInt64 = 0, eth: UInt64 = 0
        for u in usages {
            if u.status == .unresolved || u.costSource == .unknown { unresolved += 1 }
            else if u.costSource == .estimated || u.status == .estimated { estimated += 1 }
            else { reported += 1 }
            diem = diem.saturatingAdd(u.diemCreditsMicroUSD ?? 0)
            usd = usd.saturatingAdd(u.usdCreditsMicroUSD ?? 0)
            compute = compute.saturatingAdd(u.computeValueMicroUSD ?? 0)
            eth = eth.saturatingAdd(u.ethSpentGwei ?? 0)
        }
        return ConversationUsageSummary(
            turnCount: usages.count, reportedCount: reported, estimatedCount: estimated, unresolvedCount: unresolved,
            totalDiemMicroUSD: diem, totalUSDCreditsMicroUSD: usd, totalComputeMicroUSD: compute, totalEthGwei: eth, tokens: tokens)
    }

    public let turnCount, reportedCount, estimatedCount, unresolvedCount: Int
    public let totalDiemMicroUSD, totalUSDCreditsMicroUSD, totalComputeMicroUSD, totalEthGwei: UInt64
    public let tokens: Tokens?

    public var compactLabel: String {
        var parts: [String] = []
        if totalDiemMicroUSD > 0 { parts.append("\(SpendReceipt.formatDIEM(microUnits: totalDiemMicroUSD)) DIEM") }
        if totalUSDCreditsMicroUSD > 0 { parts.append(ArcUSDC(microUnits: totalUSDCreditsMicroUSD).formattedUSD) }
        if totalEthGwei > 0 { parts.append(UnifiedBalanceSummary.formatETH(gwei: totalEthGwei)) }
        if parts.isEmpty && totalComputeMicroUSD > 0 {
            let formatted = ArcUSDC(microUnits: totalComputeMicroUSD).formattedUSD
            parts.append((reportedCount == 0 && estimatedCount > 0) ? "~\(formatted) est." : formatted)
        }
        if parts.isEmpty { return unresolvedCount > 0 ? "\(unresolvedCount) cost unknown" : "Usage recorded" }
        if unresolvedCount > 0 { parts.append("+\(unresolvedCount) unknown") }
        return parts.joined(separator: " · ")
    }

    public var detailTooltip: String {
        var lines = ["Thread usage (\(turnCount) \(turnCount == 1 ? "reply" : "replies"))"]
        if totalDiemMicroUSD > 0 { lines.append("DIEM credits: \(SpendReceipt.formatDIEM(microUnits: totalDiemMicroUSD)) DIEM") }
        if totalUSDCreditsMicroUSD > 0 { lines.append("USD/bundled credits: \(ArcUSDC(microUnits: totalUSDCreditsMicroUSD).formattedUSD)") }
        if totalEthGwei > 0 { lines.append("zkAPI ETH deducted: \(UnifiedBalanceSummary.formatETH(gwei: totalEthGwei))") }
        if totalComputeMicroUSD > 0 {
            let qual = (reportedCount == 0 && estimatedCount > 0) ? " (estimated)" : ""
            lines.append("Compute value: \(ArcUSDC(microUnits: totalComputeMicroUSD).formattedUSD)\(qual)")
        }
        if let tokens { lines.append("Tokens: \(tokens.input.formatted(.number)) in / \(tokens.output.formatted(.number)) out") }
        var bits: [String] = []
        if reportedCount > 0 { bits.append("\(reportedCount) reported") }
        if estimatedCount > 0 { bits.append("\(estimatedCount) estimated") }
        if unresolvedCount > 0 { bits.append("\(unresolvedCount) unknown") }
        if !bits.isEmpty { lines.append("Accounting: \(bits.joined(separator: ", "))") }
        lines.append("Click to open Funds → Activity.")
        return lines.joined(separator: "\n")
    }
}

public struct Turn: Codable, Identifiable, Sendable, Equatable {
    public let id: UUID
    public let original: String
    public var reworded, answer: String?
    public var handoffAnswerID: UUID?
    public var handoffModel, handoffSourceDevice: String?
    public var handoffReviewedUser, handoffAssistantOnly: Bool?
    public var thinking: String?
    public var steps: [Step]?
    public var tokens: Tokens?
    public var nearSignature: NearResponseSignature?
    public var nearProof: NearProof?
    public var surplusReceipt: SurplusTurnReceipt?
    public var attachments: [AttachedFile]?
    public var cloudUsage: CloudUsageReceipt?
    public var cloudProviderID, cloudModelID: String?
    public var boundlessNetwork, boundlessPayer: String?
    /// Visible on restart, but never passed to a later request as a completed reply.
    public var interruptedAnswer: String?
    public var answeredAt: Date?

    public init(
        id: UUID = UUID(), original: String, reworded: String?, answer: String? = nil, thinking: String? = nil,
        steps: [Step]? = nil, nearSignature: NearResponseSignature? = nil, nearProof: NearProof? = nil,
        surplusReceipt: SurplusTurnReceipt? = nil,
        attachments: [AttachedFile]? = nil, cloudUsage: CloudUsageReceipt? = nil, answeredAt: Date? = nil
    ) {
        self.id = id
        self.original = original
        self.reworded = reworded
        self.answer = answer
        self.thinking = thinking
        self.steps = steps
        self.nearSignature = nearSignature
        self.nearProof = nearProof
        self.surplusReceipt = surplusReceipt
        self.attachments = attachments
        self.cloudUsage = cloudUsage
        self.answeredAt = answeredAt
    }

    public var sent: String { reworded ?? original }
}

public struct Tokens: Codable, Sendable, Equatable {
    public let input, output: Int
    public init(input: Int, output: Int) { self.input = input; self.output = output }
}

public struct AttachedFile: Codable, Identifiable, Sendable, Equatable {
    public let id: UUID
    public let name, kind: String
    public let truncated: Bool
    public let detail: String?

    public init(id: UUID = UUID(), name: String, kind: String, truncated: Bool = false, detail: String? = nil) {
        self.id = id; self.name = name; self.kind = kind; self.truncated = truncated; self.detail = detail
    }
}

public struct Step: Codable, Sendable, Equatable {
    public let tool: String
    public let detail: String?
    public init(tool: String, detail: String?) { self.tool = tool; self.detail = detail }
}
