import CloakControl
import Foundation

public enum AIProfileCategory: String, CaseIterable, Codable, Hashable, Identifiable, Sendable {
    case aboutMe = "about_me", howIWork = "how_i_work", myProjects = "my_projects", whatIveLearned = "what_ive_learned", myInstructions = "my_instructions"
    public var id: Self { self }
    public var title: String { meta.0 }
    public var subtitle: String { meta.1 }
    public var symbol: String { meta.2 }

    private var meta: (String, String, String) {
        switch self {
        case .aboutMe: ("About me", "Background, interests and preferences", "person.crop.circle")
        case .howIWork: ("How I work", "Writing style, tools and working conventions", "hammer")
        case .myProjects: ("My projects", "Goals, decisions and ongoing work", "folder")
        case .whatIveLearned: ("What I've learned", "Research and useful knowledge", "lightbulb")
        case .myInstructions: ("My instructions", "How you want AI to interact with you", "slider.horizontal.3")
        }
    }

    public static func parse(_ raw: String) -> AIProfileCategory? {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().replacingOccurrences(of: "’", with: "'").replacingOccurrences(of: "-", with: "_").replacingOccurrences(of: " ", with: "_") {
        case "about_me", "aboutme", "about", "background", "bio", "preferences": .aboutMe
        case "how_i_work", "howiwork", "working_style", "workflow", "tools", "style": .howIWork
        case "my_projects", "myprojects", "projects", "goals", "work": .myProjects
        case "what_ive_learned", "what_i've_learned", "what_i_have_learned", "what_ve_learned", "what_learned", "learned", "knowledge", "research": .whatIveLearned
        case "my_instructions", "myinstructions", "instructions", "rules", "preferences_for_ai", "interaction": .myInstructions
        default: nil
        }
    }
}

public struct AIProfileItem: Identifiable, Codable, Equatable, Hashable, Sendable {
    public enum ReviewState: String, Codable, Equatable, Hashable, Sendable { case pending, approved, dismissed }
    public enum SourceKind: String, Codable, Equatable, Hashable, Sendable {
        case manual, chatGPT, claude, memory, voiceNote, privateInbox
        public var label: String {
            switch self { case .manual: "Added manually"; case .chatGPT: "ChatGPT export"; case .claude: "Claude export"; case .memory: "Local memory"; case .voiceNote: "Voice note"; case .privateInbox: "Private Inbox" }
        }
    }

    public struct Provenance: Codable, Equatable, Hashable, Sendable {
        public let kind: SourceKind, sourceTitle: String?, sourceDate: Date?, quote: String?, flags: [String]
        public init(kind: SourceKind, sourceTitle: String? = nil, sourceDate: Date? = nil, quote: String? = nil, flags: [String] = []) {
            self.kind = kind; self.sourceTitle = sourceTitle?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfBlank
            self.sourceDate = sourceDate; self.quote = quote.map(AIProfileItem.clampedQuote)?.nilIfBlank; self.flags = flags
        }
    }

    public static let maxTextLength = 500, maxQuoteLength = 320
    public let id: UUID; public var category: AIProfileCategory, text: String, isEnabled: Bool, reviewState: ReviewState, provenance: Provenance
    public let createdAt: Date; public var updatedAt: Date

    public init(id: UUID = UUID(), category: AIProfileCategory, text: String, isEnabled: Bool = true, reviewState: ReviewState = .approved,
                provenance: Provenance = Provenance(kind: .manual), createdAt: Date = .now, updatedAt: Date = .now) {
        self.id = id; self.category = category; self.text = Self.clampedText(text); self.isEnabled = isEnabled
        self.reviewState = reviewState; self.provenance = provenance; self.createdAt = createdAt; self.updatedAt = updatedAt
    }

    public var isShareable: Bool { reviewState == .approved && isEnabled && !text.isEmpty }
    public var normalizedKey: String { "\(category.rawValue)::\(text.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " "))" }
    public static func clampedText(_ raw: String) -> String { clamped(raw, limit: maxTextLength) }
    public static func clampedQuote(_ raw: String) -> String { clamped(raw, limit: maxQuoteLength) }
    private static func clamped(_ raw: String, limit: Int) -> String {
        let c = raw.replacingOccurrences(of: "\r\n", with: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        return c.count > limit ? String(c.prefix(limit)) : c
    }
}

public struct PortableAIProfileExport: Codable, Equatable, Sendable {
    public struct Entry: Codable, Equatable, Sendable { public let category: AIProfileCategory, text: String, source: String?, quote: String? }
    public let format: String, version: Int, exportedAt: Date, categories: [AIProfileCategory], items: [Entry]
    public static let formatName = "sh.regents.cloak.ai-profile"
}

public struct PortableAIProfile: Codable, Equatable, Sendable {
    public var version: Int, updatedAt: Date, items: [AIProfileItem]
    public init(version: Int = 1, updatedAt: Date = .now, items: [AIProfileItem] = []) { self.version = version; self.updatedAt = updatedAt; self.items = items }
    public static let empty = PortableAIProfile(version: 1, updatedAt: .distantPast, items: [])

