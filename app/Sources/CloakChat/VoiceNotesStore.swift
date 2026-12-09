import CloakControl
import Foundation

public struct VoiceNote: Identifiable, Codable, Equatable, Sendable {
    public enum ReviewState: String, Codable, Sendable { case pending, saved, dismissed }
    public struct Suggestion: Identifiable, Codable, Equatable, Sendable {
        public let id: String; public var text: String; public var state: ReviewState
    }
    public enum Source: String, Codable, Equatable, Sendable {
        case liveMic, importedAudio
        public var label: String { self == .liveMic ? "Live Mic" : "Imported Audio" }
    }

    public let id: UUID
    public var title: String
    public let createdAt: Date
    public var durationSeconds: Double
    public let source: Source
    public var transcript: String
    public var summary: String?
    public var actionItems: [String]
    public var modelUsed: String?
    fileprivate var reviews: [String: Suggestion]?
    public fileprivate(set) var actionSources: [String: String]?

    public var suggestions: [Suggestion] {
        var seen = Set<String>(), items: [Suggestion] = []
        for action in actionItems {
            let id = Self.actionKey(action)
            guard !id.isEmpty, seen.insert(id).inserted else { continue }
            items.append(reviews?[id] ?? Suggestion(id: id, text: action, state: .pending))
        }
        for saved in (reviews ?? [:]).values.sorted(by: { $0.id < $1.id }) where saved.state == .saved && seen.insert(saved.id).inserted {
            items.append(saved)
        }
        return items
    }

    static func actionKey(_ text: String) -> String { text.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ") }

    public init(
        id: UUID = UUID(), title: String, createdAt: Date = .now, durationSeconds: Double = 0, source: Source,
        transcript: String, summary: String? = nil, actionItems: [String] = [], modelUsed: String? = nil
    ) {
        self.id = id; self.title = title; self.createdAt = createdAt; self.durationSeconds = durationSeconds
        self.source = source; self.transcript = transcript; self.summary = summary
        self.actionItems = actionItems; self.modelUsed = modelUsed
    }

    public var formattedDuration: String {
        let total = max(0, Int(durationSeconds.rounded()))
        let h = total / 3600, m = (total % 3600) / 60, s = total % 60
        return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%d:%02d", m, s)
    }
}

public final class VoiceNotesStore: @unchecked Sendable {
    public static let shared = VoiceNotesStore()
    public static var defaultFolder: URL { Places.support.appending(path: "voice-notes", directoryHint: .isDirectory) }

    public let folder: URL
    private var fileURL: URL { folder.appending(path: "notes.json") }
    private let lock = NSLock()

    public init(folder: URL = VoiceNotesStore.defaultFolder) { self.folder = folder }
    public func loadChecked() -> (notes: [VoiceNote], corruption: CorruptLedgerState?) { lock.withLock { let r = PrivateJSONDirectory.loadChecked([VoiceNote].self, from: fileURL, default: [], label: "Voice Notes"); return (r.value, r.corruption) } }
    public func loadAll() -> [VoiceNote] { loadChecked().notes }

    @discardableResult
    public func save(_ note: VoiceNote) throws -> [VoiceNote] {
        try mutate { notes in
            if let idx = notes.firstIndex(where: { $0.id == note.id }) { notes[idx] = note } else { notes.insert(note, at: 0) }
            notes.sort { $0.createdAt > $1.createdAt }
            return true
        }
    }

    @discardableResult
    public func updateSummary(id: UUID, summary: String, actionItems: [String], modelUsed: String, sources: [String: String] = [:]) throws -> [VoiceNote] {
        try mutate { notes in
            guard let idx = notes.firstIndex(where: { $0.id == id }) else { return false }
            notes[idx].summary = summary; notes[idx].actionItems = actionItems; notes[idx].modelUsed = modelUsed
            for (action, quote) in sources where !quote.isEmpty && notes[idx].transcript.range(of: quote, options: .literal) != nil {
                notes[idx].actionSources = notes[idx].actionSources ?? [:]
                notes[idx].actionSources?[VoiceNote.actionKey(action)] = quote
            }
            return true
        }
    }

