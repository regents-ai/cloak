import Foundation

/// One chat: its messages, each as written and, unless it goes as written,
/// as reworded, in the order they were sent, those not yet sent where they
/// were added. Or, when its first turn is a task, a conversation with the
/// agent (decision 12): its tasks in the order they ran. A V conversation,
/// chat or agent, is paid through zkAPI; one whose first message or task
/// went the Token Inference way is paid from the Tempo wallet (decision 25).
/// Or, when its first message went to NEAR, a NEAR Private AI conversation:
/// each message as written, its answer, and the tokens NEAR counted for it.
/// Or, when its first message went to the model on this Mac, a Local Llama
/// conversation: each message as written and its answer.
public struct Conversation: Codable, Identifiable, Sendable, Equatable {
    public let id: UUID
    public let created: Date
    public var turns: [Turn]
    public var handoffThreadID: UUID?
    public var handoffTitle: String?
    /// True once its first message or task went the Token Inference way,
    /// paid from the Tempo wallet; absent otherwise, as in every V
    /// conversation. Every later one goes that way too.
    public var token: Bool?
    /// Set once its first message went to Venice inside Pay-Per-Prompt: its
    /// model, tier and way to pay, never changed after. Absent otherwise.
    public var venice: VeniceChat?
    /// Set once its first message went to Surplus Intelligence inside Private Cloud:
    /// its model, privacy level, ZDR/trusted rules, routing objective, and payment route.
    public var surplus: SurplusChat?
    /// The Token Inference provider (`"venice"`, `"boundless"`, or `"surplus"`) that last
    /// received a turn in this conversation. Absent on legacy conversations
    /// (inferred from `isVenice`/`isSurplus` when answered turns exist).
    public var tokenProvider: String?
    /// True once its first message went to NEAR (NEAR Private AI); absent
    /// otherwise. Every later message goes to NEAR too.
    public var near: Bool?
    /// NEAR Confidential TEE model ID locked when this NEAR chat began
    /// (e.g. `"Qwen/Qwen3.8-27B"` or `"z-ai/glm-5.3-flash"`). Absent on legacy
    /// NEAR conversations, which default to `Near.model`.
    public var nearModel: String?
    /// True once its first message went to the model on this Mac (Local
    /// Llama); absent otherwise. Every later message goes there too.
    public var llama: Bool?
    /// Set when this cloud conversation was opened via explicit "Try a cloud model…"
    /// continuation from a local answer, keeping the source local thread strictly local.
    public var continuedFromLocalID: UUID?
    /// Short title of the linked local conversation when `continuedFromLocalID != nil`.
    public var continuedFromTitle: String?
    /// The message written in its box and not sent, sealed with the rest of
    /// it; absent while the box is blank. Never sent anywhere.
    public var draft: String?

    public init(
        id: UUID = UUID(),
        created: Date = .now,
        turns: [Turn] = [],
        continuedFromLocalID: UUID? = nil,
        continuedFromTitle: String? = nil
    ) {
        self.id = id
        self.created = created
        self.turns = turns
        self.continuedFromLocalID = continuedFromLocalID
        self.continuedFromTitle = continuedFromTitle
    }

    /// The first message's words, on one line.
    public var title: String {
        if let handoffTitle { return handoffTitle }
        guard let first = turns.first else { return "New chat" }
        let words = first.handoffAssistantOnly == true ? first.answer ?? "" : first.original
        return words.split(whereSeparator: \.isWhitespace).prefix(16).joined(separator: " ")
    }

    /// A conversation with the agent: its first turn is a task.
    public var isAgent: Bool {
        turns.first?.steps != nil
    }

    /// A Token Inference conversation: its first message or task went that
    /// way.
    public var isToken: Bool {
        token == true
    }

    /// A Token Inference conversation whose first message went to Venice.
    public var isVenice: Bool {
        venice != nil
    }

    /// A Token Inference conversation whose first message went to Surplus Intelligence.
    public var isSurplus: Bool {
        surplus != nil
    }

