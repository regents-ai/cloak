import Foundation

/// One parsed conversation from a local ChatGPT or Claude export file.
public struct ImportedConversation: Identifiable, Equatable, Sendable {
    public enum Provider: String, Codable, Equatable, Sendable {
        case chatGPT
        case claude
        case privateInbox

        public var label: String {
            switch self {
            case .chatGPT: "ChatGPT"
            case .claude: "Claude"
            case .privateInbox: "Private Inbox"
            }
        }

        public var sourceKind: AIProfileItem.SourceKind {
            switch self {
            case .chatGPT: .chatGPT
            case .claude: .claude
            case .privateInbox: .privateInbox
            }
        }
    }

    public struct Message: Equatable, Sendable {
        public enum Role: String, Equatable, Sendable {
            case user
            case assistant
        }

        public let role: Role
        public let text: String
        public let timestamp: Date?

        public init(role: Role, text: String, timestamp: Date? = nil) {
            self.role = role
            self.text = text
            self.timestamp = timestamp
        }
    }

    public let id: String
    public let provider: Provider
    public let title: String
    public let createdAt: Date?
    public let updatedAt: Date?
    public let messages: [Message]
    public let secretKinds: [String]

    public init(
        id: String,
        provider: Provider,
        title: String,
        createdAt: Date?,
        updatedAt: Date?,
        messages: [Message],
        secretKinds: [String] = []
    ) {
        self.id = id
        self.provider = provider
        self.title = title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Untitled conversation" : title.trimmingCharacters(in: .whitespacesAndNewlines)
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.messages = messages
        self.secretKinds = secretKinds
    }

    public var userMessageCount: Int {
        messages.count { $0.role == .user }
    }

    public var characterCount: Int {
        messages.reduce(0) { $0 + $1.text.count }
    }

    public var hasSecretWarnings: Bool {
        !secretKinds.isEmpty
    }

    public var effectiveDate: Date? {
        updatedAt ?? createdAt ?? messages.compactMap(\.timestamp).last
    }

    /// Bounded, scrubbed transcript paired with the exact individual admitted user
    /// message bodies used for strict single-message quote provenance verification.
    public struct ExtractionTranscript: Equatable, Sendable {
        public let text: String
        public let admittedUserMessages: [String]
        public let secretsRedacted: Int

        public init(text: String, admittedUserMessages: [String], secretsRedacted: Int) {
            self.text = text
            self.admittedUserMessages = admittedUserMessages
            self.secretsRedacted = secretsRedacted
        }
    }

    /// Builds a bounded transcript centered on the user's own messages (with brief assistant context),
    /// scrubbing detected secrets before the text is analyzed by a local model, and returning each
    /// admitted, clipped, scrubbed user message separately for strict quote provenance checks.
    public func extractionTranscript(
        maxChars: Int = 8_000,
        scrub: (String) -> (scrubbed: String, count: Int) = { ($0, 0) }
    ) -> ExtractionTranscript {
        var lines: [String] = []
        var admittedUserMessages: [String] = []
        var used = 0
        var totalSecrets = 0

        for message in messages {
            let roleLabel = message.role == .user ? "User" : "Assistant"
            let rawLimit = message.role == .user ? 1_400 : 360
            let trimmed = message.text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            let clipped = trimmed.count > rawLimit ? String(trimmed.prefix(rawLimit)) + "…" : trimmed
            let (scrubbed, count) = scrub(clipped)
            totalSecrets += count
            let entry = "\(roleLabel): \(scrubbed)"
            if !lines.isEmpty && used + entry.count + 2 > maxChars {
                break
            }
            lines.append(entry)
            if message.role == .user {
                admittedUserMessages.append(scrubbed)
            }
            used += entry.count + 2
        }

        return ExtractionTranscript(
            text: lines.joined(separator: "\n\n"),
            admittedUserMessages: admittedUserMessages,
            secretsRedacted: totalSecrets
        )
    }

