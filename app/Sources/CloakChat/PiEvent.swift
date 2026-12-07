import Foundation

public enum PiEvent: Sendable, Equatable {
    case step(Step), answer(String), failure(String?)

    public init?(line: Data) {
        guard let event = try? JSONSerialization.jsonObject(with: line) as? [String: Any] else { return nil }
        switch event["type"] as? String {
        case "tool_execution_start":
            guard let tool = event["toolName"] as? String else { return nil }
            let args = event["args"] as? [String: Any]
            let detail: String? = switch tool {
            case "bash": args?["command"] as? String
            case "read", "edit", "write": args?["path"] as? String
            default: nil
            }
            self = .step(Step(tool: tool, detail: detail))
        case "message_end":
            guard let msg = event["message"] as? [String: Any], msg["role"] as? String == "assistant" else { return nil }
            switch msg["stopReason"] as? String {
            case "stop", "length":
                let blocks = msg["content"] as? [[String: Any]] ?? []
                self = .answer(blocks.compactMap { $0["type"] as? String == "text" ? $0["text"] as? String : nil }.joined(separator: "\n"))
            case "error", "aborted":
                self = .failure((msg["errorMessage"] as? String).flatMap(Self.sentence))
            default: return nil
            }
        default: return nil
        }
    }

    static func sentence(_ error: String) -> String? {
        guard let match = error.wholeMatch(of: /\d{3}: (\{.*\})/.dotMatchesNewlines()),
              let obj = try? JSONSerialization.jsonObject(with: Data(match.output.1.utf8)) as? [String: Any],
              let message = obj["message"] as? String else { return nil }
        return message
    }
}
