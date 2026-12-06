import CloakControl
import Foundation

/// A strictly on-device voice note or meeting transcript created via macOS 26
/// offline `SpeechAnalyzer` (live microphone or imported local audio/video file).
/// Stored owner-only inside Application Support (never uploaded, never synced to iCloud).
public struct VoiceNote: Identifiable, Codable, Equatable, Sendable {
    public enum ReviewState: String, Codable, Sendable { case pending, saved, dismissed }

    public struct Suggestion: Identifiable, Codable, Equatable, Sendable {
        public let id: String
        public var text: String
        public var state: ReviewState
    }
    public enum Source: String, Codable, Equatable, Sendable {
        case liveMic
        case importedAudio

        public var label: String {
            switch self {
            case .liveMic: "Live Mic"
            case .importedAudio: "Imported Audio"
            }
        }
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
    // Absent in notes created before Voice Inbox. Their original action items open as pending.
    fileprivate var reviews: [String: Suggestion]?
    public fileprivate(set) var actionSources: [String: String]?

    public var suggestions: [Suggestion] {
        var seen = Set<String>()
        var items: [Suggestion] = []
        for action in actionItems {
            let id = Self.actionKey(action)
            guard !id.isEmpty, seen.insert(id).inserted else { continue }
            items.append(reviews?[id] ?? Suggestion(id: id, text: action, state: .pending))
        }
        for saved in (reviews ?? [:]).values.sorted(by: { $0.id < $1.id })
            where saved.state == .saved && seen.insert(saved.id).inserted {
            items.append(saved)
        }
        return items
    }

    static func actionKey(_ text: String) -> String {
        text.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    public init(
        id: UUID = UUID(),
        title: String,
        createdAt: Date = .now,
        durationSeconds: Double = 0,
        source: Source,
        transcript: String,
        summary: String? = nil,
        actionItems: [String] = [],
        modelUsed: String? = nil
    ) {
        self.id = id
        self.title = title
        self.createdAt = createdAt
        self.durationSeconds = durationSeconds
        self.source = source
        self.transcript = transcript
        self.summary = summary
        self.actionItems = actionItems
        self.modelUsed = modelUsed
    }

    public var formattedDuration: String {
        let total = max(0, Int(durationSeconds.rounded()))
        let hours = total / 3600
        let mins = (total % 3600) / 60
        let secs = total % 60
        if hours > 0 {
            return String(format: "%d:%02d:%02d", hours, mins, secs)
        }
        return String(format: "%d:%02d", mins, secs)
    }
}

/// Owner-only local persistence & search for offline `VoiceNote` entries.
public final class VoiceNotesStore: @unchecked Sendable {
    public static let shared = VoiceNotesStore()

    public static var defaultFolder: URL {
        Places.support.appending(path: "voice-notes", directoryHint: .isDirectory)
    }

    public let folder: URL
    private var fileURL: URL { folder.appending(path: "notes.json") }
    private let lock = NSLock()

    public init(folder: URL = VoiceNotesStore.defaultFolder) {
        self.folder = folder
    }

    public func loadAll() -> [VoiceNote] {
        lock.withLock { loadLocked() }
    }

    @discardableResult
    public func save(_ note: VoiceNote) throws -> [VoiceNote] {
        try lock.withLock {
            var notes = loadLocked()
            if let idx = notes.firstIndex(where: { $0.id == note.id }) {
                notes[idx] = note
            } else {
                notes.insert(note, at: 0)
            }
            notes.sort { $0.createdAt > $1.createdAt }
            try persistLocked(notes)
            return notes
        }
    }

    @discardableResult
    public func updateSummary(
        id: UUID,
        summary: String,
        actionItems: [String],
        modelUsed: String,
        sources: [String: String] = [:]
    ) throws -> [VoiceNote] {
        try lock.withLock {
            var notes = loadLocked()
            guard let idx = notes.firstIndex(where: { $0.id == id }) else { return notes }
            notes[idx].summary = summary
            notes[idx].actionItems = actionItems
            for (action, quote) in sources where !quote.isEmpty && notes[idx].transcript.range(of: quote, options: .literal) != nil {
                if notes[idx].actionSources == nil { notes[idx].actionSources = [:] }
                notes[idx].actionSources?[VoiceNote.actionKey(action)] = quote
            }
            notes[idx].modelUsed = modelUsed
            try persistLocked(notes)
            return notes
        }
    }

