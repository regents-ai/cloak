import Foundation

public struct ProjectProfile: Codable, Equatable, Hashable, Identifiable, Sendable {
    public enum RoutePreference: String, CaseIterable, Identifiable, Codable, Sendable {
        case keepCurrent, local, near, venice, surplus, boundless, zkapi
        public var id: Self { self }

        public var title: String {
            switch self {
            case .keepCurrent: "Keep current mode"; case .local: "Local ($0 · on this Mac)"
            case .near: "NEAR AI"; case .venice: "Venice (Base USDC)"; case .surplus: "Surplus (Base USDC / Key)"
            case .boundless: "Boundless (Tempo USDC.e)"; case .zkapi: "Anon Inference"
            }
        }
        public var shortTitle: String {
            switch self {
            case .keepCurrent: "Any mode"; case .local: "Local ($0)"; case .near: "NEAR AI"
            case .venice: "Venice"
            case .surplus: "Surplus"
            case .boundless: "Boundless · Tempo"
            case .zkapi: "Anon Inference"
            }
        }
    }

    public var id: UUID
    public var name: String
    public var approvedFolders: [String]
    public var privateTerms: String
    public var route: RoutePreference
    public var doorModelOverride, localNotes: String
    public var createdAt, updatedAt: Date

    public static let nameLimit = 120
    public static let doorModelOverrideLimit = 160
    public static let privateTermsLimit = 4_000
    public static let localNotesLimit = 1_500

    public init(
        id: UUID = UUID(), name: String, approvedFolders: [String] = [], privateTerms: String = "",
        route: RoutePreference = .keepCurrent, doorModelOverride: String = "", localNotes: String = "",
        createdAt: Date = .now, updatedAt: Date = .now
    ) {
        self.id = id; self.name = Self.trimmedClamped(name, limit: Self.nameLimit)
        self.approvedFolders = Self.deduplicatedPaths(approvedFolders)
        self.privateTerms = Self.trimmedClamped(privateTerms, limit: Self.privateTermsLimit)
        self.route = route; self.doorModelOverride = Self.trimmedClamped(doorModelOverride, limit: Self.doorModelOverrideLimit)
        self.localNotes = Self.clampedNotes(localNotes); self.createdAt = createdAt; self.updatedAt = updatedAt
    }

    public var parsedPrivateTerms: [String] {
        privateTerms.split { $0 == "," || $0 == "\n" || $0 == ";" }
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { $0.count >= 2 }
    }

    public var localContextBlock: String? {
        let trimmed = localNotes.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : "[Project Profile: \(name)]\n\(trimmed)"
    }

    public var summaryParts: [String] {
        var parts: [String] = []
        if route != .keepCurrent { parts.append(route.shortTitle) }
        if !approvedFolders.isEmpty { parts.append(approvedFolders.count == 1 ? "1 folder" : "\(approvedFolders.count.formatted()) folders") }
        let terms = parsedPrivateTerms.count
        if terms > 0 { parts.append(terms == 1 ? "1 shielded term" : "\(terms.formatted()) shielded terms") }
        if !localNotes.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { parts.append("Local notes") }
        return parts
    }

    public static func clampLength(_ text: String, limit: Int) -> String {
        text.count > limit ? String(text.prefix(limit)) : text
    }

    public static func trimmedClamped(_ text: String, limit: Int) -> String {
        clampLength(text.trimmingCharacters(in: .whitespacesAndNewlines), limit: limit)
    }

    public static func clampedNotes(_ text: String) -> String {
        trimmedClamped(text, limit: localNotesLimit)
    }

    public static func deduplicatedPaths(_ paths: [String]) -> [String] {
        var seen = Set<String>()
        return paths.compactMap { p in
            let t = p.trimmingCharacters(in: .whitespacesAndNewlines)
            return (!t.isEmpty && seen.insert(t).inserted) ? t : nil
        }
    }
}

public enum ProjectProfileResolver {
    public static func effectiveApprovedFolders(active: ProjectProfile?, globalFolders: [String]) -> [String] {
        active?.approvedFolders ?? globalFolders
    }

    public static func mergedPrivateTermsRaw(active: ProjectProfile?, globalTermsRaw: String) -> String {
        guard let active, !active.privateTerms.isEmpty else { return globalTermsRaw }
        return globalTermsRaw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? active.privateTerms : "\(globalTermsRaw)\n\(active.privateTerms)"
    }

    public static func effectiveDoorModel(active: ProjectProfile?, globalModel: String?) -> String? {
        if let override = active?.doorModelOverride.trimmingCharacters(in: .whitespacesAndNewlines), !override.isEmpty { return override }
        let global = globalModel?.trimmingCharacters(in: .whitespacesAndNewlines)
        return (global?.isEmpty == false) ? global : nil
    }
}
