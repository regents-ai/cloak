import Foundation
import RewriterKit

/// Renders a `RewriterKit.Conversation` into Inkling-2-Mini's prompt format and collects attached image data URIs.
public enum InklingTemplate {
    public struct Rendered: Sendable, Equatable {
        public let prompt: String
        public let imageDataURIs: [String]
        public let declaredToolNames: Set<String>
    }

    public static let effortMap: [String: String] = [
        "none": "0", "minimal": "0.1", "low": "0.2", "medium": "0.7", "high": "0.9", "xhigh": "0.99", "max": "0.99",
    ]

    public static func render(messages: [Conversation.Message], reasoningEffort: String?, toolsJSON: String?) -> Rendered {
        var (out, declaredNames) = renderToolsBlock(toolsJSON)
        var imageURIs: [String] = []
        var toolNameByID: [String: String] = [:]
        for msg in messages where msg.role == "assistant" {
            for call in msg.toolCalls ?? [] { toolNameByID[call.id] = call.function.name }
        }
        let effort = effortMap[(reasoningEffort ?? "medium").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()] ?? "0.7"
        let effortBlock = "<|message_system|><|content_text|>Thinking effort level: \(effort)<|end_message|>"
        var effortEmitted = false

        for msg in messages {
            if !effortEmitted, msg.role != "system" { out += effortBlock; effortEmitted = true }
            let roleToken: String
            switch msg.role {
            case "system": roleToken = "<|message_system|>"
            case "user": roleToken = "<|message_user|>"
            case "assistant": roleToken = "<|message_model|>"
            case "tool": roleToken = "<|message_tool|>\(msg.toolCallId.flatMap { toolNameByID[$0] } ?? "")"
            default: continue
            }
            if msg.role == "assistant", let r = msg.reasoningContent, !r.isEmpty {
                out += "\(roleToken)<|content_thinking|>\(r)<|end_message|>"
            }
            if msg.role == "user", let images = msg.images, !images.isEmpty {
                for raw in images {
                    imageURIs.append(normalizeImageDataURI(raw))
                    out += "\(roleToken)<|content_image|><|unused_200054|><|end_message|>"
                }
            }
            let hasSpecial = msg.role == "assistant" && (!(msg.toolCalls ?? []).isEmpty || !(msg.reasoningContent ?? "").isEmpty)
            if !msg.content.isEmpty || !hasSpecial { out += "\(roleToken)<|content_text|>\(msg.content)<|end_message|>" }
            if msg.role == "assistant", let calls = msg.toolCalls, !calls.isEmpty {
                for call in calls {
                    let nameJSON = (try? JSONEncoder().encode(call.function.name)).flatMap { String(data: $0, encoding: .utf8) } ?? "\"\(call.function.name)\""
                    out += "<|message_model|>\(call.function.name)<|content_invoke_tool_json|>{\"name\":\(nameJSON),\"args\":\(canonicalJSONObject(call.function.arguments))}<|end_message|>"
                }
            }
            if msg.role == "assistant" { out += "<|content_model_end_sampling|>" }
        }
        if !effortEmitted { out += effortBlock }
        return Rendered(prompt: out, imageDataURIs: imageURIs, declaredToolNames: declaredNames)
    }

    public static func normalizeImageDataURI(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("data:") { return trimmed }
        var mime = "image/jpeg"
        if let sample = Data(base64Encoded: String(trimmed.prefix(32)), options: .ignoreUnknownCharacters), sample.count >= 4 {
            let b = [UInt8](sample)
            if b[0] == 0x89, b[1] == 0x50, b[2] == 0x4E, b[3] == 0x47 { mime = "image/png" }
            else if b[0] == 0x52, b[1] == 0x49, b[2] == 0x46, b[3] == 0x46 { mime = "image/webp" }
            else if b[0] == 0x47, b[1] == 0x49, b[2] == 0x46 { mime = "image/gif" }
        }
        return "data:\(mime);base64,\(trimmed)"
    }

    private static func renderToolsBlock(_ toolsJSON: String?) -> (String, Set<String>) {
        guard let raw = toolsJSON, !raw.isEmpty, let data = raw.data(using: .utf8),
              let arr = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]], !arr.isEmpty else { return ("", []) }
        var specs: [[String: Any]] = [], names: Set<String> = []
        for tool in arr {
            let fn = (tool["function"] as? [String: Any]) ?? tool
            guard let name = fn["name"] as? String, !name.isEmpty else { continue }
            names.insert(name)
            specs.append(["description": (fn["description"] as? String) ?? "", "name": name, "parameters": fn["parameters"] ?? [String: Any](), "type": (tool["type"] as? String) ?? "function"])
        }
        guard !specs.isEmpty, let encoded = try? JSONSerialization.data(withJSONObject: specs, options: [.sortedKeys, .withoutEscapingSlashes]),
              let jsonStr = String(data: encoded, encoding: .utf8) else { return ("", []) }
        return ("<|message_system|>tool_declare<|content_xml|>\(jsonStr)<|end_message|>", names)
    }

    private static func canonicalJSONObject(_ raw: String) -> String {
        guard let data = raw.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let enc = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys, .withoutEscapingSlashes]),
              let str = String(data: enc, encoding: .utf8) else { return "{}" }
        return str
    }
}
