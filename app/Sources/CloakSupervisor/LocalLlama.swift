import CloakControl
import Foundation

public enum AnswerStop: Error, Sendable, Equatable {
    case stopped, interrupted, tooLong, thinkingLimit, emptyAnswer, failed(Reason)
}

public struct LocalToolCall: Sendable, Equatable {
    public let id, name, argumentsJSON: String
    public init(id: String, name: String, argumentsJSON: String) { self.id = id; self.name = name; self.argumentsJSON = argumentsJSON }
}

public struct LocalMessage: Sendable, Equatable {
    public let role, content: String
    public let thinking: String?
    public let images: [Data]
    public let videos: [String]
    public let toolCalls: [LocalToolCall]
    public let toolCallID: String?

    public static func system(_ content: String) -> Self {
        Self(role: "system", content: content, thinking: nil, images: [], videos: [], toolCalls: [], toolCallID: nil)
    }
    public static func user(_ content: String, images: [Data] = [], videos: [String] = []) -> Self {
        Self(role: "user", content: content, thinking: nil, images: images, videos: videos, toolCalls: [], toolCallID: nil)
    }
    public static func assistant(_ content: String, thinking: String? = nil, toolCalls: [LocalToolCall] = []) -> Self {
        Self(
            role: "assistant", content: content,
            thinking: thinking.flatMap { $0.isEmpty ? nil : $0 },
            images: [], videos: [], toolCalls: toolCalls, toolCallID: nil
        )
    }
    public static func tool(_ content: String, toolCallID: String) -> Self {
        Self(role: "tool", content: content, thinking: nil, images: [], videos: [], toolCalls: [], toolCallID: toolCallID)
    }
}

public enum LocalAnswerStage: Sendable, Equatable { case startingModel, answering }

public enum LocalReasoningEffort: String, CaseIterable, Identifiable, Codable, Sendable {
    case fast = "low", balanced = "medium", deep = "high"
    public var id: Self { self }
    public var title: String { switch self { case .fast: "Quick"; case .balanced: "Standard"; case .deep: "Thorough" } }
    public var detail: String {
        switch self {
        case .fast: "Brief reasoning for quick everyday replies"
        case .balanced: "Standard reasoning for everyday coding and writing"
        case .deep: "Thorough reasoning for hard math, debugging, and architecture"
        }
    }
}

public struct LocalAnswer: Sendable, Equatable {
    public let text, finishReason: String
    public let thinking: String?
    public let toolCalls: [LocalToolCall]

    public init(text: String, thinking: String? = nil, finishReason: String = "stop", toolCalls: [LocalToolCall] = []) {
        self.text = text; self.thinking = thinking.flatMap { $0.isEmpty ? nil : $0 }
        self.finishReason = finishReason; self.toolCalls = toolCalls
    }
}

package enum LocalLlama {
    static let maxRequest = 4 << 20
    static let maxMultimodalRequest = 8 << 20
    static let tooLongStatus: UInt16 = 413
    static let thinkingLimitStatus: UInt16 = 422

    private struct ToolCallWire: Codable {
        struct Function: Codable { let name, arguments: String }
        let id, type: String; let function: Function
    }
    private struct Request: Encodable {
        struct Message: Encodable {
            let role, content: String; let reasoning_content: String?; let images: [String]?; let tool_calls: [ToolCallWire]?; let tool_call_id: String?
        }
        let messages: [Message]; let reasoning_effort, tools_json: String?
    }
    private struct Reply: Decodable {
        struct Choice: Decodable {
            struct Message: Decodable { let content: String; let reasoning_content: String?; let tool_calls: [ToolCallWire]? }
            let message: Message; let finish_reason: String?
        }
        let choices: [Choice]
    }

    package static func request(_ messages: [LocalMessage], reasoningEffort: LocalReasoningEffort? = nil, toolsJSON: String? = nil) -> Data? {
        let req = Request(
            messages: messages.map { m in
                .init(
                    role: m.role, content: m.content,
                    reasoning_content: m.role == "assistant" ? m.thinking.flatMap { $0.isEmpty ? nil : $0 } : nil,
                    images: (m.role == "user" && !m.images.isEmpty) ? m.images.prefix(4).map { $0.base64EncodedString() } : nil,
                    tool_calls: (m.role == "assistant" && !m.toolCalls.isEmpty) ? m.toolCalls.prefix(32).map { .init(id: $0.id, type: "function", function: .init(name: $0.name, arguments: $0.argumentsJSON)) } : nil,
                    tool_call_id: m.role == "tool" ? m.toolCallID : nil)
            },
            reasoning_effort: reasoningEffort?.rawValue,
            tools_json: toolsJSON.flatMap { $0.isEmpty ? nil : $0 })
        let data = try! JSONEncoder().encode(req)
        return data.count <= (messages.contains { !$0.images.isEmpty } ? maxMultimodalRequest : maxRequest) ? data : nil
    }

    package static func answer(_ body: Data) -> LocalAnswer? {
        guard let c = (try? JSONDecoder().decode(Reply.self, from: body))?.choices.first else { return nil }
        let calls = (c.message.tool_calls ?? []).map { LocalToolCall(id: $0.id, name: $0.function.name, argumentsJSON: $0.function.arguments) }
        return LocalAnswer(text: c.message.content, thinking: c.message.reasoning_content, finishReason: c.finish_reason ?? (calls.isEmpty ? "stop" : "tool_calls"), toolCalls: calls)
    }
}
