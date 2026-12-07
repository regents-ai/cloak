import CloakChat
import CloakSupervisor
import Foundation

public enum LocalOpenAIRequest {
    public static func parse(from body: Data, supportsVision: Bool = false, supportsTools: Bool = false) -> (model: String?, messages: [LocalMessage], toolsJSON: String?) {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else { return (nil, [.user("")], nil) }
        let model = root["model"] as? String
        let rawMessages = root["messages"] as? [[String: Any]] ?? []
        let toolsJSON: String? = {
            guard supportsTools, let raw = root["tools"] as? [[String: Any]], !raw.isEmpty,
                  let data = try? JSONSerialization.data(withJSONObject: raw, options: [.withoutEscapingSlashes]),
                  data.count <= (256 << 10) else { return nil }
            return String(data: data, encoding: .utf8)
        }()

        let hasStructured = supportsTools && (toolsJSON != nil || rawMessages.contains {
            ($0["role"] as? String ?? "").lowercased() == "tool" || ($0["tool_calls"] as? [[String: Any]])?.isEmpty == false
        })

        var systemParts: [String] = []
        if hasStructured {
            var out: [LocalMessage] = []
            for item in rawMessages {
                let role = (item["role"] as? String ?? "user").lowercased()
                let (chunks, imgs) = extractParts(from: item, supportsVision: supportsVision)
                let text = chunks.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                switch role {
                case "system", "developer":
                    if !text.isEmpty { systemParts.append(text) }
                case "assistant":
                    let thinking = (item["reasoning_content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                    let calls: [LocalToolCall] = (item["tool_calls"] as? [[String: Any]] ?? []).enumerated().compactMap { idx, call in
                        let fn = call["function"] as? [String: Any]
                        guard let name = (fn?["name"] as? String) ?? (call["name"] as? String), !name.isEmpty else { return nil }
                        let id = (call["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "call_\(idx)"
                        let args: String = (fn?["arguments"] as? String)
                            ?? (fn?["arguments"] as? [String: Any]).flatMap { try? JSONSerialization.data(withJSONObject: $0) }.flatMap { String(data: $0, encoding: .utf8) }
                            ?? "{}"
                        return LocalToolCall(id: id, name: name, argumentsJSON: args)
                    }
                    if !text.isEmpty || !calls.isEmpty { out.append(.assistant(text, thinking: thinking, toolCalls: calls)) }
                case "tool":
                    out.append(.tool(text, toolCallID: (item["tool_call_id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "call_0"))
                default:
                    if !text.isEmpty || !imgs.isEmpty { out.append(.user(text, images: Array(imgs.prefix(4)))) }
                }
            }
            if !systemParts.isEmpty { out.insert(.system(systemParts.joined(separator: "\n\n")), at: 0) }
            if out.isEmpty || (out.last?.role != "user" && out.last?.role != "tool") { out.append(.user("Continue.")) }
            return (model, out, toolsJSON)
        }

        var normalized: [(role: String, text: String, thinking: String?, images: [Data])] = []
        for item in rawMessages {
            let role = (item["role"] as? String ?? "user").lowercased()
            var (chunks, imgs) = extractParts(from: item, supportsVision: supportsVision)
            if role == "assistant", let calls = item["tool_calls"] as? [[String: Any]] {
                for c in calls {
                    let fn = c["function"] as? [String: Any]
                    chunks.append("[tool_call \((fn?["name"] as? String) ?? (c["name"] as? String) ?? "tool")(\((fn?["arguments"] as? String) ?? ""))]")
                }
            }
            var trimmed = chunks.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if role == "tool", !trimmed.isEmpty { trimmed = "[tool_result\((item["tool_call_id"] as? String).map { " \($0)" } ?? "")]: \(trimmed)" }
            guard !trimmed.isEmpty || !imgs.isEmpty else { continue }
            if role == "system" || role == "developer" { if !trimmed.isEmpty { systemParts.append(trimmed) }; continue }
            let mapped = role == "assistant" ? "assistant" : "user"
            let rawThink = mapped == "assistant" ? (item["reasoning_content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) : nil
            let think = (rawThink?.isEmpty == false) ? rawThink : nil
            let uImgs = mapped == "user" ? imgs : []
            if let last = normalized.last, last.role == mapped {
                if !trimmed.isEmpty { normalized[normalized.count - 1].text = last.text.isEmpty ? trimmed : last.text + "\n\n" + trimmed }
                if let think { normalized[normalized.count - 1].thinking = last.thinking.map { $0 + "\n\n" + think } ?? think }
                if !uImgs.isEmpty { normalized[normalized.count - 1].images.append(contentsOf: uImgs) }
            } else {
                normalized.append((mapped, trimmed, think, uImgs))
            }
        }
        if !systemParts.isEmpty {
            let prefix = systemParts.joined(separator: "\n\n")
            if normalized.first?.role == "user" { normalized[0].text = prefix + "\n\n" + normalized[0].text }
            else { normalized.insert(("user", prefix, nil, []), at: 0) }
        }
        if normalized.isEmpty { normalized.append(("user", "Hello", nil, [])) }
        else {
            if normalized.first?.role != "user" { normalized.insert(("user", "Continue.", nil, []), at: 0) }
            if normalized.last?.role != "user" { normalized.append(("user", "Continue.", nil, [])) }
        }
        return (model, normalized.map { $0.role == "assistant" ? .assistant($0.text, thinking: $0.thinking) : .user($0.text, images: Array($0.images.prefix(4))) }, nil)
    }

    private static func extractParts(from item: [String: Any], supportsVision: Bool) -> ([String], [Data]) {
        var chunks: [String] = []; var imgs: [Data] = []
        if let s = item["content"] as? String {
            let t = s.trimmingCharacters(in: .whitespacesAndNewlines); if !t.isEmpty { chunks.append(t) }
        } else if let parts = item["content"] as? [[String: Any]] {
            for part in parts {
                if let t = part["text"] as? String {
                    let c = t.trimmingCharacters(in: .whitespacesAndNewlines); if !c.isEmpty { chunks.append(c) }
                } else if (part["type"] as? String)?.contains("image") == true {
                    if supportsVision, imgs.count < 4,
                       let raw = (part["image_url"] as? [String: Any])?["url"] as? String,
                       raw.hasPrefix("data:image/"), let m = raw.range(of: ";base64,"),
                       let dec = Data(base64Encoded: String(raw[m.upperBound...])),
                       !dec.isEmpty, dec.count <= LocalAttachment.maxVisionImageBytes {
                        imgs.append(dec)
                    } else if !supportsVision {
                        chunks.append("[image omitted: active local model is text-only]")
                    }
                }
            }
        }
        return (chunks, imgs)
    }
}
