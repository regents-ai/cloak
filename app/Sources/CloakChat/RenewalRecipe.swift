import CloakControl
import Foundation

public struct RenewalRecipe: Codable, Equatable, Sendable, Identifiable {
    public let title: String
    public let phrases: [String]
    public var id: String { title.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current) }

    public init(title: String, phrases: [String]) {
        self.title = title.trimmingCharacters(in: .whitespacesAndNewlines)
        self.phrases = phrases.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
    }

    public static let builtIn = RenewalRecipe(title: "Renewal review", phrases: [
        "renew", "notice of nonrenewal", "roll over", "rolls over", "extends automatically",
        "automatically extends", "successive terms", "notice of cancellation",
    ])

    public static let sampleBriefs: [(label: String, brief: String)] = [
        ("Renewal deadlines", "Find auto-renewal clauses, renewal notice windows, and cancellation deadlines across sample residential leases and policies."),
        ("Fees & deductibles", "Find monthly rent, late fee terms, deductible amounts, and price increase clauses in fictional service agreements."),
        ("Termination & liability", "Find early termination penalties, indemnification, and liability caps across sample vendor contracts."),
    ]

    private static let invalidDraftMsg = "The draft needs a title and 1–12 short search phrases. Only those two fields are supported."

    public static func validate(title: String, phrases: [String]) throws -> RenewalRecipe {
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        var seen = Set<String>()
        let cleanPhrases = phrases.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty && seen.insert($0.lowercased()).inserted }
        guard !cleanTitle.isEmpty, cleanTitle.count <= 80, (1...12).contains(cleanPhrases.count),
              ([cleanTitle] + cleanPhrases).allSatisfy({ !$0.isEmpty && $0.count <= 100 && $0.rangeOfCharacter(from: .controlCharacters) == nil })
        else { throw RecipeError(invalidDraftMsg) }
        return RenewalRecipe(title: cleanTitle, phrases: cleanPhrases)
    }

    public static func parseDraft(_ text: String) throws -> Self {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidate: String
        if let fenceStart = trimmed.range(of: "```") {
            let after = trimmed[fenceStart.upperBound...]
            let start = after.firstIndex(of: "\n").map { after.index(after: $0) } ?? after.startIndex
            candidate = trimmed[start...].range(of: "```").map { String(trimmed[start..<$0.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines) } ?? trimmed
        } else if let open = trimmed.firstIndex(of: "{"), let close = trimmed.lastIndex(of: "}"), open < close {
            candidate = String(trimmed[open...close])
        } else { candidate = trimmed }

        let data = Data(candidate.utf8)
        guard data.count <= 12_000, let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              Set(obj.keys) == ["title", "phrases"], let recipe = try? JSONDecoder().decode(Self.self, from: data)
        else { throw RecipeError(invalidDraftMsg) }
        return try validate(title: recipe.title, phrases: recipe.phrases)
    }

    public static func draftingPrompt(brief: String) -> String {
        """
        Draft a local document-review recipe for this brief.
        \(brief)

        Fictional example: “This sample agreement renews annually. Written notice of nonrenewal is due 30 days before expiry.”
        Return one JSON object containing exactly "title" (a short name) and "phrases" (1–12 short phrases that identify relevant clauses). These are literal search phrases for a local reader. Supply no executable code, file paths, URLs, or other fields.
        """
    }

    public static func draftConversation(brief: String, model: String) -> Conversation {
        var c = Conversation(); c.near = true; c.nearModel = model
        c.turns = [Turn(original: draftingPrompt(brief: brief), reworded: nil)]
        return c
    }

    public struct Source: Identifiable, Sendable {
        public let name: String
        public let hits: [LocalFolderRAGHit]
        public let hadText: Bool
        public var id: String { name }
    }

    public func run(in folders: [String], index: LocalFolderRAGIndex = .shared) -> [Source] {
        index.documents(folders: folders).map { doc in
            let hits = doc.passages.filter { hit in
                phrases.contains { hit.passage.range(of: $0, options: [.caseInsensitive, .diacriticInsensitive]) != nil }
            }
            return Source(name: doc.relativePath, hits: hits, hadText: !doc.passages.isEmpty)
        }
    }

    public static func reportText(_ entries: [Source], title: String) -> String {
        ([title] + entries.map { entry in
            ([entry.name] + (entry.hits.isEmpty
                ? [entry.hadText ? "No matching clause found in indexed passages. Review the original." : "No readable passages. Review the original."]
                : entry.hits.map { "\($0.citation)\n\($0.passage)" })).joined(separator: "\n")
        }).joined(separator: "\n\n")
    }
}

public struct RecipeError: LocalizedError, Sendable {
    public let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

@MainActor public struct RenewalRecipeShelf {
    public let file: URL
    public init(file: URL = Places.support.appending(path: "Recipes/renewal.json")) { self.file = file }

    public func load() throws -> [RenewalRecipe] {
        guard FileManager.default.fileExists(atPath: file.path) else { return [] }
        return try JSONDecoder().decode([RenewalRecipe].self, from: Data(contentsOf: file))
    }

    public func save(_ recipe: RenewalRecipe, replacing existingID: String? = nil) throws {
        let validated = try RenewalRecipe.validate(title: recipe.title, phrases: recipe.phrases)
        guard validated.id != RenewalRecipe.builtIn.id else { throw RecipeError("Choose a name different from the built-in recipe.") }
        var recipes = try load()
        if let replacingID = existingID, let idx = recipes.firstIndex(where: { $0.id == replacingID }) {
            if validated.id != replacingID, recipes.contains(where: { $0.id == validated.id }) {
                throw RecipeError("A different recipe already has this name. Give the recipe its own name.")
            }
            recipes[idx] = validated
        } else if let existing = recipes.first(where: { $0.id == validated.id }) {
            if existing == validated { return }
            throw RecipeError("A different recipe already has this name. Give the new recipe its own name.")
        } else { recipes.append(validated) }
        try persist(recipes)
    }

    public func delete(id: String) throws {
        guard id != RenewalRecipe.builtIn.id else { throw RecipeError("The built-in recipe cannot be deleted.") }
        var recipes = try load(); recipes.removeAll { $0.id == id }; try persist(recipes)
    }

    public func replaceAll(_ recipes: [RenewalRecipe]) throws {
        try persist(recipes.filter { $0.id != RenewalRecipe.builtIn.id })
    }

    private func persist(_ recipes: [RenewalRecipe]) throws {
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        try Places.writeOwnerOnlyAtomically(try JSONEncoder().encode(recipes), to: file)
    }
}
