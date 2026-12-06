import CloakControl
import Foundation

/// Structured categories for a user-owned Portable AI Profile stored locally on this Mac.
public enum AIProfileCategory: String, CaseIterable, Codable, Hashable, Identifiable, Sendable {
    case aboutMe = "about_me"
    case howIWork = "how_i_work"
    case myProjects = "my_projects"
    case whatIveLearned = "what_ive_learned"
    case myInstructions = "my_instructions"

    public var id: Self { self }

    public var title: String {
        switch self {
        case .aboutMe: "About me"
        case .howIWork: "How I work"
        case .myProjects: "My projects"
        case .whatIveLearned: "What I've learned"
        case .myInstructions: "My instructions"
        }
    }

    public var subtitle: String {
        switch self {
        case .aboutMe: "Background, interests and preferences"
        case .howIWork: "Writing style, tools and working conventions"
        case .myProjects: "Goals, decisions and ongoing work"
        case .whatIveLearned: "Research and useful knowledge"
        case .myInstructions: "How you want AI to interact with you"
        }
    }

    public var symbol: String {
        switch self {
        case .aboutMe: "person.crop.circle"
        case .howIWork: "hammer"
        case .myProjects: "folder"
        case .whatIveLearned: "lightbulb"
        case .myInstructions: "slider.horizontal.3"
        }
    }

    /// Parses canonical raw keys, camelCase variants, or display titles returned by local models.
    public static func parse(_ raw: String) -> AIProfileCategory? {
        let normalized = raw
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: "’", with: "'")
            .replacingOccurrences(of: "-", with: "_")
            .replacingOccurrences(of: " ", with: "_")
        switch normalized {
        case "about_me", "aboutme", "about", "background", "bio", "preferences":
            return .aboutMe
        case "how_i_work", "howiwork", "working_style", "workflow", "tools", "style":
            return .howIWork
        case "my_projects", "myprojects", "projects", "goals", "work":
            return .myProjects
        case "what_ive_learned", "what_i've_learned", "what_i_have_learned", "what_ve_learned", "what_learned", "learned", "knowledge", "research":
            return .whatIveLearned
        case "my_instructions", "myinstructions", "instructions", "rules", "preferences_for_ai", "interaction":
            return .myInstructions
        default:
            return nil
        }
    }
}

/// One portable fact, preference, project summary, insight, or instruction owned by the user.
/// Imported candidates start in `.pending` and never enter shared AI context until explicitly approved.
public struct AIProfileItem: Identifiable, Codable, Equatable, Hashable, Sendable {
    public enum ReviewState: String, Codable, Equatable, Hashable, Sendable {
        case pending
        case approved
        case dismissed
    }

    public enum SourceKind: String, Codable, Equatable, Hashable, Sendable {
        case manual
        case chatGPT
        case claude
        case memory
        case voiceNote
        case privateInbox

        public var label: String {
            switch self {
            case .manual: "Added manually"
            case .chatGPT: "ChatGPT export"
            case .claude: "Claude export"
            case .memory: "Local memory"
            case .voiceNote: "Voice note"
            case .privateInbox: "Private Inbox"
            }
        }
    }

    public struct Provenance: Codable, Equatable, Hashable, Sendable {
        public let kind: SourceKind
        public let sourceTitle: String?
        public let sourceDate: Date?
        public let quote: String?
        public let flags: [String]

        public init(
            kind: SourceKind,
            sourceTitle: String? = nil,
            sourceDate: Date? = nil,
            quote: String? = nil,
            flags: [String] = []
        ) {
            self.kind = kind
            self.sourceTitle = sourceTitle?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfBlank
            self.sourceDate = sourceDate
            self.quote = quote.map { AIProfileItem.clampedQuote($0) }?.nilIfBlank
            self.flags = flags
        }
    }

    public static let maxTextLength = 500
    public static let maxQuoteLength = 320

    public let id: UUID
    public var category: AIProfileCategory
    public var text: String
    public var isEnabled: Bool
    public var reviewState: ReviewState
    public var provenance: Provenance
    public let createdAt: Date
    public var updatedAt: Date