    /// Builds a bounded transcript centered on the user's own messages (with brief assistant context),
    /// scrubbing detected secrets before the text is analyzed by a local model.
    public func transcriptForExtraction(
        maxChars: Int = 8_000,
        scrub: (String) -> (scrubbed: String, count: Int) = { ($0, 0) }
    ) -> (text: String, secretsRedacted: Int) {
        let bundle = extractionTranscript(maxChars: maxChars, scrub: scrub)
        return (bundle.text, bundle.secretsRedacted)
    }
}

/// Summary of a locally parsed ChatGPT or Claude export file.
public struct ConversationExportLoadResult: Equatable, Sendable {
    public let provider: ImportedConversation.Provider
    public let conversations: [ImportedConversation]
    public let skippedEmptyCount: Int
    public let totalSecretWarnings: Int

    public init(
        provider: ImportedConversation.Provider,
        conversations: [ImportedConversation],
        skippedEmptyCount: Int,
        totalSecretWarnings: Int
    ) {
        self.provider = provider
        self.conversations = conversations
        self.skippedEmptyCount = skippedEmptyCount
        self.totalSecretWarnings = totalSecretWarnings
    }
}

/// Pure local importer for ChatGPT and Claude conversation exports (`.json` or `.zip`).
/// Reads strictly on this Mac with strict size and path-traversal limits.
public enum ConversationExportImporter {
    public struct ImportError: LocalizedError, Equatable, Sendable {
        public let message: String
        public init(_ message: String) { self.message = message }
        public var errorDescription: String? { message }
    }

    public static let maxExportFileBytes = 250 * 1024 * 1024
    public static let maxExtractedJSONBytes = 150 * 1024 * 1024

    public static func load(
        from url: URL,
        detectSecrets: (String) -> [String] = { _ in [] }
    ) throws -> ConversationExportLoadResult {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }

        let resolved = url.resolvingSymlinksInPath()
        let values = try? resolved.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard values?.isRegularFile == true else {
            throw ImportError("Choose a ChatGPT or Claude export file (.json or .zip).")
        }
        if let size = values?.fileSize, size > maxExportFileBytes {
            throw ImportError("This export exceeds the 250 MB local import limit.")
        }

        let isZip = resolved.pathExtension.lowercased() == "zip" || hasZipMagic(at: resolved)
        let jsonData: Data
        if isZip {
            jsonData = try extractConversationsJSONFromZip(at: resolved)
        } else {
            let handle = try FileHandle(forReadingFrom: resolved)
            defer { try? handle.close() }
            guard let data = try handle.read(upToCount: maxExtractedJSONBytes + 1) else {
                throw ImportError("Could not read \(url.lastPathComponent).")
            }
            guard data.count <= maxExtractedJSONBytes else {
                throw ImportError("This JSON export exceeds the 150 MB local import limit.")
            }
            jsonData = data
        }

