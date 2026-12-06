import CloakControl
import Foundation

/// Why a Local Llama chat's message has no answer.
public enum AnswerStop: Error, Sendable, Equatable {
    /// Its task was cancelled: the owner pressed Stop.
    case stopped
    /// A Start, Pause, Stop or quit ended the worker that had it.
    case interrupted
    /// The conversation and an answer no longer fit the model's context on
    /// this Mac.
    case tooLong
    /// A reasoning model spent its thinking token budget without emitting a
    /// visible answer (Decision R7).
    case thinkingLimit
    /// A local server returned a completed response without visible text.
    case emptyAnswer
    /// The worker could not start, or it ended, for this reason.
    case failed(Reason)
}

/// One structured tool call emitted by or replayed to a tool-capable local worker.
public struct LocalToolCall: Sendable, Equatable {
    public let id: String
    public let name: String
    public let argumentsJSON: String

    public init(id: String, name: String, argumentsJSON: String) {
        self.id = id
        self.name = name
        self.argumentsJSON = argumentsJSON
    }
}

/// One message in a Local Llama conversation. Assistant messages may carry
/// prior `thinking` and `toolCalls`; user messages may carry bounded JPEG/PNG
/// image bytes for local VLM models; `system` and `tool` messages are supported
/// on the `vmlx` worker for native Connected Apps (`CloakDoor`) tool calling.
public struct LocalMessage: Sendable, Equatable {
    public let role: String
    public let content: String
    public let thinking: String?
    public let images: [Data]
    public let toolCalls: [LocalToolCall]
    public let toolCallID: String?

    public static func system(_ content: String) -> Self {
        Self(role: "system", content: content, thinking: nil, images: [], toolCalls: [], toolCallID: nil)
    }

    public static func user(_ content: String, images: [Data] = []) -> Self {
        Self(role: "user", content: content, thinking: nil, images: images, toolCalls: [], toolCallID: nil)
    }

    public static func assistant(
        _ content: String,
        thinking: String? = nil,
        toolCalls: [LocalToolCall] = []
    ) -> Self {
        Self(
            role: "assistant",
            content: content,
            thinking: thinking.flatMap { $0.isEmpty ? nil : $0 },
            images: [],
            toolCalls: toolCalls,
            toolCallID: nil
        )
    }

    public static func tool(_ content: String, toolCallID: String) -> Self {
        Self(role: "tool", content: content, thinking: nil, images: [], toolCalls: [], toolCallID: toolCallID)
    }
}

/// Live stage of a Local Mode answer request so the UI can distinguish cold
/// model startup (verifying pins and loading weights into Apple Silicon memory)
/// from active prompt processing and reasoning.
public enum LocalAnswerStage: Sendable, Equatable {
    case startingModel
    case answering
}

/// User-selectable response effort for reasoning-capable local models (e.g. Inkling 2 Mini).
public enum LocalReasoningEffort: String, CaseIterable, Identifiable, Codable, Sendable {
    case fast = "low"
    case balanced = "medium"
    case deep = "high"

    public var id: Self { self }

    public var title: String {
        switch self {
        case .fast: "Quick"
        case .balanced: "Standard"
        case .deep: "Thorough"
        }
    }

    public var detail: String {
        switch self {
        case .fast: "Brief reasoning for quick everyday replies"
        case .balanced: "Standard reasoning for everyday coding and writing"
        case .deep: "Thorough reasoning for hard math, debugging, and architecture"
        }
    }
}

/// One completed Local Llama reply: visible answer text plus optional parsed
/// reasoning/thinking text and structured tool calls.
public struct LocalAnswer: Sendable, Equatable {
    public let text: String
    public let thinking: String?
    public let finishReason: String
    public let toolCalls: [LocalToolCall]

    public init(
        text: String,
        thinking: String? = nil,
        finishReason: String = "stop",
        toolCalls: [LocalToolCall] = []
    ) {
        self.text = text
        self.thinking = thinking.flatMap { $0.isEmpty ? nil : $0 }
        self.finishReason = finishReason
        self.toolCalls = toolCalls
    }
}