    @discardableResult
    public func review(noteID: UUID, suggestionID: String, text: String, state: VoiceNote.ReviewState) throws -> [VoiceNote] {
        try mutate { notes in
            guard let idx = notes.firstIndex(where: { $0.id == noteID }),
                  var suggestion = notes[idx].suggestions.first(where: { $0.id == suggestionID }),
                  suggestion.state == .pending else { return false }
            let edited = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard state == .dismissed || !edited.isEmpty else { throw CocoaError(.validationMissingMandatoryProperty) }
            suggestion.text = edited.isEmpty ? suggestion.text : edited; suggestion.state = state
            notes[idx].reviews = notes[idx].reviews ?? [:]
            notes[idx].reviews?[suggestionID] = suggestion
            return true
        }
    }

    @discardableResult
    public func delete(id: UUID) throws -> [VoiceNote] { try mutate { $0.removeAll { $0.id == id }; return true } }

    public func search(_ query: String) -> [VoiceNote] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines), all = loadAll()
        guard !trimmed.isEmpty else { return all }
        let terms = trimmed.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        return all.filter { note in
            let haystack = ([note.title, note.transcript, note.summary ?? ""] + note.suggestions.filter { $0.state != .dismissed }.map(\.text))
                .joined(separator: "\n").lowercased()
            return terms.allSatisfy(haystack.contains)
        }
    }

    private func mutate(_ edit: (inout [VoiceNote]) throws -> Bool) throws -> [VoiceNote] {
        try lock.withLock {
            var notes = try PrivateJSONDirectory.loadStrict([VoiceNote].self, from: fileURL, default: [], label: "Voice Notes")
            if try edit(&notes) { try PrivateJSONDirectory.save(notes, to: fileURL, in: folder) }
            return notes
        }
    }
}

public enum VoiceNoteSummarizer {
    public static func prompt(for transcript: String, title: String) -> String {
        let capped = String(transcript.trimmingCharacters(in: .whitespacesAndNewlines).prefix(32_000))
        return """
        Summarize the following offline voice note / meeting transcript ("\(title)") strictly from the text provided.
        Respond in exactly this format:

        Summary:
        <2-4 concise sentences capturing key decisions and points>

        Action Items:
        - <action item 1> | Source: <short exact quote from transcript>
        - <action item 2> | Source: <short exact quote from transcript>
        (If there are no action items, write "- None".)

        Transcript:
        \(capped)
        """
    }

    public static func parse(response: String) -> (summary: String, actionItems: [String], sources: [String: String]) {
        let trimmed = response.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return ("", [], [:]) }
        var summaryLines: [String] = [], actionItems: [String] = [], inActions = false
        for rawLine in trimmed.components(separatedBy: .newlines) {
            let line = rawLine.trimmingCharacters(in: .whitespaces), lower = line.lowercased()
            if lower.hasPrefix("action items:") || ["## action items", "**action items:**", "**action items**"].contains(lower) {
                inActions = true
                let trailing = line.components(separatedBy: ":").dropFirst().joined(separator: ":").trimmingCharacters(in: .whitespaces)
                if !trailing.isEmpty, trailing.lowercased() != "none", trailing != "-" { actionItems.append(cleanBullet(trailing)) }
                continue
            }
            if lower.hasPrefix("summary:") || ["## summary", "**summary:**", "**summary**"].contains(lower) {
                inActions = false
                let trailing = line.components(separatedBy: ":").dropFirst().joined(separator: ":").trimmingCharacters(in: .whitespaces)
                if !trailing.isEmpty { summaryLines.append(trailing) }
                continue
            }
            guard !line.isEmpty else { continue }
            if inActions {
                let cleaned = cleanBullet(line)
                if !cleaned.isEmpty, !["none", "none."].contains(cleaned.lowercased()) { actionItems.append(cleaned) }
            } else { summaryLines.append(line) }
        }
        let summary = summaryLines.joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        var sources: [String: String] = [:]
        let actions = actionItems.map { item -> String in
            guard let divider = item.range(of: " | Source: ", options: .caseInsensitive) else { return item }
            let action = String(item[..<divider.lowerBound])
            sources[action] = item[divider.upperBound...].trimmingCharacters(in: CharacterSet(charactersIn: "“”\" "))
            return action
        }
        return (summary.isEmpty ? trimmed : summary, actions, sources)
    }

    private static func cleanBullet(_ line: String) -> String {
        let s = line.trimmingCharacters(in: .whitespaces)
        for prefix in ["- [ ] ", "- [x] ", "- ", "* ", "• "] where s.hasPrefix(prefix) {
            return String(s.dropFirst(prefix.count)).trimmingCharacters(in: .whitespaces)
        }
        return s
    }
}
