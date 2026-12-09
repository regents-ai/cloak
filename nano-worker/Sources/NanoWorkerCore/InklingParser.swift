import Foundation
import RewriterKit

/// Parses `nano detokenize --special` output into visible text, reasoning, and validated OpenAI tool calls.
public enum InklingParser {
    public struct Parsed: Sendable, Equatable {
        public let text: String; public let reasoning: String?
        public let toolCalls: [Conversation.ToolCallWire]; public let finishReason: String
    }

    private static let messageModel = "<|message_model|>", endMessage = "<|end_message|>"
    private static let contentThinking = "<|content_thinking|>", contentText = "<|content_text|>"
    private static let invokeToolJSON = "<|content_invoke_tool_json|>", samplingEnd = "<|content_model_end_sampling|>"

    public static func parse(specialText: String, declaredTools: Set<String>, stoppedByEOS: Bool) -> Parsed {
        var visibleParts: [String] = [], reasoningParts: [String] = [], calls: [Conversation.ToolCallWire] = []
        var hadInvalidCall = false
        for part in specialText.replacingOccurrences(of: samplingEnd, with: "").components(separatedBy: messageModel) where !part.isEmpty {
            let isClosed = part.hasSuffix(endMessage)
            let body = isClosed ? String(part.dropLast(endMessage.count)) : part
            if body.hasPrefix(contentThinking) {
                let t = String(body.dropFirst(contentThinking.count)); if !t.isEmpty { reasoningParts.append(t) }
            } else if body.hasPrefix(contentText) {
                let t = String(body.dropFirst(contentText.count)); if !t.isEmpty { visibleParts.append(t) }
            } else if let range = body.range(of: invokeToolJSON) {
                guard stoppedByEOS, isClosed else { hadInvalidCall = true; continue }
                let name = String(body[..<range.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
                let rawJSON = String(body[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if let wire = validateToolCall(toolName: name, rawJSON: rawJSON, declaredTools: declaredTools, index: calls.count) {
                    calls.append(wire)
                } else { hadInvalidCall = true; visibleParts.append(body) }
            } else if !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                visibleParts.append(body)
            }
        }
        if hadInvalidCall { calls.removeAll() }
        let reasoning = reasoningParts.joined()
        return Parsed(
            text: visibleParts.joined(), reasoning: reasoning.isEmpty ? nil : reasoning, toolCalls: calls,
            finishReason: !stoppedByEOS ? "length" : (!calls.isEmpty ? "tool_calls" : "stop")
        )
    }

    private static func validateToolCall(toolName: String, rawJSON: String, declaredTools: Set<String>, index: Int) -> Conversation.ToolCallWire? {
        guard !toolName.isEmpty, declaredTools.contains(toolName), let data = rawJSON.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any], Set(obj.keys) == ["name", "args"],
              (obj["name"] as? String) == toolName, let args = obj["args"] as? [String: Any],
              let argsData = try? JSONSerialization.data(withJSONObject: args, options: [.sortedKeys, .withoutEscapingSlashes]),
              let argsString = String(data: argsData, encoding: .utf8) else { return nil }
        let callID = "call_\(UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(16))_\(index)"
        return Conversation.ToolCallWire(id: callID, type: "function", function: .init(name: toolName, arguments: argsString))
    }
}