        return try parse(jsonData: jsonData, detectSecrets: detectSecrets)
    }

    /// Parses raw UTF-8 JSON bytes from either a ChatGPT or Claude `conversations.json` export.
    public static func parse(
        jsonData: Data,
        detectSecrets: (String) -> [String] = { _ in [] }
    ) throws -> ConversationExportLoadResult {
        guard !jsonData.isEmpty else {
            throw ImportError("This export file is empty.")
        }
        let parsedObject: Any
        do {
            parsedObject = try JSONSerialization.jsonObject(with: jsonData, options: [])
        } catch {
            throw ImportError("Could not parse JSON in this export. Choose a ChatGPT or Claude conversations.json or export .zip.")
        }

        let rawArray: [[String: Any]]
        if let arr = parsedObject as? [[String: Any]] {
            rawArray = arr
        } else if let dict = parsedObject as? [String: Any],
                  let arr = (dict["conversations"] as? [[String: Any]]) ?? (dict["data"] as? [[String: Any]])
        {
            rawArray = arr
        } else {
            throw ImportError("Unsupported export format. Expected a ChatGPT or Claude conversations.json file.")
        }

        guard !rawArray.isEmpty else {
            throw ImportError("No conversations found in this export.")
        }

        let isChatGPT = rawArray.contains { $0["mapping"] is [String: Any] }
        let isClaude = rawArray.contains { $0["chat_messages"] is [[String: Any]] }

        let provider: ImportedConversation.Provider
        if isChatGPT {
            provider = .chatGPT
        } else if isClaude {
            provider = .claude
        } else {
            throw ImportError("Unrecognized conversation structure. Choose a ChatGPT or Claude export.")
        }

        var conversations: [ImportedConversation] = []
        var skippedEmpty = 0
        var totalSecretWarnings = 0

        for (index, item) in rawArray.enumerated() {
            let conv: ImportedConversation?
            switch provider {
            case .chatGPT:
                conv = parseChatGPTConversation(item, fallbackID: "chatgpt-\(index)", detectSecrets: detectSecrets)
            case .claude:
                conv = parseClaudeConversation(item, fallbackID: "claude-\(index)", detectSecrets: detectSecrets)
            case .privateInbox:
                conv = nil
            }
            if let conv, conv.userMessageCount > 0 {
                if conv.hasSecretWarnings { totalSecretWarnings += 1 }
                conversations.append(conv)
            } else {
                skippedEmpty += 1
            }
        }

        guard !conversations.isEmpty else {
            throw ImportError("No conversations with user messages were found in this export.")
        }

        conversations.sort { lhs, rhs in
            let lDate = lhs.effectiveDate ?? .distantPast
            let rDate = rhs.effectiveDate ?? .distantPast
            if lDate != rDate { return lDate > rDate }
            return lhs.title.localizedCaseInsensitiveCompare(rhs.title) == .orderedAscending
        }

        return ConversationExportLoadResult(
            provider: provider,
            conversations: conversations,
            skippedEmptyCount: skippedEmpty,
            totalSecretWarnings: totalSecretWarnings
        )
    }

    // MARK: - ChatGPT Parser

    private static func parseChatGPTConversation(
        _ dict: [String: Any],
        fallbackID: String,
        detectSecrets: (String) -> [String]
    ) -> ImportedConversation? {
        guard let mapping = dict["mapping"] as? [String: [String: Any]], !mapping.isEmpty else {
            return nil
        }

        let id = (dict["id"] as? String) ?? (dict["conversation_id"] as? String) ?? fallbackID
        let title = (dict["title"] as? String) ?? "Untitled ChatGPT conversation"
        let createdAt = parseDate(dict["create_time"])
        let updatedAt = parseDate(dict["update_time"])

        // Walk active branch from current_node back to root (cycle-safe), or forward from root.
        var orderedNodeIDs: [String] = []
        if let current = dict["current_node"] as? String, mapping[current] != nil {
            var visited = Set<String>()
            var cursor: String? = current
            while let nodeID = cursor, visited.insert(nodeID).inserted, let node = mapping[nodeID] {
                orderedNodeIDs.append(nodeID)
                cursor = node["parent"] as? String
            }
            orderedNodeIDs.reverse()
        } else {
            let roots = mapping.compactMap { key, node -> String? in
                let parent = node["parent"] as? String
                return (parent == nil || mapping[parent!] == nil) ? key : nil
            }.sorted()
            var visited = Set<String>()
            var cursor = roots.first ?? mapping.keys.sorted().first
            while let nodeID = cursor, visited.insert(nodeID).inserted, let node = mapping[nodeID] {
                orderedNodeIDs.append(nodeID)
                let children = (node["children"] as? [String]) ?? []
                cursor = children.last
            }
        }

        var messages: [ImportedConversation.Message] = []
        var secretKinds = Set<String>()

        for nodeID in orderedNodeIDs {
            guard let node = mapping[nodeID],
                  let message = node["message"] as? [String: Any],
                  let author = message["author"] as? [String: Any],
                  let rawRole = author["role"] as? String
            else { continue }

            if let metadata = message["metadata"] as? [String: Any],
               metadata["is_visually_hidden_from_conversation"] as? Bool == true
            {
                continue
            }

            let role: ImportedConversation.Message.Role
            switch rawRole.lowercased() {
            case "user": role = .user
            case "assistant": role = .assistant
            default: continue
            }

            guard let content = message["content"] as? [String: Any] else { continue }
            let text = extractChatGPTText(from: content).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { continue }

            for kind in detectSecrets(text) { secretKinds.insert(kind) }
            messages.append(.init(role: role, text: text, timestamp: parseDate(message["create_time"])))
        }

        return ImportedConversation(
            id: id,
            provider: .chatGPT,
            title: title,
            createdAt: createdAt,
            updatedAt: updatedAt,
            messages: messages,
            secretKinds: secretKinds.sorted()
        )
    }

    private static func extractChatGPTText(from content: [String: Any]) -> String {
        if let parts = content["parts"] as? [Any] {
            let strings = parts.compactMap { part -> String? in
                if let text = part as? String {
                    return text
                }
                if let dict = part as? [String: Any], let text = dict["text"] as? String {
                    return text
                }
                return nil
            }
            if !strings.isEmpty {
                return strings.joined(separator: "\n")
            }
        }
        if let text = content["text"] as? String {
            return text
        }
        return ""
    }

    // MARK: - Claude Parser

    private static func parseClaudeConversation(
        _ dict: [String: Any],
        fallbackID: String,
        detectSecrets: (String) -> [String]
    ) -> ImportedConversation? {
        guard let rawMessages = dict["chat_messages"] as? [[String: Any]], !rawMessages.isEmpty else {
            return nil
        }

        let id = (dict["uuid"] as? String) ?? (dict["id"] as? String) ?? fallbackID
        let title = (dict["name"] as? String) ?? (dict["title"] as? String) ?? "Untitled Claude conversation"
        let createdAt = parseDate(dict["created_at"])
        let updatedAt = parseDate(dict["updated_at"])

        var messages: [ImportedConversation.Message] = []
        var secretKinds = Set<String>()

        for raw in rawMessages {
            guard let sender = (raw["sender"] as? String) ?? (raw["role"] as? String) else { continue }
            let role: ImportedConversation.Message.Role
            switch sender.lowercased() {
            case "human", "user": role = .user
            case "assistant": role = .assistant
            default: continue
            }

            let text = extractClaudeText(from: raw).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { continue }
            for kind in detectSecrets(text) { secretKinds.insert(kind) }
            messages.append(.init(role: role, text: text, timestamp: parseDate(raw["created_at"])))
        }

        return ImportedConversation(
            id: id,
            provider: .claude,
            title: title,
            createdAt: createdAt,
            updatedAt: updatedAt,
            messages: messages,
            secretKinds: secretKinds.sorted()
        )
    }

    private static func extractClaudeText(from message: [String: Any]) -> String {
        if let contentBlocks = message["content"] as? [[String: Any]] {
            let texts = contentBlocks.compactMap { block -> String? in
                let kind = (block["type"] as? String)?.lowercased() ?? "text"
                guard kind == "text" else { return nil }
                return block["text"] as? String
            }
            if !texts.isEmpty {
                return texts.joined(separator: "\n")
            }
        }
        if let text = message["text"] as? String {
            return text
        }
        if let content = message["content"] as? String {
            return content
        }
        return ""
    }

    // MARK: - Safe ZIP Extraction (In-Memory Pipe, No Arbitrary Unpack)

    private static func hasZipMagic(at url: URL) -> Bool {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return false }
        defer { try? handle.close() }
        guard let header = try? handle.read(upToCount: 4), header.count == 4 else { return false }
        return header[0] == 0x50 && header[1] == 0x4B && (header[2] == 0x03 || header[2] == 0x05)
    }

    private static func extractConversationsJSONFromZip(at archiveURL: URL) throws -> Data {
        let listOutput = try runUnzip(arguments: ["-Z", "-l", archiveURL.path], maxBytes: 4 * 1024 * 1024)
        guard let listText = String(data: listOutput, encoding: .utf8) else {
            throw ImportError("Could not inspect this ZIP archive.")
        }

        var chosenEntry: (path: String, size: Int)?
        for rawLine in listText.split(whereSeparator: \.isNewline) {
            let line = String(rawLine)
            // zipinfo -l format:
            // permissions version os uncompressed-size type compressed-size method date time path
            guard let first = line.first, first == "-" || first == "?" else { continue }
            let fields = line.split(maxSplits: 9, omittingEmptySubsequences: true, whereSeparator: \.isWhitespace)
            guard fields.count == 10 else { continue }
            let permissions = String(fields[0])
            guard !permissions.hasPrefix("l"), !permissions.hasPrefix("d"),
                  let uncompressed = Int(fields[3])
            else { continue }
            let entryPath = String(fields[9])

            guard isSafeZipEntryPath(entryPath) else { continue }
            let base = (entryPath as NSString).lastPathComponent.lowercased()
            guard base == "conversations.json" || base == "chat_conversations.json" else { continue }
            guard uncompressed <= maxExtractedJSONBytes else {
                throw ImportError("conversations.json inside this ZIP exceeds the 150 MB local import limit.")
            }
            if chosenEntry == nil || entryPath.count < chosenEntry!.path.count {
                chosenEntry = (entryPath, uncompressed)
            }
        }

        guard let entry = chosenEntry else {
            throw ImportError("No conversations.json file found inside this ZIP archive.")
        }

        let extracted = try runUnzip(arguments: ["-p", archiveURL.path, entry.path], maxBytes: maxExtractedJSONBytes)
        guard !extracted.isEmpty else {
            throw ImportError("conversations.json inside this ZIP archive is empty.")
        }
        return extracted
    }

    static func isSafeZipEntryPath(_ path: String) -> Bool {
        guard !path.isEmpty, !path.hasPrefix("/"), !path.hasPrefix("\\"),
              !path.contains("\0"), !path.contains("\\")
        else { return false }
        let parts = path.split(separator: "/")
        return !parts.contains("..") && !parts.contains(".")
    }

    private static func runUnzip(arguments: [String], maxBytes: Int) throws -> Data {
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/unzip")
        process.arguments = arguments
        let stdout = Pipe()
        let stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr
        try process.run()

        var data = Data()
        let handle = stdout.fileHandleForReading
        while true {
            let chunk = try handle.read(upToCount: 65_536) ?? Data()
            if chunk.isEmpty { break }
            if data.count + chunk.count > maxBytes {
                process.terminate()
                throw ImportError("This ZIP entry exceeds the local import size limit.")
            }
            data.append(chunk)
        }
        process.waitUntilExit()
        guard process.terminationStatus == 0 else {
            throw ImportError("Could not read this ZIP archive. Ensure it is a valid ChatGPT or Claude export.")
        }
        return data
    }

    // MARK: - Date Helpers

    private static func parseDate(_ raw: Any?) -> Date? {
        if let epoch = raw as? Double, epoch > 0 {
            return Date(timeIntervalSince1970: epoch)
        }
        if let epoch = raw as? Int, epoch > 0 {
            return Date(timeIntervalSince1970: Double(epoch))
        }
        if let iso = raw as? String, !iso.isEmpty {
            let fractional = ISO8601DateFormatter()
            fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            if let date = fractional.date(from: iso) { return date }
            let basic = ISO8601DateFormatter()
            basic.formatOptions = [.withInternetDateTime]
            return basic.date(from: iso)
        }
        return nil
    }
}

