import Foundation

/// Pure grounding, prompt-bounding, and citation-extraction helpers shared between
/// `Local AI & Data` (`WorkspaceAnswer`) and unit tests.
public enum LocalLibraryGrounding {
    public static let defaultMaxPassages = 6
    public static let defaultMaxTotalCharacters = 7_200

    /// Selects a context-safe prefix of verified hits, always preserving at least the top hit.
    public static func boundedPassages(
        from hits: [LocalFolderRAGHit],
        maxCount: Int = defaultMaxPassages,
        maxTotalCharacters: Int = defaultMaxTotalCharacters
    ) -> [LocalFolderRAGHit] {
        guard !hits.isEmpty, maxCount > 0 else { return [] }
        var out: [LocalFolderRAGHit] = []
        var totalChars = 0
        for hit in hits {
            if out.count >= maxCount { break }
            let cost = hit.formattedHeader.count + hit.passage.count + 16
            if !out.isEmpty && totalChars + cost > maxTotalCharacters { break }
            out.append(hit)
            totalChars += cost
        }
        return out
    }

    /// Builds a single-turn grounded synthesis prompt compatible with both `vmlx-swift`
    /// and `llama.cpp` conversation templates (neither requiring `.system` role nor tools).
    public static func synthesisPrompt(question: String, hits: [LocalFolderRAGHit]) -> String {
        let passages = hits.enumerated().map { idx, hit in
            "[\(idx + 1)] \(hit.formattedHeader)\n\(hit.passage)"
        }.joined(separator: "\n\n")
        return """
        Answer the question using only the verified local passages below.
        Cite every factual claim inline with bracketed numbers like [1] or [2] matching the passage numbers.
        If the passages do not contain enough information to answer, state what is missing rather than guessing.
        Keep the answer concise and direct.

        Question:
        \(question)

        Passages:
        \(passages)
        """
    }

    /// Builds a strict passage-selection prompt for models without tool calling (`llama.cpp`
    /// or slim builds without `cloak-workspace-agent`).
    public static func selectionPrompt(question: String, hits: [LocalFolderRAGHit]) -> String {
        let passages = hits.enumerated().map { idx, hit in
            "[\(idx + 1)] \(hit.formattedHeader)\n\(hit.passage)"
        }.joined(separator: "\n\n")
        return """
        Which numbered passages directly answer the request below?
        Reply only with comma-separated 1-based numbers such as "1" or "1, 3", or "NONE" if none answer it.

        Request:
        \(question)

        Passages:
        \(passages)
        """
    }

    /// Extracts valid 1-based citation indices referenced in `[1]`, `[2, 3]`, `[1][2]`, etc.,
    /// preserving first-seen order without duplicates.
    public static func extractCitationIndices(from text: String, upperBound: Int) -> [Int] {
        guard upperBound >= 1, let bracketRegex = try? NSRegularExpression(pattern: #"\[([0-9,\s]+)\]"#) else {
            return []
        }
        let ns = text as NSString
        let matches = bracketRegex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        var seen: Set<Int> = []
        var ordered: [Int] = []
        for match in matches where match.numberOfRanges > 1 {
            let inner = ns.substring(with: match.range(at: 1))
            for part in inner.split(whereSeparator: { $0 == "," || $0.isWhitespace }) {
                if let index = Int(part), index >= 1, index <= upperBound, seen.insert(index).inserted {
                    ordered.append(index)
                }
            }
        }
        return ordered
    }

    /// Parses comma/whitespace-separated 1-based passage numbers from a `selectionPrompt` reply.
    public static func parseSelectionIndices(from reply: String, upperBound: Int) -> [Int] {
        guard upperBound >= 1 else { return [] }
        let trimmed = reply.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.uppercased() != "NONE" else { return [] }
        var seen: Set<Int> = []
        var ordered: [Int] = []
        let tokens = trimmed.components(separatedBy: CharacterSet.decimalDigits.inverted)
        for token in tokens where !token.isEmpty {
            if let value = Int(token), value >= 1, value <= upperBound, seen.insert(value).inserted {
                ordered.append(value)
            }
        }
        return ordered
    }
}
