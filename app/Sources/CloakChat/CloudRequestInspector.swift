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

    public init(
        from prepared: PreparedCloudRequest,
        sentAt: Date = .now,
        restoredPlaceholderCount: Int = 0,
        nearSignature: NearResponseSignature? = nil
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