    /// The Token Inference provider (`"venice"`, `"boundless"`, or `"surplus"`) that last
    /// sent answered turns in this conversation, or `nil` when the thread has
    /// no answered Token Inference history yet.
    public var lastTokenProvider: String? {
        guard isToken, !isAgent, turns.contains(where: { $0.answer != nil }) else { return nil }
        if let tokenProvider, !tokenProvider.isEmpty { return tokenProvider }
        if isSurplus { return "surplus" }
        return isVenice ? "venice" : "boundless"
    }

    /// A NEAR Private AI conversation: its first message went to NEAR.
    public var isNear: Bool {
        near == true
    }

    /// A Local Llama conversation: its first message went to the model on
    /// this Mac.
    public var isLlama: Bool {
        llama == true
    }

    /// The tokens NEAR counted for this chat's answers, added up; nil while
    /// no answer has counts.
    public var tokens: Tokens? {
        let counted = turns.compactMap(\.tokens)
        guard !counted.isEmpty else { return nil }
        return Tokens(input: counted.map(\.input).reduce(0, +), output: counted.map(\.output).reduce(0, +))
    }

    /// Cumulative normalized cloud usage across all turns in this conversation that
    /// carry a `CloudUsageReceipt`, or `nil` for local/untracked conversations.
    public var cloudUsageSummary: ConversationUsageSummary? {
        let usages = turns.compactMap(\.cloudUsage)
        guard !usages.isEmpty else { return nil }
        var reported = 0
        var estimated = 0
        var unresolved = 0
        var diemMicro: UInt64 = 0
        var usdCreditMicro: UInt64 = 0
        var computeMicro: UInt64 = 0
        var ethGwei: UInt64 = 0
        for usage in usages {
            if usage.status == .unresolved || usage.costSource == .unknown {
                unresolved += 1
            } else if usage.costSource == .estimated || usage.status == .estimated {
                estimated += 1
            } else {
                reported += 1
            }
            diemMicro = diemMicro.saturatingAdd(usage.diemCreditsMicroUSD ?? 0)
            usdCreditMicro = usdCreditMicro.saturatingAdd(usage.usdCreditsMicroUSD ?? 0)
            computeMicro = computeMicro.saturatingAdd(usage.computeValueMicroUSD ?? 0)
            ethGwei = ethGwei.saturatingAdd(usage.ethSpentGwei ?? 0)
        }
        return ConversationUsageSummary(
            turnCount: usages.count,
            reportedCount: reported,
            estimatedCount: estimated,
            unresolvedCount: unresolved,
            totalDiemMicroUSD: diemMicro,
            totalUSDCreditsMicroUSD: usdCreditMicro,
            totalComputeMicroUSD: computeMicro,
            totalEthGwei: ethGwei,
            tokens: tokens)
    }
}

/// Cumulative per-conversation cloud usage summary computed purely from recorded
/// `Turn.cloudUsage` receipts. Never fabricates zero when turns are unresolved.
public struct ConversationUsageSummary: Equatable, Sendable {
    public let turnCount: Int
    public let reportedCount: Int
    public let estimatedCount: Int
    public let unresolvedCount: Int
    public let totalDiemMicroUSD: UInt64
    public let totalUSDCreditsMicroUSD: UInt64
    public let totalComputeMicroUSD: UInt64
    public let totalEthGwei: UInt64
    public let tokens: Tokens?

    public init(
        turnCount: Int,
        reportedCount: Int,
        estimatedCount: Int,
        unresolvedCount: Int,
        totalDiemMicroUSD: UInt64,
        totalUSDCreditsMicroUSD: UInt64,
        totalComputeMicroUSD: UInt64,
        totalEthGwei: UInt64,
        tokens: Tokens?
    ) {
        self.turnCount = turnCount
        self.reportedCount = reportedCount
        self.estimatedCount = estimatedCount
        self.unresolvedCount = unresolvedCount
        self.totalDiemMicroUSD = totalDiemMicroUSD
        self.totalUSDCreditsMicroUSD = totalUSDCreditsMicroUSD
        self.totalComputeMicroUSD = totalComputeMicroUSD
        self.totalEthGwei = totalEthGwei
        self.tokens = tokens
    }

