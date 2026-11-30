import Foundation
import RewriterKit

/// Renders a `RewriterKit.Conversation` into the exact prompt format expected by
/// `thinkingmachines/Inkling-2-Mini`'s `chat_template.jinja` and collects any
/// attached images as data URIs for `nano session`'s native Metal vision encoder.
public enum InklingTemplate {
    public struct Rendered: Sendable, Equatable {
        /// Exact rendered prompt text including Inkling special tokens.
        public let prompt: String
        /// Ordered `data:<mime>;base64,...` image URIs corresponding 1:1 with
        /// each `<|unused_200054|>` placeholder in `prompt`.
        public let imageDataURIs: [String]
        /// Allowed tool function names declared in `tools_json` (for output validation).
        public let declaredToolNames: Set<String>
    }

    public static let effortMap: [String: String] = [
        "none": "0",
        "minimal": "0.1",
        "low": "0.2",
        "medium": "0.7",
        "high": "0.9",
        "xhigh": "0.99",
        "max": "0.99",
    ]

    public static func render(
        messages: [Conversation.Message],
        reasoningEffort: String?,
        toolsJSON: String?
    ) -> Rendered {
        var out = ""
        var imageURIs: [String] = []

        // 1. Optional OpenAI `tools` declaration block matching `chat_template.jinja`.
        let (toolsBlock, declaredNames) = renderToolsBlock(toolsJSON)
        if !toolsBlock.isEmpty {
            out += toolsBlock
        }

        // 2. Map tool_call_id -> function name from prior assistant turns for `tool` messages.
        var toolNameByID: [String: String] = [:]
        for message in messages where message.role == "assistant" {
            for call in message.toolCalls ?? [] {
                toolNameByID[call.id] = call.function.name
            }
        }

        let effortValue = effortMap[(reasoningEffort ?? "medium").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()] ?? "0.7"
        let effortBlock = "<|message_system|><|content_text|>Thinking effort level: \(effortValue)<|end_message|>"
        var effortEmitted = false

        for message in messages {
            if !effortEmitted, message.role != "system" {
                out += effortBlock
                effortEmitted = true
            }

            let roleToken: String
            switch message.role {
            case "system": roleToken = "<|message_system|>"
            case "user": roleToken = "<|message_user|>"
            case "assistant": roleToken = "<|message_model|>"
            case "tool":
                let name = message.toolCallId.flatMap { toolNameByID[$0] } ?? ""
                roleToken = "<|message_tool|>\(name)"
            default:
                continue
            }

            if message.role == "assistant", let reasoning = message.reasoningContent, !reasoning.isEmpty {
                out += "\(roleToken)<|content_thinking|>\(reasoning)<|end_message|>"
            }

            // Images (user turns): emit `<|content_image|><|unused_200054|><|end_message|>`
            // in order before the text part, matching Inkling's multimodal chat template.
            if message.role == "user", let images = message.images, !images.isEmpty {
                for raw in images {
                    let uri = normalizeImageDataURI(raw)
                    imageURIs.append(uri)
                    out += "\(roleToken)<|content_image|><|unused_200054|><|end_message|>"
                }
            }

            let hasAssistantSpecial = message.role == "assistant"
                && (!(message.toolCalls ?? []).isEmpty || !(message.reasoningContent ?? "").isEmpty)
            if !message.content.isEmpty || !hasAssistantSpecial {
                out += "\(roleToken)<|content_text|>\(message.content)<|end_message|>"
            }

            if message.role == "assistant", let toolCalls = message.toolCalls, !toolCalls.isEmpty {
                for call in toolCalls {
                    let argsJSON = canonicalJSONObject(call.function.arguments)
                    let nameJSON = jsonStringLiteral(call.function.name)
                    out += "<|message_model|>\(call.function.name)<|content_invoke_tool_json|>{\"name\":\(nameJSON),\"args\":\(argsJSON)}<|end_message|>"
                }
            }

            if message.role == "assistant" {
                out += "<|content_model_end_sampling|>"
            }
        }

        if !effortEmitted {
            out += effortBlock
        }

        return Rendered(prompt: out, imageDataURIs: imageURIs, declaredToolNames: declaredNames)
    }

    /// Normalizes a raw base64 image string (or existing `data:` URI) into a `data:<mime>;base64,...` URI.
    public static func normalizeImageDataURI(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("data:") {
            return trimmed
        }
        let mime: String
        if let sample = Data(base64Encoded: String(trimmed.prefix(32)), options: .ignoreUnknownCharacters),
           sample.count >= 4
        {
            let b = [UInt8](sample)
            if b[0] == 0x89 && b[1] == 0x50 && b[2] == 0x4E && b[3] == 0x47 {
                mime = "image/png"
            } else if b[0] == 0x52 && b[1] == 0x49 && b[2] == 0x46 && b[3] == 0x46 {
                mime = "image/webp"
            } else if b[0] == 0x47 && b[1] == 0x49 && b[2] == 0x46 {
                mime = "image/gif"
            } else {
                mime = "image/jpeg"
            }
        } else {
            mime = "image/jpeg"
        }
        return "data:\(mime);base64,\(trimmed)"
    }

    private static func renderToolsBlock(_ toolsJSON: String?) -> (String, Set<String>) {
        guard let raw = toolsJSON, !raw.isEmpty,
              let data = raw.data(using: .utf8),
              let arr = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]],
              !arr.isEmpty
        else {
            return ("", [])
        }
        var specs: [[String: Any]] = []
        var names: Set<String> = []
        for tool in arr {
            let fn = (tool["function"] as? [String: Any]) ?? tool
            guard let name = fn["name"] as? String, !name.isEmpty else { continue }
            names.insert(name)
            let description = (fn["description"] as? String) ?? ""
            let parameters = fn["parameters"] ?? [String: Any]()
            let type = (tool["type"] as? String) ?? "function"
            specs.append([
                "description": description,
                "name": name,
                "parameters": parameters,
                "type": type,
            ])
        }
        guard !specs.isEmpty,
              let encoded = try? JSONSerialization.data(
                withJSONObject: specs,
                options: [.sortedKeys, .withoutEscapingSlashes]
              ),
              let jsonStr = String(data: encoded, encoding: .utf8)
        else {
            return ("", [])
        }
        return ("<|message_system|>tool_declare<|content_xml|>\(jsonStr)<|end_message|>", names)
    }

    private static func canonicalJSONObject(_ raw: String) -> String {
        guard let data = raw.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let encoded = try? JSONSerialization.data(
                withJSONObject: obj,
                options: [.sortedKeys, .withoutEscapingSlashes]
              ),
              let str = String(data: encoded, encoding: .utf8)
        else {
            return "{}"
        }
        return str
    }

    private static func jsonStringLiteral(_ value: String) -> String {
        guard let data = try? JSONEncoder().encode(value),
              let str = String(data: data, encoding: .utf8)
        else {
            return "\"\(value)\""
        }
        return str
    }
}