/// A Local Llama chat's request to the worker (an `L` frame) and its reply.
package enum LocalLlama {
    /// The largest text-only request a frame carries.
    static let maxRequest = 1 << 20
    /// The largest multimodal request a local conversation frame carries (`Frames.maxConversationPayload`).
    static let maxMultimodalRequest = 8 << 20
    /// The worker's status when the conversation and an answer do not fit.
    static let tooLongStatus: UInt16 = 413
    /// The worker's status when thinking consumed its budget before answering.
    static let thinkingLimitStatus: UInt16 = 422

    private struct ToolCallWire: Codable {
        struct Function: Codable {
            let name: String
            let arguments: String
        }
        let id: String
        let type: String
        let function: Function
    }

    private struct Request: Encodable {
        struct Message: Encodable {
            let role: String
            let content: String
            let reasoning_content: String?
            let images: [String]?
            let tool_calls: [ToolCallWire]?
            let tool_call_id: String?
        }

        let messages: [Message]
        let reasoning_effort: String?
        let tools_json: String?
    }

    private struct Reply: Decodable {
        struct Choice: Decodable {
            struct Message: Decodable {
                let content: String
                let reasoning_content: String?
                let tool_calls: [ToolCallWire]?
            }

            let message: Message
            let finish_reason: String?
        }

        let choices: [Choice]
    }

    /// The request for `messages`, plus optional serialized OpenAI `toolsJSON` array
    /// on tool-capable workers; nil when it exceeds the frame payload cap.
    package static func request(
        _ messages: [LocalMessage],
        reasoningEffort: LocalReasoningEffort? = nil,
        toolsJSON: String? = nil
    ) -> Data? {
        let hasImages = messages.contains { !$0.images.isEmpty }
        let nonEmptyTools = toolsJSON.flatMap { $0.isEmpty ? nil : $0 }
        let request = Request(
            messages: messages.map { message in
                let encodedImages: [String]? = (message.role == "user" && !message.images.isEmpty)
                    ? message.images.prefix(4).map { $0.base64EncodedString() }
                    : nil
                let encodedToolCalls: [ToolCallWire]? = (message.role == "assistant" && !message.toolCalls.isEmpty)
                    ? message.toolCalls.prefix(32).map {
                        ToolCallWire(id: $0.id, type: "function", function: .init(name: $0.name, arguments: $0.argumentsJSON))
                    }
                    : nil
                return .init(
                    role: message.role,
                    content: message.content,
                    reasoning_content: message.role == "assistant" ? message.thinking.flatMap { $0.isEmpty ? nil : $0 } : nil,
                    images: encodedImages,
                    tool_calls: encodedToolCalls,
                    tool_call_id: message.role == "tool" ? message.toolCallID : nil
                )
            },
            reasoning_effort: reasoningEffort?.rawValue,
            tools_json: nonEmptyTools
        )
        // Strings, arrays and optionals of strings alone, which always encode.
        let data = try! JSONEncoder().encode(request)
        let cap = hasImages ? maxMultimodalRequest : maxRequest
        return data.count <= cap ? data : nil
    }

    /// The answer, optional thinking, and optional structured tool calls in a completed reply; nil when invalid.
    package static func answer(_ body: Data) -> LocalAnswer? {
        guard let choice = (try? JSONDecoder().decode(Reply.self, from: body))?.choices.first else {
            return nil
        }
        let calls: [LocalToolCall] = (choice.message.tool_calls ?? []).map { wire in
            LocalToolCall(id: wire.id, name: wire.function.name, argumentsJSON: wire.function.arguments)
        }
        return LocalAnswer(
            text: choice.message.content,
            thinking: choice.message.reasoning_content,
            finishReason: choice.finish_reason ?? (calls.isEmpty ? "stop" : "tool_calls"),
            toolCalls: calls
        )
    }
}
