import AppKit
import CloakChat
import CloakDoor
import CloakSupervisor

/// The door Connected Apps send through.
extension AppDelegate {
    /// Opens the door while Cloak is Running (or while the default rail OR any
    /// connected app's configured route is an allowed no-VM rail), or moves it
    /// to a new port, and closes it otherwise.
    func turnDoor() {
        let settings = AppSettings.standard
        let profile = settings.securityProfile
        let isNoVMRoute: (Door.MacRoute) -> Bool = { route in
            guard AppSettings.doorRouteRefusal(for: route, in: .standard) == nil else { return false }
            switch route {
            case .local: return true
            case .near: return !settings.nearTor
            case .venice: return !settings.tokenTor
            case .tempo, .zkapi: return false
            }
        }
        let defaultNoVMReady = isNoVMRoute(settings.doorPayment.macRoute)
        let appNoVMReady = door.apps.contains { app in
            guard !app.policy.isPaused else { return false }
            let primary = door.effectiveRoute(for: app)
            return isNoVMRoute(primary) || app.policy.allowedAlternatives.contains(where: isNoVMRoute)
        }
        let shouldOpen = supervisor.phase.state != .stopping
            && (supervisor.phase == .running || defaultNoVMReady || appNoVMReady || !profile.allowsAnyCloud)
        doorTurn = Task { [door, last = doorTurn] in
            await last?.value
            if shouldOpen { await door.open() } else { await door.close() }
        }
    }

    /// Converts an OpenAI Chat Completions JSON request into `LocalMessage`s for Cloak's
    /// sandboxed local workers. Preserves base64 images when `supportsVision == true`, and
    /// preserves native `system` / `assistant.tool_calls` / `tool` turns + OpenAI `tools` JSON
    /// when `supportsTools == true` (for `cloak-worker-vmlx` tool-calling Connected Apps).
    nonisolated static func parseOpenAILocalMessages(
        from body: Data,
        supportsVision: Bool = false,
        supportsTools: Bool = false
    ) -> (model: String?, messages: [LocalMessage], toolsJSON: String?) {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            return (nil, [.user("")], nil)
        }
        let model = root["model"] as? String
        let rawMessages = root["messages"] as? [[String: Any]] ?? []
        let toolsJSON: String? = {
            guard supportsTools,
                let rawTools = root["tools"] as? [[String: Any]], !rawTools.isEmpty,
                let data = try? JSONSerialization.data(withJSONObject: rawTools, options: [.withoutEscapingSlashes]),
                data.count <= (256 << 10)
            else { return nil }
            return String(data: data, encoding: .utf8)
        }()