    public func approvedItems(in category: AIProfileCategory? = nil) -> [AIProfileItem] { items.filter { $0.reviewState == .approved && (category == nil || $0.category == category) } }
    public func pendingItems(in category: AIProfileCategory? = nil) -> [AIProfileItem] { items.filter { $0.reviewState == .pending && (category == nil || $0.category == category) } }
    public func dismissedItems() -> [AIProfileItem] { items.filter { $0.reviewState == .dismissed } }
    public func activeItems(categories: Set<AIProfileCategory>) -> [AIProfileItem] { items.filter { $0.isShareable && categories.contains($0.category) } }
    public func count(for category: AIProfileCategory) -> Int { approvedItems(in: category).count }
    public var approvedCount: Int { items.count { $0.reviewState == .approved } }
    public var pendingCount: Int { items.count { $0.reviewState == .pending } }

    public func mergingCandidates(_ candidates: [AIProfileItem], now: Date = .now) -> (profile: PortableAIProfile, addedCount: Int, skippedDuplicates: Int) {
        var existingKeys = Set(items.map(\.normalizedKey)), nextItems = items, added = 0, skipped = 0
        for var c in candidates {
            c.reviewState = .pending; guard !c.text.isEmpty else { continue }
            guard existingKeys.insert(c.normalizedKey).inserted else { skipped += 1; continue }
            nextItems.insert(c, at: 0); added += 1
        }
        var updated = self; updated.items = nextItems; if added > 0 { updated.updatedAt = now }
        return (updated, added, skipped)
    }

    public func contextBlock(categories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases), maxChars: Int = 4_000) -> String? {
        guard !categories.isEmpty, maxChars > 0 else { return nil }
        var sections: [String] = [], totalChars = 0
        for cat in AIProfileCategory.allCases where categories.contains(cat) {
            let entries = approvedItems(in: cat).filter(\.isEnabled); guard !entries.isEmpty else { continue }
            let header = "### \(cat.title)\n"; var lines: [String] = [], sectionCost = header.count
            for entry in entries {
                let bullet = "- \(entry.text)", lineCost = bullet.count + 1
                if totalChars + sectionCost + lineCost > maxChars, !(sections.isEmpty && lines.isEmpty) { break }
                lines.append(bullet); sectionCost += lineCost
            }
            guard !lines.isEmpty else { continue }
            sections.append(header + lines.joined(separator: "\n")); totalChars += sectionCost + 2
            if totalChars >= maxChars { break }
        }
        return sections.isEmpty ? nil : sections.joined(separator: "\n\n")
    }

    public func exportMarkdown(categories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases), includeDisabled: Bool = false) -> String {
        var blocks = ["# Portable AI Profile"]
        for cat in AIProfileCategory.allCases where categories.contains(cat) {
            let entries = approvedItems(in: cat).filter { includeDisabled || $0.isEnabled }; guard !entries.isEmpty else { continue }
            blocks.append("## \(cat.title)\n\n" + entries.map { "- \($0.text)" }.joined(separator: "\n"))
        }
        if blocks.count == 1 { blocks.append("_No approved items selected._") }
        return blocks.joined(separator: "\n\n") + "\n"
    }

    public func exportJSON(categories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases), includeProvenance: Bool = false, now: Date = .now) throws -> Data {
        let ordered = AIProfileCategory.allCases.filter(categories.contains)
        let entries = ordered.flatMap { cat in
            approvedItems(in: cat).filter(\.isEnabled).map {
                PortableAIProfileExport.Entry(category: $0.category, text: $0.text,
                                              source: includeProvenance ? ($0.provenance.sourceTitle ?? $0.provenance.kind.label) : nil,
                                              quote: includeProvenance ? $0.provenance.quote : nil)
            }
        }
        let enc = JSONEncoder(); enc.dateEncodingStrategy = .iso8601; enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        return try enc.encode(PortableAIProfileExport(format: PortableAIProfileExport.formatName, version: 1, exportedAt: now, categories: ordered, items: entries))
    }
}

