import Foundation
import FoundationModels

public enum AppleFoundationStatus: Equatable, Sendable {
    case available, deviceNotEligible, appleIntelligenceNotEnabled, modelNotReady, unavailable(String)

    public var isAvailable: Bool { self == .available }

    public var pillLabel: String {
        switch self {
        case .available: "Ready"; case .deviceNotEligible: "Not eligible"
        case .appleIntelligenceNotEnabled: "Turned off"; case .modelNotReady: "Preparing"; case .unavailable: "Unavailable"
        }
    }

    public var explanation: String {
        switch self {
        case .available: "Apple’s built-in on-device language model is ready on this Mac (zero download required)."
        case .deviceNotEligible: "This Mac is not eligible for Apple Intelligence. Use Cloak’s built-in local models instead."
        case .appleIntelligenceNotEnabled: "Apple Intelligence is turned off. Turn it on in System Settings → Apple Intelligence & Siri, or use a Cloak local model."
        case .modelNotReady: "macOS is still preparing or downloading Apple Intelligence on this Mac. Try again once it finishes, or use a Cloak local model."
        case .unavailable(let detail): detail
        }
    }

    public var canOpenSystemSettings: Bool { self == .appleIntelligenceNotEnabled || self == .modelNotReady }
}

public struct AppleFoundationError: LocalizedError, Equatable, Sendable {
    public let status: AppleFoundationStatus?
    public let message: String
    public init(status: AppleFoundationStatus? = nil, message: String) { self.status = status; self.message = message }
    public var errorDescription: String? { message }
}

public enum AppleFoundationEngine {
    public static let displayLabel = "Apple Intelligence (on-device)"
    public static let maxGroundedPassages = 4
    public static let maxGroundedCharacters = 4_600
    public static let maxProfileTranscriptCharacters = 4_200

    @Generable(description: "One durable personal profile item about the user extracted from an exported conversation.")
    public struct GeneratedProfileCandidate: Sendable {
        @Guide(description: "Category key: about_me, how_i_work, my_projects, what_ive_learned, or my_instructions")
        public var category: String
        @Guide(description: "One concise, durable sentence about the user (no secrets or third-party personal data)")
        public var text: String
        @Guide(description: "Short verbatim quote copied word-for-word from a User line in the conversation")
        public var quote: String
    }

    @Generable(description: "A list of up to 5 durable personal profile items about the user.")
    public struct GeneratedProfileBatch: Sendable {
        @Guide(description: "Up to 5 durable personal facts, preferences, projects, learned insights, or AI instructions")
        public var items: [GeneratedProfileCandidate]
    }

    @Generable(description: "A local document-review recipe containing a short title and literal clause search phrases.")
    public struct GeneratedRecipeDraft: Sendable {
        @Guide(description: "Short descriptive title of 2 to 6 words")
        public var title: String
        @Guide(description: "Between 3 and 10 short literal search phrases that appear in relevant contract clauses")
        public var phrases: [String]
    }

    public static func currentStatus() -> AppleFoundationStatus { mapAvailability(SystemLanguageModel.default.availability) }

    static func mapAvailability(_ availability: SystemLanguageModel.Availability) -> AppleFoundationStatus {
        switch availability {
        case .available: .available
        case .unavailable(let reason):
            switch reason {
            case .deviceNotEligible: .deviceNotEligible
            case .appleIntelligenceNotEnabled: .appleIntelligenceNotEnabled
            case .modelNotReady: .modelNotReady
            @unknown default: .unavailable("Apple Intelligence is currently unavailable on this Mac.")
            }
        }
    }

    public static func requireAvailable(status: AppleFoundationStatus = currentStatus()) throws {
        guard status == .available else { throw AppleFoundationError(status: status, message: status.explanation) }
    }

    private static func streamText(instructions: String, prompt: String, onPartial: (@Sendable (String) -> Void)?) async throws -> String {
        let session = LanguageModelSession(model: .default, instructions: instructions)
        var latest = ""
        for try await snapshot in session.streamResponse(to: prompt) {
            try Task.checkCancellation(); latest = snapshot.content; onPartial?(latest)
        }
        let finalText = latest.trimmingCharacters(in: .whitespacesAndNewlines)
        return finalText.isEmpty ? "No answer returned." : finalText
    }

