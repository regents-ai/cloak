import Foundation

public enum LocalLibraryGrounding {
    public static let defaultMaxPassages = 6
    public static let defaultMaxTotalCharacters = 7_200

    public static func boundedPassages(
        from hits: [LocalFolderRAGHit], maxCount: Int = defaultMaxPassages, maxTotalCharacters: Int = defaultMaxTotalCharacters
    ) -> [LocalFolderRAGHit] {
        guard !hits.isEmpty, maxCount > 0 else { return [] }
        var out: [LocalFolderRAGHit] = [], totalChars = 0
        for hit in hits {
            if out.count >= maxCount { break }
            let cost = hit.formattedHeader.count + hit.passage.count + 16
            if !out.isEmpty && totalChars + cost > maxTotalCharacters { break }
            out.append(hit); totalChars += cost
        }
        return out
    }

    private static func numberedPassages(_ hits: [LocalFolderRAGHit]) -> String {
        hits.enumerated().map { "[\($0 + 1)] \($1.formattedHeader)\n\($1.passage)" }.joined(separator: "\n\n")
    }

    public static func synthesisPrompt(question: String, hits: [LocalFolderRAGHit]) -> String {
        """
        Answer the question using only the verified local passages below.
        Cite every factual claim inline with bracketed numbers like [1] or [2] matching the passage numbers.
        If the passages do not contain enough information to answer, state what is missing rather than guessing.
        Keep the answer concise and direct.

        Question:
        \(question)

        Passages:
        \(numberedPassages(hits))
        """
    }

    public static func selectionPrompt(question: String, hits: [LocalFolderRAGHit]) -> String {
        """
        Which numbered passages directly answer the request below?
        Reply only with comma-separated 1-based numbers such as "1" or "1, 3", or "NONE" if none answer it.

        Request:
        \(question)

        Passages:
        \(numberedPassages(hits))
        """
    }

    public static func extractCitationIndices(from text: String, upperBound: Int) -> [Int] {
        guard upperBound >= 1, let regex = try? NSRegularExpression(pattern: #"\[([0-9,\s]+)\]"#) else { return [] }
        let ns = text as NSString
        var seen: Set<Int> = [], ordered: [Int] = []
        for match in regex.matches(in: text, range: NSRange(location: 0, length: ns.length)) where match.numberOfRanges > 1 {
            for part in ns.substring(with: match.range(at: 1)).split(whereSeparator: { $0 == "," || $0.isWhitespace }) {
                if let idx = Int(part), (1...upperBound).contains(idx), seen.insert(idx).inserted { ordered.append(idx) }
            }
        }
        return ordered
    }

    public static func parseSelectionIndices(from reply: String, upperBound: Int) -> [Int] {
        let trimmed = reply.trimmingCharacters(in: .whitespacesAndNewlines)
        guard upperBound >= 1, !trimmed.isEmpty, trimmed.uppercased() != "NONE" else { return [] }
        var seen: Set<Int> = [], ordered: [Int] = []
        for token in trimmed.components(separatedBy: CharacterSet.decimalDigits.inverted) where !token.isEmpty {
            if let value = Int(token), (1...upperBound).contains(value), seen.insert(value).inserted { ordered.append(value) }
        }
        return ordered
    }
}
