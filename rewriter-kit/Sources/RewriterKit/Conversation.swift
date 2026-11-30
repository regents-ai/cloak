import Foundation

/// A Local Llama chat's request, sent only by the app in an `L` frame:
/// `{"messages":[...], "reasoning_effort":"...", "tools_json":"[...]"}`.
/// Standard chat turns alternate user and assistant (first and last from user);
/// when structured tool calling (`tools_json` or `system`/`tool` roles) is used
/// on the `vmlx` and `nano` workers, optional leading `system`, `assistant` with `tool_calls`,
/// and `tool` responses with `tool_call_id` are accepted while enforcing strict
/// field allowlists and ending on a `user` or `tool` turn.
public struct Conversation: Decodable, Sendable {
    public struct ToolCallWire: Codable, Sendable, Equatable {
        public struct Function: Codable, Sendable, Equatable {
            public let name: String
            public let arguments: String

            public init(name: String, arguments: String) {
                self.name = name
                self.arguments = arguments
            }
        }

        public let id: String
        public let type: String
        public let function: Function

        public init(id: String, type: String = "function", function: Function) {
            self.id = id
            self.type = type
            self.function = function
        }
    }

    public struct Message: Decodable, Sendable {
        public static let maxImagesPerMessage = 4
        public static let maxToolCallsPerMessage = 32

        public let role: String
        public let content: String
        public let reasoningContent: String?
        /// Optional base64-encoded JPEG/PNG image bytes for local VLM user turns.
        public let images: [String]?
        /// Optional structured OpenAI tool calls issued on an assistant turn.
        public let toolCalls: [ToolCallWire]?
        /// Optional tool call identifier on a `tool` response turn.
        public let toolCallId: String?

        enum CodingKeys: String, CodingKey {
            case role, content, images
            case reasoningContent = "reasoning_content"
            case toolCalls = "tool_calls"
            case toolCallId = "tool_call_id"
        }

        public init(
            role: String,
            content: String,
            reasoningContent: String? = nil,
            images: [String]? = nil,
            toolCalls: [ToolCallWire]? = nil,
            toolCallId: String? = nil
        ) {
            self.role = role
            self.content = content
            self.reasoningContent = reasoningContent.flatMap { $0.isEmpty ? nil : $0 }
            self.images = images.flatMap { $0.isEmpty ? nil : $0 }
            self.toolCalls = toolCalls.flatMap { $0.isEmpty ? nil : $0 }
            self.toolCallId = toolCallId.flatMap { $0.isEmpty ? nil : $0 }
        }

        public init(from decoder: any Decoder) throws {
            let raw = try decoder.container(keyedBy: AnyKey.self)
            let allowed: Set<String> = [
                "role", "content", "reasoning_content", "images", "tool_calls", "tool_call_id",
            ]
            let present = Set(raw.allKeys.map(\.stringValue))
            guard present.isSubset(of: allowed), present.contains("role"), present.contains("content") else {
                throw WorkerError("unexpected fields in conversation message")
            }
            let container = try decoder.container(keyedBy: CodingKeys.self)
            role = try container.decode(String.self, forKey: .role)
            guard ["system", "user", "assistant", "tool"].contains(role) else {
                throw WorkerError("unsupported role in conversation message")
            }
            content = try container.decode(String.self, forKey: .content)
            let reasoning = try container.decodeIfPresent(String.self, forKey: .reasoningContent)
            if reasoning != nil, role != "assistant" {
                throw WorkerError("reasoning_content is only allowed on assistant messages")
            }
            reasoningContent = reasoning.flatMap { $0.isEmpty ? nil : $0 }
            let decodedImages = try container.decodeIfPresent([String].self, forKey: .images)
            if let decodedImages {
                guard role == "user" else {
                    throw WorkerError("images are only allowed on user messages")
                }
                guard decodedImages.count <= Self.maxImagesPerMessage else {
                    throw WorkerError("too many images in one conversation message")
                }
                images = decodedImages.isEmpty ? nil : decodedImages
            } else {
                images = nil
            }
            let decodedToolCalls = try container.decodeIfPresent([ToolCallWire].self, forKey: .toolCalls)
            if let decodedToolCalls {
                guard role == "assistant" else {
                    throw WorkerError("tool_calls are only allowed on assistant messages")
                }
                guard decodedToolCalls.count <= Self.maxToolCallsPerMessage else {
                    throw WorkerError("too many tool_calls in one conversation message")
                }
                toolCalls = decodedToolCalls.isEmpty ? nil : decodedToolCalls
            } else {
                toolCalls = nil
            }
            let decodedToolCallId = try container.decodeIfPresent(String.self, forKey: .toolCallId)
            if let decodedToolCallId {
                guard role == "tool" else {
                    throw WorkerError("tool_call_id is only allowed on tool messages")
                }
                toolCallId = decodedToolCallId.isEmpty ? nil : decodedToolCallId
            } else {
                toolCallId = nil
            }
        }
    }