public final class PortableAIProfileStore: @unchecked Sendable {
    public static let shared = PortableAIProfileStore()
    public static var defaultFolder: URL { Places.support.appending(path: "profile", directoryHint: .isDirectory) }
    public let folder: URL; public var fileURL: URL { folder.appending(path: "profile.json") }; private let lock = NSLock()
    public init(folder: URL = PortableAIProfileStore.defaultFolder) { self.folder = folder }

    public func loadChecked() -> (profile: PortableAIProfile, corruption: CorruptLedgerState?) { lock.withLock { let r = PrivateJSONDirectory.loadChecked(PortableAIProfile.self, from: fileURL, default: .empty, label: "AI Profile"); return (r.value, r.corruption) } }
    public func load() -> PortableAIProfile { loadChecked().profile }
    @discardableResult public func save(_ profile: PortableAIProfile) throws -> PortableAIProfile {
        try lock.withLock { _ = try PrivateJSONDirectory.loadStrict(PortableAIProfile.self, from: fileURL, default: .empty, label: "AI Profile"); var next = profile; next.updatedAt = .now; try PrivateJSONDirectory.save(next, to: fileURL, in: folder); return next }
    }
    @discardableResult public func addManualItem(category: AIProfileCategory, text: String) throws -> PortableAIProfile {
        let cleaned = AIProfileItem.clampedText(text); guard !cleaned.isEmpty else { throw CocoaError(.validationMissingMandatoryProperty) }
        return try mutateLocked { p in
            let now = Date(); p.items.insert(AIProfileItem(category: category, text: cleaned, isEnabled: true, reviewState: .approved, provenance: .init(kind: .manual), createdAt: now, updatedAt: now), at: 0)
            p.updatedAt = now; return true
        }
    }
    @discardableResult public func stageCandidates(_ candidates: [AIProfileItem]) throws -> (profile: PortableAIProfile, addedCount: Int, skippedDuplicates: Int) {
        try lock.withLock {
            let m = try PrivateJSONDirectory.loadStrict(PortableAIProfile.self, from: fileURL, default: .empty, label: "AI Profile").mergingCandidates(candidates)
            if m.addedCount > 0 { try PrivateJSONDirectory.save(m.profile, to: fileURL, in: folder) }; return m
        }
    }
    @discardableResult public func reviewCandidate(id: UUID, category: AIProfileCategory? = nil, text: String? = nil, state: AIProfileItem.ReviewState) throws -> PortableAIProfile {
        try mutateLocked { p in
            guard let i = p.items.firstIndex(where: { $0.id == id }), p.items[i].reviewState == .pending else { return false }
            if let category { p.items[i].category = category }
            if let text {
                let c = AIProfileItem.clampedText(text); if state == .approved && c.isEmpty { throw CocoaError(.validationMissingMandatoryProperty) }
                if !c.isEmpty { p.items[i].text = c }
            }
            p.items[i].reviewState = state; p.items[i].isEnabled = (state == .approved); p.items[i].updatedAt = .now; p.updatedAt = .now; return true
        }
    }
    @discardableResult public func updateItem(id: UUID, category: AIProfileCategory? = nil, text: String? = nil, isEnabled: Bool? = nil) throws -> PortableAIProfile {
        try mutateLocked { p in
            guard let i = p.items.firstIndex(where: { $0.id == id }) else { return false }
            if let category { p.items[i].category = category }
            if let text { let c = AIProfileItem.clampedText(text); guard !c.isEmpty else { throw CocoaError(.validationMissingMandatoryProperty) }; p.items[i].text = c }
            if let isEnabled { p.items[i].isEnabled = isEnabled }; p.items[i].updatedAt = .now; p.updatedAt = .now; return true
        }
    }
    @discardableResult public func deleteItem(id: UUID) throws -> PortableAIProfile { try mutateLocked { $0.items.removeAll { $0.id == id }; $0.updatedAt = .now; return true } }
    private func mutateLocked(_ edit: (inout PortableAIProfile) throws -> Bool) throws -> PortableAIProfile {
        try lock.withLock { var p = try PrivateJSONDirectory.loadStrict(PortableAIProfile.self, from: fileURL, default: .empty, label: "AI Profile"); if try edit(&p) { try PrivateJSONDirectory.save(p, to: fileURL, in: folder) }; return p }
    }
}

private extension String { var nilIfBlank: String? { let t = trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? nil : t } }