    /// Compact toolbar pill text (e.g. `"0.75 DIEM"`, `"0.0004 ETH"`, `"~$0.008 est."`, `"1 unknown"`).
    public var compactLabel: String {
        var parts: [String] = []
        if totalDiemMicroUSD > 0 {
            parts.append("\(SpendReceipt.formatDIEM(microUnits: totalDiemMicroUSD)) DIEM")
        }
        if totalUSDCreditsMicroUSD > 0 {
            parts.append(ArcUSDC(microUnits: totalUSDCreditsMicroUSD).formattedUSD)
        }
        if totalEthGwei > 0 {
            parts.append(UnifiedBalanceSummary.formatETH(gwei: totalEthGwei))
        }
        if parts.isEmpty && totalComputeMicroUSD > 0 {
            let formatted = ArcUSDC(microUnits: totalComputeMicroUSD).formattedUSD
            if reportedCount == 0 && estimatedCount > 0 {
                parts.append("~\(formatted) est.")
            } else {
                parts.append(formatted)
            }
        }
        if parts.isEmpty {
            return unresolvedCount > 0
                ? "\(unresolvedCount) cost unknown"
                : "Usage recorded"
        }
        if unresolvedCount > 0 {
            parts.append("+\(unresolvedCount) unknown")
        }
        return parts.joined(separator: " · ")
    }

    /// Rich hover tooltip explaining the thread's usage and accounting sources.
    public var detailTooltip: String {
        var lines: [String] = []
        lines.append("Thread usage (\(turnCount) \(turnCount == 1 ? "reply" : "replies"))")
        if totalDiemMicroUSD > 0 {
            lines.append("DIEM credits: \(SpendReceipt.formatDIEM(microUnits: totalDiemMicroUSD)) DIEM")
        }
        if totalUSDCreditsMicroUSD > 0 {
            lines.append("USD/bundled credits: \(ArcUSDC(microUnits: totalUSDCreditsMicroUSD).formattedUSD)")
        }
        if totalEthGwei > 0 {
            lines.append("zkAPI ETH deducted: \(UnifiedBalanceSummary.formatETH(gwei: totalEthGwei))")
        }
        if totalComputeMicroUSD > 0 {
            let qualifier = (reportedCount == 0 && estimatedCount > 0) ? " (estimated)" : ""
            lines.append("Compute value: \(ArcUSDC(microUnits: totalComputeMicroUSD).formattedUSD)\(qualifier)")
        }
        if let tokens {
            let inText = tokens.input.formatted(.number)
            let outText = tokens.output.formatted(.number)
            lines.append("Tokens: \(inText) in / \(outText) out")
        }
        var sourceBits: [String] = []
        if reportedCount > 0 { sourceBits.append("\(reportedCount) reported") }
        if estimatedCount > 0 { sourceBits.append("\(estimatedCount) estimated") }
        if unresolvedCount > 0 { sourceBits.append("\(unresolvedCount) unknown") }
        if !sourceBits.isEmpty {
            lines.append("Accounting: \(sourceBits.joined(separator: ", "))")
        }
        lines.append("Click to open Funds → Activity.")
        return lines.joined(separator: "\n")
    }
}

