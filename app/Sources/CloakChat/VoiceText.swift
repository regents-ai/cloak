import Foundation

public enum VoiceText {
    private static let rules: [(String, String)] = [
        (#"(?s)<think>.*?</think>"#, " "), (#"(?s)```[^\n]*\n?.*?```"#, " Code block omitted. "),
        (#"!\[([^\]]*)\]\([^\)]+\)"#, "$1"), (#"\[([^\]]+)\]\([^\)]+\)"#, "$1"),
        (#"https?://\S+"#, "link"), (#"`([^`]+)`"#, "$1"),
        (#"(?m)^\s{0,3}#{1,6}\s+"#, ""), (#"(?m)^\s*>\s?"#, ""), (#"(?m)^\s*[-*+]\s+"#, ""),
        (#"(?m)^\s*([-*_]){3,}\s*$"#, " "),
        (#"\*\*([^\*]+)\*\*"#, "$1"), (#"__([^_]+)__"#, "$1"), (#"~~([^~]+)~~"#, "$1"),
        (#"(?<!\w)\*([^\*\n]+)\*(?!\w)"#, "$1"), (#"(?<!\w)_([^_\n]+)_(?!\w)"#, "$1"),
        (#"\s*\n+\s*"#, ". "), (#"\.\s*\."#, "."), (#"[ \t]{2,}"#, " "),
    ]

    public static func spoken(from markdown: String) -> String {
        var text = markdown
        for (pattern, template) in rules {
            if let regex = try? NSRegularExpression(pattern: pattern) {
                text = regex.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: template)
            }
        }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public static func merge(prefix: String, transcript: String) -> String {
        let cleaned = transcript.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { return prefix }
        guard !prefix.isEmpty else { return cleaned }
        return (prefix.last?.isWhitespace == true || prefix.last?.isNewline == true) ? prefix + cleaned : prefix + " " + cleaned
    }
}