/// Prompt builder and strict grounded parser for extracting candidate `AIProfileItem`s
/// locally using Cloak's built-in models (`vmlx-swift` and `llama.cpp`).
public enum AIProfileExtractor {
    public static func extractionPrompt(
        for conversation: ImportedConversation,
        transcript: String
    ) -> String {
        """
        Analyze the exported \(conversation.provider.label) conversation below ("\(conversation.title)") and propose up to 5 durable personal profile items about the User.

        Rules:
        - Extract ONLY durable facts, preferences, tools, ongoing projects, learned knowledge, or explicit AI instructions stated by the User.
        - Ignore one-off debugging errors, assistant guesses, secrets, passwords, API keys, and private details about third parties.
        - Categories must be one of: "about_me", "how_i_work", "my_projects", "what_ive_learned", "my_instructions".
        - For each item, include a short verbatim "quote" copied word-for-word from a "User:" line below.
        - Reply with ONLY a valid JSON array (or [] if there are no durable profile items):
        [{"category":"how_i_work","text":"Prefers concise answers with runnable Swift examples.","quote":"Keep replies concise and give runnable Swift examples."}]

        Conversation:
        \(transcript)
        """
    }

    /// Parses a local model's JSON response into `.pending` candidate items, verifying every quote
    /// literally against a single admitted scrubbed/clipped user message and filtering out any item
    /// containing a secret.
    public static func parseCandidates(
        response: String,
        conversation: ImportedConversation,
        scrubbedTranscript: String,
        admittedUserMessages: [String]? = nil,
        secretsRedacted: Int = 0,
        detectSecrets: (String) -> [String] = { _ in [] },
        now: Date = .now
    ) -> [AIProfileItem] {
        guard let jsonArray = extractJSONArray(from: response) else {
            return []
        }

        let rawEntries: [(category: String, text: String, quote: String)] = jsonArray.compactMap { entry in
            guard let rawCategory = (entry["category"] as? String) ?? (entry["section"] as? String),
                  let rawText = (entry["text"] as? String) ?? (entry["fact"] as? String) ?? (entry["summary"] as? String)
            else { return nil }
            let rawQuote = (entry["quote"] as? String) ?? (entry["source_quote"] as? String) ?? ""
            return (rawCategory, rawText, rawQuote)
        }

        return buildVerifiedCandidates(
            rawEntries: rawEntries,
            conversation: conversation,
            scrubbedTranscript: scrubbedTranscript,
            admittedUserMessages: admittedUserMessages,
            secretsRedacted: secretsRedacted,
            detectSecrets: detectSecrets,
            now: now
        )
    }