/// One message: as written, as reworded then edited, and once it was sent,
/// the model's answer. A turn without an answer is a draft. Or one task for
/// the agent: as written, as the door reworded it, the steps it took, and
/// its answer once it finished; one without an answer did not finish.
public struct Turn: Codable, Identifiable, Sendable, Equatable {
    public let id: UUID
    public let original: String
    /// Nil when the message goes as written: its owner pressed Send Original
    /// Text on it, or wrote it with Never reword ticked.
    /// For a task, nil until the agent's first model request has gone
    /// through the door, which rewords it.
    public var reworded: String?
    public var answer: String?
    public var handoffAnswerID: UUID?
    public var handoffModel: String?
    public var handoffSourceDevice: String?
    public var handoffReviewedUser: Bool?
    public var handoffAssistantOnly: Bool?
    /// Internal reasoning/thinking returned by reasoning models (e.g. Inkling 2
    /// Mini) for this turn, kept encrypted with the chat so subsequent turns
    /// send `reasoning_content` back through the model's chat template. Never
    /// shown in the visible message bubble.
    public var thinking: String?
    /// A task's steps, in the order the agent took them; nil for a message.
    public var steps: [Step]?
    /// The tokens NEAR counted for the answer, as its reply gave them; nil
    /// for every other mode's turn, and for a NEAR answer whose reply had
    /// none that read.
    public var tokens: Tokens?
    /// Verified or honestly-unavailable NEAR Ed25519 response signature receipt
    /// for this turn (`provider_tee` or `gateway`). Nil for non-NEAR turns or
    /// legacy saved turns.
    public var nearSignature: NearResponseSignature?
    /// Route, privacy-level, cost/savings, and settlement metadata returned by
    /// Surplus Intelligence for this turn. Nil for non-Surplus turns.
    public var surplusReceipt: SurplusTurnReceipt?
    /// Local files explicitly attached to this Local Mode turn (metadata only,
    /// kept so the message card shows what was attached).
    public var attachments: [AttachedFile]?
    /// Normalized provider usage & credit consumption receipt (e.g. Venice DIEM /
    /// USD credits, estimated token value, or explicit unknown/unresolved status).
    /// Nil for local turns, legacy saved turns, or providers without cost reporting.
    public var cloudUsage: CloudUsageReceipt?
    /// Timestamp when this turn's answer completed on this Mac. Optional for
    /// backwards compatibility with legacy saved chats.
    public var answeredAt: Date?

    public init(
        id: UUID = UUID(), original: String, reworded: String?, answer: String? = nil, thinking: String? = nil,
        steps: [Step]? = nil, nearSignature: NearResponseSignature? = nil, surplusReceipt: SurplusTurnReceipt? = nil,
        attachments: [AttachedFile]? = nil, cloudUsage: CloudUsageReceipt? = nil, answeredAt: Date? = nil
    ) {
        self.id = id
        self.original = original
        self.reworded = reworded
        self.answer = answer
        self.thinking = thinking
        self.steps = steps
        self.nearSignature = nearSignature
        self.surplusReceipt = surplusReceipt
        self.attachments = attachments
        self.cloudUsage = cloudUsage
        self.answeredAt = answeredAt
    }

    /// The text that is sent: the reworded one, or the original when the
    /// message goes as written.
    public var sent: String { reworded ?? original }
}

/// Tokens as NEAR counts them for one answer: in, the message with the chat
/// before it, as sent; out, the answer. Or, added up, a chat's.
public struct Tokens: Codable, Sendable, Equatable {
    public let input: Int
    public let output: Int

    public init(input: Int, output: Int) {
        self.input = input
        self.output = output
    }
}

/// Display metadata for a local file attached to a Local Mode turn.
public struct AttachedFile: Codable, Identifiable, Sendable, Equatable {
    public let id: UUID
    public let name: String
    public let kind: String
    public let truncated: Bool
    /// Compact metadata badge (e.g. `"6 pages · 2 tables"`, `"42m 10s · Transcript"`, `"1200×800 · Photo"`).
    public let detail: String?

    public init(id: UUID = UUID(), name: String, kind: String, truncated: Bool = false, detail: String? = nil) {
        self.id = id
        self.name = name
        self.kind = kind
        self.truncated = truncated
        self.detail = detail
    }
}

/// One tool the agent used: its name and, where it has one, what it worked
/// on.
public struct Step: Codable, Sendable, Equatable {
    public let tool: String
    /// The command for bash; the path for read, edit and write; nil for any
    /// other tool.
    public let detail: String?

    public init(tool: String, detail: String?) {
        self.tool = tool
        self.detail = detail
    }
}
