import CloakControl
import Foundation

/// Executable recipes contain search phrases only. Collection access and execution stay in Cloak.
public struct RenewalRecipe: Codable, Equatable, Sendable, Identifiable {
    public let title: String
    public let phrases: [String]
    public var id: String { title.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current) }

    public init(title: String, phrases: [String]) {
        self.title = title.trimmingCharacters(in: .whitespacesAndNewlines)
        self.phrases = phrases
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }

    public static let builtIn = RenewalRecipe(title: "Renewal review", phrases: [
        "renew", "notice of nonrenewal", "roll over", "rolls over", "extends automatically",
        "automatically extends", "successive terms", "notice of cancellation",
    ])

    /// Safe fictional starter briefs for trying Demo 04 without typing personal contract text.
    public static let sampleBriefs: [(label: String, brief: String)] = [
        (
            "Renewal deadlines",
            "Find auto-renewal clauses, renewal notice windows, and cancellation deadlines across sample residential leases and policies."
        ),
        (
            "Fees & deductibles",
            "Find monthly rent, late fee terms, deductible amounts, and price increase clauses in fictional service agreements."
        ),
        (
            "Termination & liability",
            "Find early termination penalties, indemnification, and liability caps across sample vendor contracts."
        ),
    ]

    public static func validate(title: String, phrases: [String]) throws -> RenewalRecipe {
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        var seen = Set<String>()
        let cleanPhrases = phrases
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && seen.insert($0.lowercased()).inserted }
        guard !cleanTitle.isEmpty,
              cleanTitle.count <= 80,
              (1...12).contains(cleanPhrases.count),
              ([cleanTitle] + cleanPhrases).allSatisfy({ value in
                  !value.isEmpty && value.count <= 100
                      && value.rangeOfCharacter(from: .controlCharacters) == nil
              })
        else {
            throw RecipeError("The draft needs a title and 1–12 short search phrases. Only those two fields are supported.")
        }
        return RenewalRecipe(title: cleanTitle, phrases: cleanPhrases)
    }

    public static func parseDraft(_ text: String) throws -> Self {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidateText: String
        if let fenceStart = trimmed.range(of: "```") {
            let afterStart = trimmed[fenceStart.upperBound...]
            let bodyStart = afterStart.firstIndex(of: "\n").map { afterStart.index(after: $0) } ?? afterStart.startIndex
            if let fenceEnd = trimmed[bodyStart...].range(of: "```") {
                candidateText = String(trimmed[bodyStart..<fenceEnd.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
            } else {
                candidateText = trimmed
            }
        } else if let openBrace = trimmed.firstIndex(of: "{"),
                  let closeBrace = trimmed.lastIndex(of: "}"),
                  openBrace < closeBrace
        {
            candidateText = String(trimmed[openBrace...closeBrace])
        } else {
            candidateText = trimmed
        }

        let data = Data(candidateText.utf8)
        guard data.count <= 12_000,
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              Set(object.keys) == Set(["title", "phrases"]),
              let recipe = try? JSONDecoder().decode(Self.self, from: data)
        else {
            throw RecipeError("The draft needs a title and 1–12 short search phrases. Only those two fields are supported.")
        }
        return try validate(title: recipe.title, phrases: recipe.phrases)
    }

    /// No collection, computer information, project, file paths or chat history enters this builder.
    public static func draftingPrompt(brief: String) -> String {
        """
        Draft a local document-review recipe for this brief.
        \(brief)

        Fictional example: “This sample agreement renews annually. Written notice of nonrenewal is due 30 days before expiry.”
        Return one JSON object containing exactly "title" (a short name) and "phrases" (1–12 short phrases that identify relevant clauses). These are literal search phrases for a local reader. Supply no executable code, file paths, URLs, or other fields.
        """
    }

    public static func draftConversation(brief: String, model: String) -> Conversation {
        var conversation = Conversation()
        conversation.near = true
        conversation.nearModel = model
        conversation.turns = [Turn(original: draftingPrompt(brief: brief), reworded: nil)]
        return conversation
    }

    public struct Source: Identifiable, Sendable {
        public let name: String
        public let hits: [LocalFolderRAGHit]
        public let hadText: Bool
        public var id: String { name }
    }

    public func run(in folders: [String], index: LocalFolderRAGIndex = .shared) -> [Source] {
        index.documents(folders: folders).map { document in
            let hits = document.passages.filter { hit in
                phrases.contains { phrase in
                    hit.passage.range(of: phrase, options: [.caseInsensitive, .diacriticInsensitive]) != nil
                }
            }
            return Source(name: document.relativePath, hits: hits, hadText: !document.passages.isEmpty)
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
        guard validated.id != RenewalRecipe.builtIn.id else {
            throw RecipeError("Choose a name different from the built-in recipe.")
        }
        var recipes = try load()
        if let replacingID = existingID,
           let replaceIdx = recipes.firstIndex(where: { $0.id == replacingID })
        {
            if validated.id != replacingID, recipes.contains(where: { $0.id == validated.id }) {
                throw RecipeError("A different recipe already has this name. Give the recipe its own name.")
            }
            recipes[replaceIdx] = validated
        } else if let existing = recipes.first(where: { $0.id == validated.id }) {
            if existing == validated { return }
            throw RecipeError("A different recipe already has this name. Give the new recipe its own name.")
        } else {
            recipes.append(validated)
        }
        try persist(recipes)
    }

    public func delete(id: String) throws {
        guard id != RenewalRecipe.builtIn.id else {
            throw RecipeError("The built-in recipe cannot be deleted.")
        }
        var recipes = try load()
        recipes.removeAll { $0.id == id }
        try persist(recipes)
    }

    public func replaceAll(_ recipes: [RenewalRecipe]) throws {
        let filtered = recipes.filter { $0.id != RenewalRecipe.builtIn.id }
        try persist(filtered)
    }

    private func persist(_ recipes: [RenewalRecipe]) throws {
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        try Places.writeOwnerOnlyAtomically(try JSONEncoder().encode(recipes), to: file)
    }
}