    /// The saved task is the reviewed suggestion in this note. A second press cannot insert another copy.
    @discardableResult
    public func review(noteID: UUID, suggestionID: String, text: String, state: VoiceNote.ReviewState) throws -> [VoiceNote] {
        try lock.withLock {
            var notes = loadLocked()
            guard let index = notes.firstIndex(where: { $0.id == noteID }),
                  var suggestion = notes[index].suggestions.first(where: { $0.id == suggestionID }),
                  suggestion.state == .pending else { return notes }
            let edited = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard state == .dismissed || !edited.isEmpty else { throw CocoaError(.validationMissingMandatoryProperty) }
            suggestion.text = edited.isEmpty ? suggestion.text : edited
            suggestion.state = state
            if notes[index].reviews == nil { notes[index].reviews = [:] }
            notes[index].reviews?[suggestionID] = suggestion
            try persistLocked(notes)
            return notes
        }
    }

    @discardableResult
    public func delete(id: UUID) throws -> [VoiceNote] {
        try lock.withLock {
            var notes = loadLocked()
            notes.removeAll { $0.id == id }
            try persistLocked(notes)
            return notes
        }
    }

    /// Case-insensitive full-text search across title, transcript, summary, and action items.
    public func search(_ query: String) -> [VoiceNote] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let all = loadAll()
        guard !trimmed.isEmpty else { return all }
        let terms = trimmed.lowercased().split(whereSeparator: { $0.isWhitespace }).map(String.init)
        return all.filter { note in
            let haystack = ([note.title, note.transcript, note.summary ?? ""] + note.suggestions.filter { $0.state != .dismissed }.map(\.text))
                .joined(separator: "\n")
                .lowercased()
            return terms.allSatisfy { haystack.contains($0) }
        }
    }

    private func loadLocked() -> [VoiceNote] {
        guard let data = try? Data(contentsOf: fileURL) else { return [] }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return (try? decoder.decode([VoiceNote].self, from: data)) ?? []
    }

    private func persistLocked(_ notes: [VoiceNote]) throws {
        let fm = FileManager.default
        try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
        var excluded = folder
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? excluded.setResourceValues(values)
        let neverIndex = folder.appending(path: ".metadata_never_index")
        if !fm.fileExists(atPath: neverIndex.path) {
            fm.createFile(atPath: neverIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600])
        }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        let data = try encoder.encode(notes)
        try Places.writeOwnerOnlyAtomically(data, to: fileURL, excludeFromBackup: true)
    }
}

/// Prompt builder & parser for 100% local voice-note summarization + action item extraction.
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

        let lines = trimmed.components(separatedBy: .newlines)
        var summaryLines: [String] = []
        var actionItems: [String] = []
        var inActions = false

        for rawLine in lines {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            let lower = line.lowercased()
            if lower.hasPrefix("action items:") || lower == "## action items" || lower == "**action items:**" || lower == "**action items**" {
                inActions = true
                let trailing = line.components(separatedBy: ":").dropFirst().joined(separator: ":").trimmingCharacters(in: .whitespaces)
                if !trailing.isEmpty, trailing.lowercased() != "none", trailing != "-" {
                    actionItems.append(cleanBullet(trailing))
                }
                continue
            }
            if lower.hasPrefix("summary:") || lower == "## summary" || lower == "**summary:**" || lower == "**summary**" {
                inActions = false
                let trailing = line.components(separatedBy: ":").dropFirst().joined(separator: ":").trimmingCharacters(in: .whitespaces)
                if !trailing.isEmpty {
                    summaryLines.append(trailing)
                }
                continue
            }
            guard !line.isEmpty else { continue }
            if inActions {
                let cleaned = cleanBullet(line)
                if !cleaned.isEmpty && cleaned.lowercased() != "none" && cleaned.lowercased() != "none." {
                    actionItems.append(cleaned)
                }
            } else {
                summaryLines.append(line)
            }
        }

        let summary = summaryLines.joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        var sources: [String: String] = [:]
        let actions = actionItems.map { item in
            guard let divider = item.range(of: " | Source: ", options: .caseInsensitive) else { return item }
            let action = String(item[..<divider.lowerBound])
            sources[action] = item[divider.upperBound...].trimmingCharacters(in: CharacterSet(charactersIn: "“”\" "))
            return action
        }
        return (summary.isEmpty ? trimmed : summary, actions, sources)
    }

    private static func cleanBullet(_ line: String) -> String {
        var s = line.trimmingCharacters(in: .whitespaces)
        for prefix in ["- [ ] ", "- [x] ", "- ", "* ", "• "] {
            if s.hasPrefix(prefix) {
                s = String(s.dropFirst(prefix.count))
                break
            }
        }
        return s.trimmingCharacters(in: .whitespaces)
    }
}