    public static func answerGrounded(
        question: String, hits: [LocalFolderRAGHit], onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws -> (text: String, citedIndices: [Int], chosenHits: [LocalFolderRAGHit]) {
        try requireAvailable()
        let trimmed = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw AppleFoundationError(message: "Enter a question first.") }
        let chosenHits = LocalLibraryGrounding.boundedPassages(from: hits, maxCount: maxGroundedPassages, maxTotalCharacters: maxGroundedCharacters)
        guard !chosenHits.isEmpty else { throw AppleFoundationError(message: "No matching source passages.") }
        let finalText = try await streamText(
            instructions: "Answer strictly from the provided verified local passages. Cite claims inline with [1], [2], etc. Never invent details not present in the passages.",
            prompt: LocalLibraryGrounding.synthesisPrompt(question: trimmed, hits: chosenHits), onPartial: onPartial)
        return (finalText, LocalLibraryGrounding.extractCitationIndices(from: finalText, upperBound: chosenHits.count), chosenHits)
    }

    public struct BoundedPrompt: Equatable, Sendable { public let prompt: String; public let truncatedContext: Bool, includedProfile: Bool, includedFolders: Bool }

    public static func boundedPrompt(userPrompt: String, attachedContext: String? = nil, profileContext: String? = nil, folderContext: String? = nil, maxCharacters: Int = maxGroundedCharacters) -> BoundedPrompt {
        let cap = max(1, maxCharacters), cut = "\n… [truncated]"
        let q = userPrompt.trimmingCharacters(in: .whitespacesAndNewlines), clip = attachedContext?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let prof = profileContext?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "", fold = folderContext?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let primary = q.isEmpty ? clip : q, secondary = q.isEmpty ? "" : clip
        var truncated = primary.count > cap, body = truncated ? String(primary.prefix(cap)) : primary
        if !secondary.isEmpty {
            let avail = cap - body.count - 10
            if avail >= secondary.count { body += "\n\n```\n\(secondary)\n```" }
            else if avail > cut.count + 20 { body += "\n\n```\n\(String(secondary.prefix(avail - cut.count)))\(cut)\n```"; truncated = true }
            else { truncated = true }
        }
        let fOpen = "[Local Folder Context (RAG)]\n", fClose = "\n[/Local Folder Context]\n\n", pOpen = "[Portable AI Profile (Local Only)]\n", pClose = "\n[/Portable AI Profile]\n\n"
        let aux = max(0, cap - body.count), fOver = fold.isEmpty ? 0 : fOpen.count + fClose.count, pOver = prof.isEmpty ? 0 : pOpen.count + pClose.count
        func trim(_ s: String, _ b: Int) -> (String?, Bool) {
            guard !s.isEmpty, b >= 40 else { return (nil, !s.isEmpty) }
            return s.count <= b ? (s, false) : (b > cut.count + 20 ? (String(s.prefix(b - cut.count)) + cut, true) : (nil, true))
        }
        var foldOut: String?, profOut: String?
        if !fold.isEmpty && !prof.isEmpty {
            let avail = max(0, aux - fOver - pOver), pT = min(prof.count, avail / 3), fB = min(fold.count, max(0, avail - pT))
            let (f, ft) = trim(fold, fB), (p, pt) = trim(prof, max(0, avail - fB)); foldOut = f; profOut = p; if ft || pt { truncated = true }
        } else if !fold.isEmpty { let (f, ft) = trim(fold, max(0, aux - fOver)); foldOut = f; if ft { truncated = true } }
        else if !prof.isEmpty { let (p, pt) = trim(prof, max(0, aux - pOver)); profOut = p; if pt { truncated = true } }
        let out = (foldOut.map { "\(fOpen)\($0)\(fClose)" } ?? "") + (profOut.map { "\(pOpen)\($0)\(pClose)" } ?? "") + body
        return BoundedPrompt(prompt: out, truncatedContext: truncated, includedProfile: profOut != nil, includedFolders: foldOut != nil)
    }