    public static let maxToolsJSONBytes = 256 << 10

    public let messages: [Message]
    /// Optional reasoning effort hint for reasoning-capable local models such as Inkling 2 Mini
    /// (`"low"`, `"medium"`, `"high"`). Omitted or ignored by models without effort controls.
    public let reasoningEffort: String?
    /// Optional JSON-encoded OpenAI `tools` array for native structured tool calling on `vmlx` and `nano`.
    public let toolsJSON: String?

    enum CodingKeys: String, CodingKey, CaseIterable {
        case messages
        case reasoningEffort = "reasoning_effort"
        case toolsJSON = "tools_json"
    }

    public init(from decoder: any Decoder) throws {
        let raw = try decoder.container(keyedBy: AnyKey.self)
        let allowed: Set<String> = ["messages", "reasoning_effort", "tools_json"]
        let present = Set(raw.allKeys.map(\.stringValue))
        guard present.isSubset(of: allowed), present.contains("messages") else {
            throw WorkerError("unexpected fields in conversation")
        }
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let messages = try container.decode([Message].self, forKey: .messages)
        guard !messages.isEmpty else {
            throw WorkerError("conversation has no messages")
        }
        let rawToolsJSON = try container.decodeIfPresent(String.self, forKey: .toolsJSON)
        if let rawToolsJSON, !rawToolsJSON.isEmpty {
            guard rawToolsJSON.utf8.count <= Self.maxToolsJSONBytes else {
                throw WorkerError("tools_json exceeds size limit")
            }
            self.toolsJSON = rawToolsJSON
        } else {
            self.toolsJSON = nil
        }

        let usesStructuredRoles = self.toolsJSON != nil
            || messages.contains { $0.role == "system" || $0.role == "tool" || $0.toolCalls != nil }
        if usesStructuredRoles {
            // Optional single leading system message; non-system messages must end on user or tool.
            let body: ArraySlice<Message>
            if messages.first?.role == "system" {
                body = messages.dropFirst()
            } else {
                body = messages[...]
            }
            guard !body.isEmpty,
                body.allSatisfy({ $0.role != "system" }),
                let lastRole = body.last?.role,
                lastRole == "user" || lastRole == "tool"
            else {
                throw WorkerError("invalid structured conversation turn order")
            }
        } else {
            guard messages.count % 2 == 1,
                messages.enumerated().allSatisfy({ $0.element.role == ($0.offset.isMultiple(of: 2) ? "user" : "assistant") })
            else {
                throw WorkerError("request is not a Local Llama conversation")
            }
        }
        self.messages = messages
        if let effort = try container.decodeIfPresent(String.self, forKey: .reasoningEffort) {
            let trimmed = effort.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let valid: Set<String> = ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
            self.reasoningEffort = valid.contains(trimmed) ? trimmed : nil
        } else {
            self.reasoningEffort = nil
        }
    }
}