    /// Shared strict grounding & secret-filtering pipeline used by both `vmlx-swift`/`llama.cpp`
    /// JSON extraction and Apple `FoundationModels` `@Generable` extraction.
    public static func buildVerifiedCandidates(
        rawEntries: [(category: String, text: String, quote: String)],
        conversation: ImportedConversation,
        scrubbedTranscript: String,
        admittedUserMessages: [String]? = nil,
        secretsRedacted: Int = 0,
        detectSecrets: (String) -> [String] = { _ in [] },
        now: Date = .now
    ) -> [AIProfileItem] {
        let userMessages = admittedUserMessages ?? extractAdmittedUserMessages(from: scrubbedTranscript)
        let preparedUserMessages = userMessages.map { raw in
            (raw: raw, normalized: normalizeForQuoteCheck(raw))
        }
        var results: [AIProfileItem] = []
        var seenKeys = Set<String>()

        for entry in rawEntries {
            guard let category = AIProfileCategory.parse(entry.category) else { continue }

            let cleanedText = AIProfileItem.clampedText(entry.text)
            guard cleanedText.count >= 6 else { continue }

            // Safety belt: never stage a candidate whose text contains a raw secret or credential.
            guard detectSecrets(cleanedText).isEmpty else { continue }

            let verifiedQuote = verifyQuote(entry.quote, in: preparedUserMessages)

            var flags: [String] = []
            if secretsRedacted > 0 {
                flags.append("Source had redacted credentials")
            }
            if verifiedQuote == nil {
                flags.append("No verbatim quote matched in a user message — verify carefully")
            }

            let item = AIProfileItem(
                category: category,
                text: cleanedText,
                isEnabled: true,
                reviewState: .pending,
                provenance: .init(
                    kind: conversation.provider.sourceKind,
                    sourceTitle: conversation.title,
                    sourceDate: conversation.effectiveDate,
                    quote: verifiedQuote,
                    flags: flags
                ),
                createdAt: now,
                updatedAt: now
            )

            guard seenKeys.insert(item.normalizedKey).inserted else { continue }
            results.append(item)
            if results.count >= 8 { break }
        }

        return results
    }

