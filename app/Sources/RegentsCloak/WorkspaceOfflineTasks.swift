import AVFAudio
import CloakChat
import Foundation
import Speech
import Translation

enum WorkspaceOfflineTasks {
    static let english = Locale.Language(identifier: "en")
    static let french = Locale.Language(identifier: "fr")

    static func translate(_ input: String) async throws -> String {
        let text = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { throw RecipeError("Enter English text to translate.") }
        guard text.count <= 8_000 else { throw RecipeError("Translate up to 8,000 characters at a time.") }
        switch await LanguageAvailability().status(from: english, to: french) {
        case .installed: break
        case .supported: throw RecipeError("Download English and French translation languages first.")
        case .unsupported: throw RecipeError("English to French is unsupported on this device.")
        @unknown default: throw RecipeError("The translation languages are unavailable.")
        }
        let session = TranslationSession(installedSource: english, target: french)
        let output = try await session.translate(text).targetText
        try Task.checkCancellation()
        guard !output.isEmpty else { throw RecipeError("The translation engine returned no text.") }
        return output
    }

    static func checkTranslation() async throws -> String {
        let output = try await translate("Thank you.")
        guard output.localizedCaseInsensitiveContains("merci") else {
            throw RecipeError("The translation sample produced an unexpected answer. Try again before travel.")
        }
        return output
    }

    private static func englishTranscriber() async throws -> (Locale, SpeechTranscriber) {
        guard SpeechTranscriber.isAvailable,
              let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en-US")) else {
            throw RecipeError("English on-device transcription is unavailable on this Mac.")
        }
        return (locale, SpeechTranscriber(locale: locale, preset: .transcription))
    }

    static func prepareTranscription() async throws {
        let (locale, transcriber) = try await englishTranscriber()
        _ = try await AssetInventory.reserve(locale: locale)
        if let installer = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
            try await installer.downloadAndInstall()
        }
        guard await AssetInventory.status(forModules: [transcriber]) == .installed else {
            throw RecipeError("English transcription assets are still unavailable.")
        }
    }

    static func checkTranscription(sample: URL?) async throws -> String {
        guard let sample else { throw RecipeError("The sample recording is missing from this installation.") }
        let (_, transcriber) = try await englishTranscriber()
        guard await AssetInventory.status(forModules: [transcriber]) == .installed else {
            throw RecipeError("Choose Prepare English transcription, then test again.")
        }
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        async let collected: String = {
            var words = [String]()
            for try await result in transcriber.results where result.isFinal {
                words.append(String(result.text.characters))
            }
            return words.joined(separator: " ")
        }()
        do {
            let file = try AVAudioFile(forReading: sample)
            guard let end = try await analyzer.analyzeSequence(from: file) else {
                throw RecipeError("The sample recording could not be decoded.")
            }
            try await analyzer.finalizeAndFinish(through: end)
            let text = try await collected
            try Task.checkCancellation()
            guard text.localizedCaseInsensitiveContains("library") && text.localizedCaseInsensitiveContains("open") else {
                throw RecipeError("The transcription sample could not be recognized.")
            }
            return text
        } catch {
            await analyzer.cancelAndFinishNow()
            throw error
        }
    }

    @concurrent
    static func checkDocuments(folder: URL, recipe: RenewalRecipe?, index: LocalFolderRAGIndex = .shared) async throws -> String {
        let roots = [LocalFolderRAGIndex.canonicalPath(folder.path)]
        let documents = try index.documents(folders: roots, check: { try Task.checkCancellation() })
        guard !documents.isEmpty else { throw RecipeError("No indexed documents in \(folder.lastPathComponent).") }
        var samples: [LocalFolderRAGHit] = []
        for document in documents {
            try Task.checkCancellation()
            if let hit = document.passages.first, LocalLibraryOriginal.read(hit, folders: roots) != nil { samples.append(hit) }
        }
        let coverage = "\(samples.count) of \(documents.count) indexed \(documents.count == 1 ? "document" : "documents") readable."
        guard !samples.isEmpty else { throw RecipeError(coverage + " Open the originals before disconnecting.") }
        let outcome: String
        if let recipe {
            let rows = recipe.run(in: roots, index: index)
            guard Set(rows.map(\.name)) == Set(documents.map(\.relativePath)) else { throw RecipeError("The collection changed. Run the check again.") }
            let matched = rows.filter { !$0.hits.isEmpty }
            for source in matched {
                for hit in source.hits {
                    try Task.checkCancellation()
                    guard LocalLibraryOriginal.read(hit, folders: roots) != nil else {
                        throw RecipeError("Could not reopen \(hit.formattedHeader). Run the check again.")
                    }
                }
            }
            if let first = matched.first?.hits.first {
                outcome = "“\(recipe.title)” matched \(matched.count) \(matched.count == 1 ? "document" : "documents"). Verified \(first.formattedHeader)."
            } else {
                outcome = "“\(recipe.title)” found no matching clause in the indexed passages."
            }
        } else {
            var opened: LocalFolderRAGHit?
            for sample in samples {
                try Task.checkCancellation()
                let terms = sample.passage.split(whereSeparator: \.isWhitespace).prefix(12).joined(separator: " ")
                let hits = index.search(query: terms, folders: roots, refreshIndex: false, includeWikilinkNeighbors: false)
                if let hit = hits.first(where: { $0.id == sample.id && $0.passage == sample.passage }),
                   LocalLibraryOriginal.read(hit, folders: roots) != nil {
                    opened = hit
                    break
                }
            }
            guard let opened else { throw RecipeError(coverage + " Document search could not reopen a cited result.") }
            outcome = "Document search reopened \(opened.formattedHeader)."
        }
        try Task.checkCancellation()
        let result = coverage + " " + outcome
        guard samples.count == documents.count else { throw RecipeError(result + " Review the unreadable originals before disconnecting.") }
        return result
    }
}