        // Native structured path for vmlx tool-calling conversations.
        let hasStructuredTurns = supportsTools && (
            toolsJSON != nil
                || rawMessages.contains {
                    let r = ($0["role"] as? String ?? "").lowercased()
                    return r == "tool" || ($0["tool_calls"] as? [[String: Any]])?.isEmpty == false
                }
        )
        if hasStructuredTurns {
            var systemParts: [String] = []
            var out: [LocalMessage] = []
            for item in rawMessages {
                let role = (item["role"] as? String ?? "user").lowercased()
                var chunks: [String] = []
                var messageImages: [Data] = []
                if let s = item["content"] as? String {
                    let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !t.isEmpty { chunks.append(t) }
                } else if let parts = item["content"] as? [[String: Any]] {
                    for part in parts {
                        if let t = part["text"] as? String {
                            let cleaned = t.trimmingCharacters(in: .whitespacesAndNewlines)
                            if !cleaned.isEmpty { chunks.append(cleaned) }
                        } else if let kind = part["type"] as? String, kind.contains("image") {
                            if supportsVision,
                                messageImages.count < 4,
                                let imageURLObj = part["image_url"] as? [String: Any],
                                let rawURL = imageURLObj["url"] as? String,
                                let marker = rawURL.range(of: ";base64,"),
                                rawURL.hasPrefix("data:image/"),
                                let decoded = Data(base64Encoded: String(rawURL[marker.upperBound...])),
                                !decoded.isEmpty, decoded.count <= LocalAttachment.maxVisionImageBytes
                            {
                                messageImages.append(decoded)
                            } else if !supportsVision {
                                chunks.append("[image omitted: active local model is text-only]")
                            }
                        }
                    }
                }
                let text = chunks.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                switch role {
                case "system", "developer":
                    if !text.isEmpty { systemParts.append(text) }
                case "assistant":
                    let thinking = (item["reasoning_content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                    let calls: [LocalToolCall] = (item["tool_calls"] as? [[String: Any]] ?? []).enumerated().compactMap { idx, call in
                        let fn = call["function"] as? [String: Any]
                        guard let name = (fn?["name"] as? String) ?? (call["name"] as? String), !name.isEmpty else {
                            return nil
                        }
                        let id = (call["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "call_\(idx)"
                        let args: String
                        if let s = fn?["arguments"] as? String {
                            args = s
                        } else if let dict = fn?["arguments"] as? [String: Any],
                            let data = try? JSONSerialization.data(withJSONObject: dict),
                            let s = String(data: data, encoding: .utf8)
                        {
                            args = s
                        } else {
                            args = "{}"
                        }
                        return LocalToolCall(id: id, name: name, argumentsJSON: args)
                    }
                    if !text.isEmpty || !calls.isEmpty {
                        out.append(.assistant(text, thinking: thinking, toolCalls: calls))
                    }
                case "tool":
                    let callID = (item["tool_call_id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "call_0"
                    out.append(.tool(text, toolCallID: callID))
                default:
                    if !text.isEmpty || !messageImages.isEmpty {
                        out.append(.user(text, images: Array(messageImages.prefix(4))))
                    }
                }
            }
            if !systemParts.isEmpty {
                out.insert(.system(systemParts.joined(separator: "\n\n")), at: 0)
            }
            if out.isEmpty || (out.last?.role != "user" && out.last?.role != "tool") {
                out.append(.user("Continue."))
            }
            return (model, out, toolsJSON)
        }

        var systemParts: [String] = []
        var normalized: [(role: String, text: String, thinking: String?, images: [Data])] = []

        for item in rawMessages {
            let role = (item["role"] as? String ?? "user").lowercased()
            var chunks: [String] = []
            var messageImages: [Data] = []
            if let s = item["content"] as? String {
                let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
                if !t.isEmpty { chunks.append(t) }
            } else if let parts = item["content"] as? [[String: Any]] {
                for part in parts {
                    if let t = part["text"] as? String {
                        let cleaned = t.trimmingCharacters(in: .whitespacesAndNewlines)
                        if !cleaned.isEmpty { chunks.append(cleaned) }
                    } else if let kind = part["type"] as? String, kind.contains("image") {
                        if supportsVision,
                            messageImages.count < 4,
                            let imageURLObj = part["image_url"] as? [String: Any],
                            let rawURL = imageURLObj["url"] as? String,
                            let marker = rawURL.range(of: ";base64,"),
                            rawURL.hasPrefix("data:image/"),
                            let decoded = Data(base64Encoded: String(rawURL[marker.upperBound...])),
                            !decoded.isEmpty, decoded.count <= LocalAttachment.maxVisionImageBytes
                        {
                            messageImages.append(decoded)
                        } else if !supportsVision {
                            chunks.append("[image omitted: active local model is text-only]")
                        }
                    }
                }
            }
            if role == "assistant", let toolCalls = item["tool_calls"] as? [[String: Any]], !toolCalls.isEmpty {
                for call in toolCalls {
                    let fn = call["function"] as? [String: Any]
                    let name = (fn?["name"] as? String) ?? (call["name"] as? String) ?? "tool"
                    let args = (fn?["arguments"] as? String) ?? ""
                    chunks.append("[tool_call \(name)(\(args))]")
                }
            }
            var trimmed = chunks.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if role == "tool", !trimmed.isEmpty {
                let callID = (item["tool_call_id"] as? String).map { " \($0)" } ?? ""
                trimmed = "[tool_result\(callID)]: \(trimmed)"
            }
            guard !trimmed.isEmpty || !messageImages.isEmpty else { continue }
            if role == "system" || role == "developer" {
                if !trimmed.isEmpty { systemParts.append(trimmed) }
                continue
            }
            let mappedRole = (role == "assistant") ? "assistant" : "user"
            let thinking = mappedRole == "assistant"
                ? (item["reasoning_content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                : nil
            let nonEmptyThinking = (thinking?.isEmpty == false) ? thinking : nil
            let userImages = mappedRole == "user" ? messageImages : []
            if let last = normalized.last, last.role == mappedRole {
                if !trimmed.isEmpty {
                    normalized[normalized.count - 1].text = normalized[normalized.count - 1].text.isEmpty
                        ? trimmed
                        : normalized[normalized.count - 1].text + "\n\n" + trimmed
                }
                if let nonEmptyThinking {
                    let existing = normalized[normalized.count - 1].thinking
                    normalized[normalized.count - 1].thinking = existing.map { $0 + "\n\n" + nonEmptyThinking } ?? nonEmptyThinking
                }
                if !userImages.isEmpty {
                    normalized[normalized.count - 1].images.append(contentsOf: userImages)
                }
            } else {
                normalized.append((mappedRole, trimmed, nonEmptyThinking, userImages))
            }
        }

        if !systemParts.isEmpty {
            let prefix = systemParts.joined(separator: "\n\n")
            if normalized.first?.role == "user" {
                normalized[0].text = prefix + "\n\n" + normalized[0].text
            } else {
                normalized.insert(("user", prefix, nil, []), at: 0)
            }
        }
        if normalized.isEmpty {
            normalized.append(("user", "Hello", nil, []))
        } else {
            if normalized.first?.role != "user" {
                normalized.insert(("user", "Continue.", nil, []), at: 0)
            }
            if normalized.last?.role != "user" {
                normalized.append(("user", "Continue.", nil, []))
            }
        }
        let localMessages: [LocalMessage] = normalized.map { entry in
            entry.role == "assistant"
                ? .assistant(entry.text, thinking: entry.thinking)
                : .user(entry.text, images: Array(entry.images.prefix(4)))
        }
        return (model, localMessages, nil)
    }
}