    private static func extractJSONArray(from response: String) -> [[String: Any]]? {
        let trimmed = response.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        // Direct decode first.
        if let direct = decodeArray(trimmed) { return direct }

        // Strip markdown code fence if present.
        if let fenceStart = trimmed.range(of: "```") {
            let afterFence = trimmed[fenceStart.upperBound...]
            let bodyStart = afterFence.firstIndex(of: "\n").map { afterFence.index(after: $0) } ?? afterFence.startIndex
            if let fenceEnd = trimmed[bodyStart...].range(of: "```") {
                let inner = String(trimmed[bodyStart..<fenceEnd.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
                if let fenced = decodeArray(inner) { return fenced }
            }
        }

        // Extract outermost balanced `[ ... ]` slice if wrapped in prose.
        guard let firstBracket = trimmed.firstIndex(of: "["),
              let lastBracket = trimmed.lastIndex(of: "]"),
              firstBracket < lastBracket
        else { return nil }
        let slice = String(trimmed[firstBracket...lastBracket])
        return decodeArray(slice)
    }

    private static func decodeArray(_ text: String) -> [[String: Any]]? {
        guard let data = text.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data, options: [])
        else { return nil }
        if let arr = obj as? [[String: Any]] { return arr }
        if let dict = obj as? [String: Any],
           let arr = (dict["items"] as? [[String: Any]]) ?? (dict["candidates"] as? [[String: Any]])
        {
            return arr
        }
        return nil
    }

    private static func verifyQuote(
        _ rawQuote: String,
        in userMessages: [(raw: String, normalized: String)]
    ) -> String? {
        let trimmed = rawQuote
            .trimmingCharacters(in: CharacterSet(charactersIn: "“”\"' \t\n\r"))
        guard trimmed.count >= 8 else { return nil }

        // Exact literal match within a single admitted user message (case/diacritic-insensitive).
        for message in userMessages {
            if let range = message.raw.range(of: trimmed, options: [.caseInsensitive, .diacriticInsensitive]) {
                return AIProfileItem.clampedQuote(String(message.raw[range]))
            }
        }

        // Whitespace-collapsed match within a single admitted user message.
        let normalizedQuote = normalizeForQuoteCheck(trimmed)
        guard normalizedQuote.count >= 8 else { return nil }
        for message in userMessages where message.normalized.contains(normalizedQuote) {
            return AIProfileItem.clampedQuote(trimmed)
        }
        return nil
    }

    /// Fallback extractor for callers passing only `scrubbedTranscript`: splits the
    /// formatted transcript on `User:` / `Assistant:` turn blocks and keeps only
    /// individual `User:` message bodies so assistant-only text can never match.
    private static func extractAdmittedUserMessages(from scrubbedTranscript: String) -> [String] {
        var messages: [String] = []
        var activeRole: String?
        var activeLines: [String] = []

        func flush() {
            if activeRole == "User" {
                let joined = activeLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                if !joined.isEmpty {
                    messages.append(joined)
                }
            }
            activeLines.removeAll(keepingCapacity: true)
        }

        for rawLine in scrubbedTranscript.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let line = String(rawLine)
            if line.hasPrefix("User: ") {
                flush()
                activeRole = "User"
                activeLines.append(String(line.dropFirst("User: ".count)))
            } else if line.hasPrefix("Assistant: ") {
                flush()
                activeRole = "Assistant"
                activeLines.append(String(line.dropFirst("Assistant: ".count)))
            } else if activeRole != nil {
                activeLines.append(line)
            }
        }
        flush()
        return messages
    }

    private static func normalizeForQuoteCheck(_ text: String) -> String {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
            .split(whereSeparator: \.isWhitespace)
            .joined(separator: " ")
    }
}