    public init(
        id: UUID = UUID(),
        category: AIProfileCategory,
        text: String,
        isEnabled: Bool = true,
        reviewState: ReviewState = .approved,
        provenance: Provenance = Provenance(kind: .manual),
        createdAt: Date = .now,
        updatedAt: Date = .now
    ) {
        self.id = id
        self.category = category
        self.text = Self.clampedText(text)
        self.isEnabled = isEnabled
        self.reviewState = reviewState
        self.provenance = provenance
        self.createdAt = createdAt
        self.updatedAt = updatedAt
    }

    /// True only when the user has explicitly approved and enabled this item for sharing.
    public var isShareable: Bool {
        reviewState == .approved && isEnabled && !text.isEmpty
    }

    /// Case- and whitespace-normalized key for idempotent candidate deduplication.
    public var normalizedKey: String {
        let collapsed = text.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return "\(category.rawValue)::\(collapsed)"
    }

    public static func clampedText(_ raw: String) -> String {
        let cleaned = raw
            .replacingOccurrences(of: "\r\n", with: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard cleaned.count > maxTextLength else { return cleaned }
        return String(cleaned.prefix(maxTextLength))
    }

    public static func clampedQuote(_ raw: String) -> String {
        let cleaned = raw
            .replacingOccurrences(of: "\r\n", with: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard cleaned.count > maxQuoteLength else { return cleaned }
        return String(cleaned.prefix(maxQuoteLength))
    }
}

/// Portable JSON export schema for moving selected approved profile items to another AI or machine.
public struct PortableAIProfileExport: Codable, Equatable, Sendable {
    public struct Entry: Codable, Equatable, Sendable {
        public let category: AIProfileCategory
        public let text: String
        public let source: String?
        public let quote: String?
    }

    public let format: String
    public let version: Int
    public let exportedAt: Date
    public let categories: [AIProfileCategory]
    public let items: [Entry]

    public static let formatName = "sh.regents.cloak.ai-profile"
}

/// The user's structured Portable AI Profile, including active approved items and unreviewed import candidates.
public struct PortableAIProfile: Codable, Equatable, Sendable {
    public var version: Int
    public var updatedAt: Date
    public var items: [AIProfileItem]

    public init(version: Int = 1, updatedAt: Date = .now, items: [AIProfileItem] = []) {
        self.version = version
        self.updatedAt = updatedAt
        self.items = items
    }

    public static let empty = PortableAIProfile(version: 1, updatedAt: .distantPast, items: [])

    public func approvedItems(in category: AIProfileCategory? = nil) -> [AIProfileItem] {
        items.filter { item in
            item.reviewState == .approved && (category == nil || item.category == category)
        }
    }

    public func pendingItems(in category: AIProfileCategory? = nil) -> [AIProfileItem] {
        items.filter { item in
            item.reviewState == .pending && (category == nil || item.category == category)
        }
    }

    public func dismissedItems() -> [AIProfileItem] {
        items.filter { $0.reviewState == .dismissed }
    }

    public func activeItems(categories: Set<AIProfileCategory>) -> [AIProfileItem] {
        items.filter { $0.isShareable && categories.contains($0.category) }
    }

    public func count(for category: AIProfileCategory) -> Int {
        approvedItems(in: category).count
    }

    public var approvedCount: Int {
        items.count { $0.reviewState == .approved }
    }

    public var pendingCount: Int {
        items.count { $0.reviewState == .pending }
    }

    /// Merges newly extracted pending candidates without duplicating existing items in any review state.
    public func mergingCandidates(
        _ candidates: [AIProfileItem],
        now: Date = .now
    ) -> (profile: PortableAIProfile, addedCount: Int, skippedDuplicates: Int) {
        var existingKeys = Set(items.map(\.normalizedKey))
        var nextItems = items
        var added = 0
        var skipped = 0

        for var candidate in candidates {
            candidate.reviewState = .pending
            guard !candidate.text.isEmpty else { continue }
            let key = candidate.normalizedKey
            guard existingKeys.insert(key).inserted else {
                skipped += 1
                continue
            }
            nextItems.insert(candidate, at: 0)
            added += 1
        }

        var updated = self
        updated.items = nextItems
        if added > 0 {
            updated.updatedAt = now
        }
        return (updated, added, skipped)
    }

    /// Renders ONLY approved and enabled items in `categories` into a bounded local context block.
    /// Pending and dismissed candidates never appear here.
    public func contextBlock(
        categories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        maxChars: Int = 4_000
    ) -> String? {
        guard !categories.isEmpty, maxChars > 0 else { return nil }
        var sections: [String] = []
        var totalChars = 0

        for category in AIProfileCategory.allCases where categories.contains(category) {
            let entries = approvedItems(in: category).filter(\.isEnabled)
            guard !entries.isEmpty else { continue }
            let header = "### \(category.title)\n"
            var lines: [String] = []
            var sectionCost = header.count
            for entry in entries {
                let bullet = "- \(entry.text)"
                let lineCost = bullet.count + 1
                if totalChars + sectionCost + lineCost > maxChars, !(sections.isEmpty && lines.isEmpty) {
                    break
                }
                lines.append(bullet)
                sectionCost += lineCost
            }
            guard !lines.isEmpty else { continue }
            sections.append(header + lines.joined(separator: "\n"))
            totalChars += sectionCost + 2
            if totalChars >= maxChars { break }
        }

        guard !sections.isEmpty else { return nil }
        return sections.joined(separator: "\n\n")
    }

    /// Formats selected approved items as clean, model-agnostic Markdown to paste into any AI system.
    public func exportMarkdown(
        categories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        includeDisabled: Bool = false
    ) -> String {
        var blocks: [String] = ["# Portable AI Profile"]
        for category in AIProfileCategory.allCases where categories.contains(category) {
            let entries = approvedItems(in: category).filter { includeDisabled || $0.isEnabled }
            guard !entries.isEmpty else { continue }
            let bullets = entries.map { "- \($0.text)" }.joined(separator: "\n")
            blocks.append("## \(category.title)\n\n\(bullets)")
        }
        if blocks.count == 1 {
            blocks.append("_No approved items selected._")
        }
        return blocks.joined(separator: "\n\n") + "\n"
    }

    /// Serializes selected approved items as portable JSON. Provenance is excluded by default
    /// when sharing with external models and can be retained for personal archives.
    public func exportJSON(
        categories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        includeProvenance: Bool = false,
        now: Date = .now
    ) throws -> Data {
        let orderedCategories = AIProfileCategory.allCases.filter { categories.contains($0) }
        let entries = orderedCategories.flatMap { category in
            approvedItems(in: category)
                .filter(\.isEnabled)
                .map { item in
                    PortableAIProfileExport.Entry(
                        category: item.category,
                        text: item.text,
                        source: includeProvenance ? item.provenance.sourceTitle ?? item.provenance.kind.label : nil,
                        quote: includeProvenance ? item.provenance.quote : nil
                    )
                }
        }
        let payload = PortableAIProfileExport(
            format: PortableAIProfileExport.formatName,
            version: 1,
            exportedAt: now,
            categories: orderedCategories,
            items: entries
        )
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        return try encoder.encode(payload)
    }
}

/// Owner-only local persistence for `PortableAIProfile` (`0o700`/`0o600`, Spotlight & Time Machine excluded).
public final class PortableAIProfileStore: @unchecked Sendable {
    public static let shared = PortableAIProfileStore()

    public static var defaultFolder: URL {
        Places.support.appending(path: "profile", directoryHint: .isDirectory)
    }

    public let folder: URL
    public var fileURL: URL { folder.appending(path: "profile.json") }
    private let lock = NSLock()

    public init(folder: URL = PortableAIProfileStore.defaultFolder) {
        self.folder = folder
    }

    public func load() -> PortableAIProfile {
        lock.withLock { loadLocked() }
    }

    @discardableResult
    public func save(_ profile: PortableAIProfile) throws -> PortableAIProfile {
        try lock.withLock {
            var next = profile
            next.updatedAt = .now
            try persistLocked(next)
            return next
        }
    }

    @discardableResult
    public func addManualItem(category: AIProfileCategory, text: String) throws -> PortableAIProfile {
        let cleaned = AIProfileItem.clampedText(text)
        guard !cleaned.isEmpty else {
            throw CocoaError(.validationMissingMandatoryProperty)
        }
        return try lock.withLock {
            var profile = loadLocked()
            let now = Date()
            let item = AIProfileItem(
                category: category,
                text: cleaned,
                isEnabled: true,
                reviewState: .approved,
                provenance: .init(kind: .manual),
                createdAt: now,
                updatedAt: now
            )
            profile.items.insert(item, at: 0)
            profile.updatedAt = now
            try persistLocked(profile)
            return profile
        }
    }

    @discardableResult
    public func stageCandidates(_ candidates: [AIProfileItem]) throws -> (profile: PortableAIProfile, addedCount: Int, skippedDuplicates: Int) {
        try lock.withLock {
            let current = loadLocked()
            let merged = current.mergingCandidates(candidates)
            if merged.addedCount > 0 {
                try persistLocked(merged.profile)
            }
            return merged
        }
    }

    /// Reviews a pending candidate (approve, edit-and-approve, or dismiss). Idempotent if already reviewed.
    @discardableResult
    public func reviewCandidate(
        id: UUID,
        category: AIProfileCategory? = nil,
        text: String? = nil,
        state: AIProfileItem.ReviewState
    ) throws -> PortableAIProfile {
        try lock.withLock {
            var profile = loadLocked()
            guard let index = profile.items.firstIndex(where: { $0.id == id }) else {
                return profile
            }
            guard profile.items[index].reviewState == .pending else {
                return profile
            }
            if let category {
                profile.items[index].category = category
            }
            if let text {
                let cleaned = AIProfileItem.clampedText(text)
                if state == .approved && cleaned.isEmpty {
                    throw CocoaError(.validationMissingMandatoryProperty)
                }
                if !cleaned.isEmpty {
                    profile.items[index].text = cleaned
                }
            }
            profile.items[index].reviewState = state
            profile.items[index].isEnabled = (state == .approved)
            profile.items[index].updatedAt = .now
            profile.updatedAt = .now
            try persistLocked(profile)
            return profile
        }
    }

    @discardableResult
    public func updateItem(
        id: UUID,
        category: AIProfileCategory? = nil,
        text: String? = nil,
        isEnabled: Bool? = nil
    ) throws -> PortableAIProfile {
        try lock.withLock {
            var profile = loadLocked()
            guard let index = profile.items.firstIndex(where: { $0.id == id }) else {
                return profile
            }
            if let category {
                profile.items[index].category = category
            }
            if let text {
                let cleaned = AIProfileItem.clampedText(text)
                guard !cleaned.isEmpty else {
                    throw CocoaError(.validationMissingMandatoryProperty)
                }
                profile.items[index].text = cleaned
            }
            if let isEnabled {
                profile.items[index].isEnabled = isEnabled
            }
            profile.items[index].updatedAt = .now
            profile.updatedAt = .now
            try persistLocked(profile)
            return profile
        }
    }

    @discardableResult
    public func deleteItem(id: UUID) throws -> PortableAIProfile {
        try lock.withLock {
            var profile = loadLocked()
            profile.items.removeAll { $0.id == id }
            profile.updatedAt = .now
            try persistLocked(profile)
            return profile
        }
    }

    private func loadLocked() -> PortableAIProfile {
        guard let data = try? Data(contentsOf: fileURL) else { return .empty }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return (try? decoder.decode(PortableAIProfile.self, from: data)) ?? .empty
    }

    private func persistLocked(_ profile: PortableAIProfile) throws {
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
        let data = try encoder.encode(profile)
        try Places.writeOwnerOnlyAtomically(data, to: fileURL, excludeFromBackup: true)
    }
}

private extension String {
    var nilIfBlank: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}
