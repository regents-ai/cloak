import Foundation
import CloakControl

/// Executable recipes contain search phrases only. Collection access and execution stay in Cloak.
public struct RenewalRecipe: Codable, Equatable, Sendable, Identifiable {
    public let title: String
    public let phrases: [String]
    public var id: String { title.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current) }

    public static let builtIn = RenewalRecipe(title: "Renewal review", phrases: [
        "renew", "notice of nonrenewal", "roll over", "rolls over", "extends automatically",
        "automatically extends", "successive terms", "notice of cancellation"
    ])

    public static func parseDraft(_ text: String) throws -> Self {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let objectText: String
        if trimmed.hasPrefix("\u{60}\u{60}\u{60}"), trimmed.hasSuffix("\u{60}\u{60}\u{60}"), let firstLine = trimmed.firstIndex(of: "\n") {
            objectText = String(trimmed[trimmed.index(after: firstLine)..<trimmed.index(trimmed.endIndex, offsetBy: -3)])
        } else { objectText = trimmed }
        let data = Data(objectText.utf8)
        guard data.count <= 12_000, let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              Set(object.keys) == Set(["title","phrases"]),
              let recipe = try? JSONDecoder().decode(Self.self, from: data),
              !recipe.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              recipe.title.count <= 80, (1...12).contains(recipe.phrases.count),
              ([recipe.title] + recipe.phrases).allSatisfy({ value in
                  !value.trimmingCharacters(in: .whitespaces).isEmpty && value.count <= 100
                      && value.rangeOfCharacter(from: .controlCharacters) == nil
              }) else { throw RecipeError("The draft needs a title and 1–12 short search phrases. Only those two fields are supported.") }
        return Self(title: recipe.title.trimmingCharacters(in: .whitespaces), phrases: recipe.phrases.map { $0.trimmingCharacters(in: .whitespaces) })
    }

    /// No collection, computer information, project, file paths or chat history enters this builder.
    public static func draftingPrompt(brief: String) -> String {
        """
        Draft a local renewal-review recipe for this brief.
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

    public func save(_ recipe: RenewalRecipe) throws {
        guard recipe.id != RenewalRecipe.builtIn.id else { throw RecipeError("Choose a name different from the built-in recipe.") }
        var recipes = try load()
        if let existing = recipes.first(where: { $0.id == recipe.id }) {
            if existing == recipe { return }
            throw RecipeError("A different recipe already has this name. Give the new recipe its own name.")
        }
        recipes.append(recipe)
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        try Places.writeOwnerOnlyAtomically(try JSONEncoder().encode(recipes), to: file)
    }
}