    public static func boundRawPrompt(_ prompt: String, maxCharacters: Int = maxGroundedCharacters) -> String {
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines); guard trimmed.count > maxCharacters else { return trimmed }
        var rest = trimmed
        func extract(_ open: String, _ close: String) -> String? {
            guard let s = rest.range(of: open), let e = rest.range(of: close, range: s.upperBound..<rest.endIndex) else { return nil }
            let inner = String(rest[s.upperBound..<e.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
            rest.removeSubrange(s.lowerBound..<e.upperBound); rest = rest.trimmingCharacters(in: .whitespacesAndNewlines); return inner
        }
        let folders = extract("[Local Folder Context (RAG)]", "[/Local Folder Context]"), profile = extract("[Portable AI Profile (Local Only)]", "[/Portable AI Profile]")
        guard folders != nil || profile != nil else { return String(trimmed.prefix(maxCharacters)) }
        return boundedPrompt(userPrompt: rest, profileContext: profile, folderContext: folders, maxCharacters: maxCharacters).prompt
    }

    public static func answerPrompt(_ prompt: String, onPartial: (@Sendable (String) -> Void)? = nil) async throws -> String {
        try requireAvailable()
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw AppleFoundationError(message: "Enter a prompt first.") }
        return try await streamText(
            instructions: "Answer concisely, accurately, and directly on this Mac. If provided local folder excerpts or AI Profile context, use them faithfully and never invent missing facts.",
            prompt: boundRawPrompt(trimmed, maxCharacters: maxGroundedCharacters), onPartial: onPartial)
    }

    public static func extractProfileCandidates(
        from conversation: ImportedConversation,
        scrub: @Sendable (String) -> (scrubbed: String, count: Int) = { ($0, 0) },
        detectSecrets: @Sendable (String) -> [String] = { _ in [] }
    ) async throws -> [AIProfileItem] {
        try requireAvailable()
        let extraction = conversation.extractionTranscript(maxChars: maxProfileTranscriptCharacters, scrub: scrub)
        let transcript = extraction.text
        guard !transcript.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return [] }
        let session = LanguageModelSession(
            model: .default,
            instructions: "Extract only durable personal profile items stated by the User. Exclude one-off debugging errors, secrets, passwords, API keys, and third-party personal details. Copy verbatim quotes from User lines.")
        let prompt = "Analyze this exported \(conversation.provider.label) conversation (\"\(conversation.title)\") and propose up to 5 durable personal profile items about the User.\n\nConversation:\n\(transcript)"
        let response = try await session.respond(to: prompt, generating: GeneratedProfileBatch.self)
        try Task.checkCancellation()
        return AIProfileExtractor.buildVerifiedCandidates(
            rawEntries: response.content.items.map { ($0.category, $0.text, $0.quote) },
            conversation: conversation, scrubbedTranscript: transcript,
            admittedUserMessages: extraction.admittedUserMessages,
            secretsRedacted: extraction.secretsRedacted, detectSecrets: detectSecrets)
    }

    public static func draftRecipe(brief: String) async throws -> RenewalRecipe {
        try requireAvailable()
        let clean = brief.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, clean.count <= 2_000 else { throw RecipeError("Describe the recipe in 1–2,000 characters.") }
        let session = LanguageModelSession(
            model: .default,
            instructions: "Generate literal document search phrases for a local contract reader. Never output code, URLs, or file paths.")
        let prompt = "Draft a local document-review recipe for this brief:\n\(clean)\n\nFictional example: “This sample agreement renews annually. Written notice of nonrenewal is due 30 days before expiry.”"
        let response = try await session.respond(to: prompt, generating: GeneratedRecipeDraft.self)
        try Task.checkCancellation()
        return try RenewalRecipe.validate(title: response.content.title, phrases: response.content.phrases)
    }

    public static func selectPassages(question: String, hits: [LocalFolderRAGHit]) async throws -> [LocalFolderRAGHit] {
        try requireAvailable()
        let candidates = LocalLibraryGrounding.boundedPassages(from: hits, maxCount: maxGroundedPassages, maxTotalCharacters: maxGroundedCharacters)
        guard !candidates.isEmpty else { return [] }
        let response = try await LanguageModelSession(model: .default).respond(to: LocalLibraryGrounding.selectionPrompt(question: question, hits: candidates))
        try Task.checkCancellation()
        return LocalLibraryGrounding.parseSelectionIndices(from: response.content, upperBound: candidates.count).map { candidates[$0 - 1] }
    }
}
