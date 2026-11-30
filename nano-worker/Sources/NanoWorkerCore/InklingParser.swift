import Foundation
import RewriterKit

/// Parses `nano detokenize --special` output from `thinkingmachines/Inkling-2-Mini`
/// into visible text, optional reasoning (`<|content_thinking|>`), and validated
/// OpenAI `tool_calls` (`NAME<|content_invoke_tool_json|>{"name":"NAME","args":{...}}`).
public enum InklingParser {
    public struct Parsed: Sendable, Equatable {
        public let text: String
        public let reasoning: String?
        public let toolCalls: [Conversation.ToolCallWire]
        public let finishReason: String
    }

    private static let messageModel = "<|message_model|>"
    private static let endMessage = "<|end_message|>"
    private static let contentThinking = "<|content_thinking|>"
    private static let contentText = "<|content_text|>"
    private static let invokeToolJSON = "<|content_invoke_tool_json|>"
    private static let samplingEnd = "<|content_model_end_sampling|>"

    public static func parse(
        specialText: String,
        declaredTools: Set<String>,
        stoppedByEOS: Bool
    ) -> Parsed {
        let stripped = specialText.replacingOccurrences(of: samplingEnd, with: "")

        // Split on `<|message_model|>` blocks.
        let rawParts = stripped.components(separatedBy: messageModel)
        var visibleParts: [String] = []
        var reasoningParts: [String] = []
        var calls: [Conversation.ToolCallWire] = []
        var hadInvalidCall = false

        for part in rawParts {
            guard !part.isEmpty else { continue }
            let isClosed = part.hasSuffix(endMessage)
            let body: String
            if isClosed {
                body = String(part.dropLast(endMessage.count))
            } else {
                // Length-truncated trailing block: salvage thinking/text cleanly, never execute partial tool calls.
                body = part
            }

            if body.hasPrefix(contentThinking) {
                let text = String(body.dropFirst(contentThinking.count))
                if !text.isEmpty { reasoningParts.append(text) }
            } else if body.hasPrefix(contentText) {
                let text = String(body.dropFirst(contentText.count))
                if !text.isEmpty { visibleParts.append(text) }
            } else if let range = body.range(of: invokeToolJSON) {
                guard stoppedByEOS, isClosed else {
                    // Never execute a length-truncated or unclosed tool call.
                    hadInvalidCall = true
                    continue
                }
                let toolName = String(body[..<range.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
                let rawJSON = String(body[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if let wire = validateToolCall(
                    toolName: toolName,
                    rawJSON: rawJSON,
                    declaredTools: declaredTools,
                    index: calls.count
                ) {
                    calls.append(wire)
                } else {
                    hadInvalidCall = true
                    visibleParts.append(body)
                }
            } else if !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                // Unexpected unlabelled segment — surface as plain text rather than silently dropping.
                visibleParts.append(body)
            }
        }

        // Fail closed on tool execution if any tool call in the turn was malformed or undeclared.
        if hadInvalidCall {
            calls.removeAll()
        }

        let visible = visibleParts.joined()
        let reasoning = reasoningParts.joined()
        let finishReason: String
        if !stoppedByEOS {
            finishReason = "length"
        } else if !calls.isEmpty {
            finishReason = "tool_calls"
        } else {
            finishReason = "stop"
        }

        return Parsed(
            text: visible,
            reasoning: reasoning.isEmpty ? nil : reasoning,
            toolCalls: calls,
            finishReason: finishReason
        )
    }

    private static func validateToolCall(
        toolName: String,
        rawJSON: String,
        declaredTools: Set<String>,
        index: Int
    ) -> Conversation.ToolCallWire? {
        guard !toolName.isEmpty, declaredTools.contains(toolName) else { return nil }
        guard let data = rawJSON.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              Set(obj.keys) == ["name", "args"],
              let jsonName = obj["name"] as? String,
              jsonName == toolName,
              let args = obj["args"] as? [String: Any],
              let argsData = try? JSONSerialization.data(withJSONObject: args, options: [.sortedKeys, .withoutEscapingSlashes]),
              let argsString = String(data: argsData, encoding: .utf8)
        else {
            return nil
        }
        return Conversation.ToolCallWire(
            id: "call_\(index)",
            type: "function",
            function: .init(name: toolName, arguments: argsString)
        )
    }
}
