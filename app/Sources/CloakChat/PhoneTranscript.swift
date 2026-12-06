import CryptoKit
import Foundation

/// Only reviewed text crosses devices. Local attachments, thinking, instructions
/// and payment receipts do not have representations in this format.
public struct PhoneTranscript: Codable, Identifiable, Equatable, Sendable {
    public struct Message: Codable, Identifiable, Equatable, Sendable {
        public let id: UUID
        public let parentID: UUID?
        public let role: String
        public let text: String
        public let model: String?
    }

    public let id: UUID
    public let threadID: UUID
    public let title: String
    public var messages: [Message]

    public init?(reviewing conversation: Conversation, compareLast: Bool) {
        guard conversation.isLlama else { return nil }
        var items = [Message]()
        for turn in conversation.turns {
            guard turn.steps == nil, turn.answer != nil || turn.handoffReviewedUser == true else { continue }
            if turn.handoffAssistantOnly != true, !turn.original.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                items.append(Message(id: turn.id, parentID: items.last?.id, role: "user", text: turn.original, model: nil))
            }
            if let answer = turn.answer, !answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                let answerID = Self.answerID(for: turn, answer: answer)
                items.append(Message(id: answerID, parentID: items.last?.id, role: "assistant", text: answer, model: turn.handoffModel))
            }
        }
        guard !items.isEmpty else { return nil }
        if compareLast {
            guard items.count >= 2, items.last?.role == "assistant", items[items.count - 2].role == "user" else { return nil }
            items.removeLast()
        }
        id = UUID()
        threadID = conversation.handoffThreadID ?? conversation.id
        title = conversation.handoffTitle ?? String(items[0].text.prefix(72))
        messages = items
    }

    public static func answerID(for turn: Turn, answer: String) -> UUID {
        if let id = turn.handoffAnswerID { return id }
        var b = Array(SHA256.hash(data: Data((turn.id.uuidString + "\n" + answer).utf8)).prefix(16))
        b[6] = (b[6] & 15) | 0x80
        b[8] = (b[8] & 63) | 0x80
        return UUID(uuid: (b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
                           b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]))
    }

    public func localConversation(source: String? = nil) throws -> Conversation {
        guard !messages.isEmpty, messages.count <= 512, title.count <= 512 else { throw CocoaError(.fileReadCorruptFile) }
        var result = Conversation(id: id)
        result.llama = true
        result.handoffThreadID = threadID
        result.handoffTitle = title
        var seen = Set<UUID>()
        var parent: UUID?
        var previousRole: String?
        for m in messages {
            guard m.parentID == parent, seen.insert(m.id).inserted, !m.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  ["user", "assistant"].contains(m.role) else { throw CocoaError(.fileReadCorruptFile) }
            if m.role == "user" {
                var turn = Turn(id: m.id, original: m.text, reworded: nil)
                turn.handoffReviewedUser = true
                result.turns.append(turn)
            } else {
                if previousRole != "user" {
                    var turn = Turn(original: "", reworded: nil)
                    turn.handoffAssistantOnly = true
                    result.turns.append(turn)
                }
                let last = result.turns.count - 1
                result.turns[last].answer = m.text
                result.turns[last].handoffAnswerID = m.id
                result.turns[last].handoffModel = m.model
                result.turns[last].handoffSourceDevice = source
            }
            previousRole = m.role
            parent = m.id
        }
        return result
    }
}
