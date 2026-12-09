import Foundation

public struct ImportedConversation: Identifiable, Equatable, Sendable {
    public enum Provider: String, Codable, Equatable, Sendable {
        case chatGPT, claude, privateInbox
        public var label: String { switch self { case .chatGPT: "ChatGPT"; case .claude: "Claude"; case .privateInbox: "Private Inbox" } }
        public var sourceKind: AIProfileItem.SourceKind { switch self { case .chatGPT: .chatGPT; case .claude: .claude; case .privateInbox: .privateInbox } }
    }

    public struct Message: Equatable, Sendable {
        public enum Role: String, Equatable, Sendable { case user, assistant }
        public let role: Role, text: String, timestamp: Date?
        public init(role: Role, text: String, timestamp: Date? = nil) { self.role = role; self.text = text; self.timestamp = timestamp }
    }

    public struct ExtractionTranscript: Equatable, Sendable {
        public let text: String, admittedUserMessages: [String], secretsRedacted: Int
        public init(text: String, admittedUserMessages: [String], secretsRedacted: Int) { self.text = text; self.admittedUserMessages = admittedUserMessages; self.secretsRedacted = secretsRedacted }
    }

    public let id: String, provider: Provider, title: String, createdAt: Date?, updatedAt: Date?, messages: [Message], secretKinds: [String]

    public init(id: String, provider: Provider, title: String, createdAt: Date?, updatedAt: Date?, messages: [Message], secretKinds: [String] = []) {
        let t = title.trimmingCharacters(in: .whitespacesAndNewlines)
        self.id = id; self.provider = provider; self.title = t.isEmpty ? "Untitled conversation" : t
        self.createdAt = createdAt; self.updatedAt = updatedAt; self.messages = messages; self.secretKinds = secretKinds
    }

    public var userMessageCount: Int { messages.count { $0.role == .user } }
    public var characterCount: Int { messages.reduce(0) { $0 + $1.text.count } }
    public var hasSecretWarnings: Bool { !secretKinds.isEmpty }
    public var effectiveDate: Date? { updatedAt ?? createdAt ?? messages.compactMap(\.timestamp).last }

    public func extractionTranscript(maxChars: Int = 8_000, scrub: (String) -> (scrubbed: String, count: Int) = { ($0, 0) }) -> ExtractionTranscript {
        var lines: [String] = [], admitted: [String] = [], used = 0, totalSecrets = 0
        for m in messages {
            let trimmed = m.text.trimmingCharacters(in: .whitespacesAndNewlines); guard !trimmed.isEmpty else { continue }
            let lim = m.role == .user ? 1_400 : 360
            let (scrubbed, count) = scrub(trimmed.count > lim ? String(trimmed.prefix(lim)) + "…" : trimmed); totalSecrets += count
            let entry = "\(m.role == .user ? "User" : "Assistant"): \(scrubbed)"
            if !lines.isEmpty && used + entry.count + 2 > maxChars { break }
            lines.append(entry); if m.role == .user { admitted.append(scrubbed) }; used += entry.count + 2
        }
        return ExtractionTranscript(text: lines.joined(separator: "\n\n"), admittedUserMessages: admitted, secretsRedacted: totalSecrets)
    }

    public func transcriptForExtraction(maxChars: Int = 8_000, scrub: (String) -> (scrubbed: String, count: Int) = { ($0, 0) }) -> (text: String, secretsRedacted: Int) {
        let b = extractionTranscript(maxChars: maxChars, scrub: scrub); return (b.text, b.secretsRedacted)
    }
}

public struct ConversationExportLoadResult: Equatable, Sendable {
    public let provider: ImportedConversation.Provider, conversations: [ImportedConversation], skippedEmptyCount: Int, totalSecretWarnings: Int
    public init(provider: ImportedConversation.Provider, conversations: [ImportedConversation], skippedEmptyCount: Int, totalSecretWarnings: Int) {
        self.provider = provider; self.conversations = conversations; self.skippedEmptyCount = skippedEmptyCount; self.totalSecretWarnings = totalSecretWarnings
    }
}

public enum ConversationExportImporter {
    public struct ImportError: LocalizedError, Equatable, Sendable {
        public let message: String
        public init(_ message: String) { self.message = message }
        public var errorDescription: String? { message }
    }

    public static let maxExportFileBytes = 250 * 1024 * 1024, maxExtractedJSONBytes = 150 * 1024 * 1024

    public static func load(from url: URL, detectSecrets: (String) -> [String] = { _ in [] }) throws -> ConversationExportLoadResult {
        let scoped = url.startAccessingSecurityScopedResource(); defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let resolved = url.resolvingSymlinksInPath(), vals = try? resolved.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard vals?.isRegularFile == true else { throw ImportError("Choose a ChatGPT or Claude export file (.json or .zip).") }
        if let sz = vals?.fileSize, sz > maxExportFileBytes { throw ImportError("This export exceeds the 250 MB local import limit.") }
        let jsonData: Data
        if resolved.pathExtension.lowercased() == "zip" || hasZipMagic(at: resolved) { jsonData = try extractConversationsJSONFromZip(at: resolved) }
        else {
            let h = try FileHandle(forReadingFrom: resolved); defer { try? h.close() }
            guard let data = try h.read(upToCount: maxExtractedJSONBytes + 1) else { throw ImportError("Could not read \(url.lastPathComponent).") }
            guard data.count <= maxExtractedJSONBytes else { throw ImportError("This JSON export exceeds the 150 MB local import limit.") }
            jsonData = data
        }
        return try parse(jsonData: jsonData, detectSecrets: detectSecrets)
    }

    public static func parse(jsonData: Data, detectSecrets: (String) -> [String] = { _ in [] }) throws -> ConversationExportLoadResult {
        guard !jsonData.isEmpty else { throw ImportError("This export file is empty.") }
        let obj: Any
        do { obj = try JSONSerialization.jsonObject(with: jsonData, options: []) }
        catch { throw ImportError("Could not parse JSON in this export. Choose a ChatGPT or Claude conversations.json or export .zip.") }
        guard let rawArray = (obj as? [[String: Any]]) ?? (obj as? [String: Any]).flatMap({ ($0["conversations"] as? [[String: Any]]) ?? ($0["data"] as? [[String: Any]]) }) else {
            throw ImportError("Unsupported export format. Expected a ChatGPT or Claude conversations.json file.")
        }
        guard !rawArray.isEmpty else { throw ImportError("No conversations found in this export.") }
        let resolvedProvider: ImportedConversation.Provider = rawArray.contains(where: { $0["mapping"] is [String: Any] }) ? .chatGPT
            : (rawArray.contains(where: { $0["chat_messages"] is [[String: Any]] }) ? .claude : { return .privateInbox }())
        guard resolvedProvider != .privateInbox else { throw ImportError("Unrecognized conversation structure. Choose a ChatGPT or Claude export.") }
        var conversations: [ImportedConversation] = [], skippedEmpty = 0, totalSecretWarnings = 0
        for (i, item) in rawArray.enumerated() {
            let conv = resolvedProvider == .chatGPT ? parseChatGPTConversation(item, fallbackID: "chatgpt-\(i)", detectSecrets: detectSecrets) : parseClaudeConversation(item, fallbackID: "claude-\(i)", detectSecrets: detectSecrets)
            if let conv, conv.userMessageCount > 0 { if conv.hasSecretWarnings { totalSecretWarnings += 1 }; conversations.append(conv) } else { skippedEmpty += 1 }
        }
        guard !conversations.isEmpty else { throw ImportError("No conversations with user messages were found in this export.") }
        conversations.sort { let l = $0.effectiveDate ?? .distantPast, r = $1.effectiveDate ?? .distantPast; return l != r ? l > r : $0.title.localizedCaseInsensitiveCompare($1.title) == .orderedAscending }
        return ConversationExportLoadResult(provider: resolvedProvider, conversations: conversations, skippedEmptyCount: skippedEmpty, totalSecretWarnings: totalSecretWarnings)
    }

    private static func parseChatGPTConversation(_ dict: [String: Any], fallbackID: String, detectSecrets: (String) -> [String]) -> ImportedConversation? {
        guard let mapping = dict["mapping"] as? [String: [String: Any]], !mapping.isEmpty else { return nil }
        var ordered: [String] = [], visited = Set<String>()
        if let cur = dict["current_node"] as? String, mapping[cur] != nil {
            var cursor: String? = cur
            while let id = cursor, visited.insert(id).inserted, let node = mapping[id] { ordered.append(id); cursor = node["parent"] as? String }
            ordered.reverse()
        } else {
            var cursor = mapping.compactMap { k, n -> String? in (n["parent"] as? String).flatMap { mapping[$0] != nil ? nil : k } ?? k }.sorted().first ?? mapping.keys.sorted().first
            while let id = cursor, visited.insert(id).inserted, let node = mapping[id] { ordered.append(id); cursor = (node["children"] as? [String])?.last }
        }
        var messages: [ImportedConversation.Message] = [], secrets = Set<String>()
        for nodeID in ordered {
            guard let msg = mapping[nodeID]?["message"] as? [String: Any], let rawRole = (msg["author"] as? [String: Any])?["role"] as? String,
                  (msg["metadata"] as? [String: Any])?["is_visually_hidden_from_conversation"] as? Bool != true, let content = msg["content"] as? [String: Any] else { continue }
            let role: ImportedConversation.Message.Role; switch rawRole.lowercased() { case "user": role = .user; case "assistant": role = .assistant; default: continue }
            let parts = (content["parts"] as? [Any])?.compactMap { ($0 as? String) ?? ($0 as? [String: Any])?["text"] as? String } ?? []
            let text = (!parts.isEmpty ? parts.joined(separator: "\n") : ((content["text"] as? String) ?? "")).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { continue }
            secrets.formUnion(detectSecrets(text)); messages.append(.init(role: role, text: text, timestamp: parseDate(msg["create_time"])))
        }
        return ImportedConversation(id: (dict["id"] as? String) ?? (dict["conversation_id"] as? String) ?? fallbackID, provider: .chatGPT,
                                    title: (dict["title"] as? String) ?? "Untitled ChatGPT conversation", createdAt: parseDate(dict["create_time"]),
                                    updatedAt: parseDate(dict["update_time"]), messages: messages, secretKinds: secrets.sorted())
    }

    private static func parseClaudeConversation(_ dict: [String: Any], fallbackID: String, detectSecrets: (String) -> [String]) -> ImportedConversation? {
        guard let rawMessages = dict["chat_messages"] as? [[String: Any]], !rawMessages.isEmpty else { return nil }
        var messages: [ImportedConversation.Message] = [], secrets = Set<String>()
        for raw in rawMessages {
            guard let sender = (raw["sender"] as? String) ?? (raw["role"] as? String) else { continue }
            let role: ImportedConversation.Message.Role; switch sender.lowercased() { case "human", "user": role = .user; case "assistant": role = .assistant; default: continue }
            let blocks = (raw["content"] as? [[String: Any]])?.compactMap { ((($0["type"] as? String)?.lowercased() ?? "text") == "text") ? $0["text"] as? String : nil } ?? []
            let text = (!blocks.isEmpty ? blocks.joined(separator: "\n") : ((raw["text"] as? String) ?? (raw["content"] as? String) ?? "")).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { continue }
            secrets.formUnion(detectSecrets(text)); messages.append(.init(role: role, text: text, timestamp: parseDate(raw["created_at"])))
        }
        return ImportedConversation(id: (dict["uuid"] as? String) ?? (dict["id"] as? String) ?? fallbackID, provider: .claude,
                                    title: (dict["name"] as? String) ?? (dict["title"] as? String) ?? "Untitled Claude conversation",
                                    createdAt: parseDate(dict["created_at"]), updatedAt: parseDate(dict["updated_at"]), messages: messages, secretKinds: secrets.sorted())
    }

    private static func hasZipMagic(at url: URL) -> Bool {
        guard let h = try? FileHandle(forReadingFrom: url) else { return false }; defer { try? h.close() }
        guard let hdr = try? h.read(upToCount: 4), hdr.count == 4 else { return false }
        return hdr[0] == 0x50 && hdr[1] == 0x4B && (hdr[2] == 0x03 || hdr[2] == 0x05)
    }

    private static func extractConversationsJSONFromZip(at archiveURL: URL) throws -> Data {
        guard let listText = String(data: try runUnzip(arguments: ["-Z", "-l", archiveURL.path], maxBytes: 4 * 1024 * 1024), encoding: .utf8) else { throw ImportError("Could not inspect this ZIP archive.") }
        var chosen: (path: String, size: Int)?
        for rawLine in listText.split(whereSeparator: \.isNewline) {
            let line = String(rawLine); guard let first = line.first, first == "-" || first == "?" else { continue }
            let fields = line.split(maxSplits: 9, omittingEmptySubsequences: true, whereSeparator: \.isWhitespace)
            guard fields.count == 10, !fields[0].hasPrefix("l"), !fields[0].hasPrefix("d"), let size = Int(fields[3]) else { continue }
            let entryPath = String(fields[9]); guard isSafeZipEntryPath(entryPath) else { continue }
            let base = (entryPath as NSString).lastPathComponent.lowercased(); guard base == "conversations.json" || base == "chat_conversations.json" else { continue }
            guard size <= maxExtractedJSONBytes else { throw ImportError("conversations.json inside this ZIP exceeds the 150 MB local import limit.") }
            if chosen == nil || entryPath.count < chosen!.path.count { chosen = (entryPath, size) }
        }
        guard let entry = chosen else { throw ImportError("No conversations.json file found inside this ZIP archive.") }
        let extracted = try runUnzip(arguments: ["-p", archiveURL.path, entry.path], maxBytes: maxExtractedJSONBytes)
        guard !extracted.isEmpty else { throw ImportError("conversations.json inside this ZIP archive is empty.") }
        return extracted
    }

    static func isSafeZipEntryPath(_ path: String) -> Bool {
        guard !path.isEmpty, !path.hasPrefix("/"), !path.hasPrefix("\\"), !path.contains("\0"), !path.contains("\\") else { return false }
        let parts = path.split(separator: "/"); return !parts.contains("..") && !parts.contains(".")
    }

    private static func runUnzip(arguments: [String], maxBytes: Int) throws -> Data {
        let proc = Process(); proc.executableURL = URL(filePath: "/usr/bin/unzip"); proc.arguments = arguments
        let stdout = Pipe(); proc.standardInput = FileHandle.nullDevice; proc.standardOutput = stdout; proc.standardError = FileHandle.nullDevice; try proc.run()
        var data = Data()
        while let chunk = try stdout.fileHandleForReading.read(upToCount: 65_536), !chunk.isEmpty {
            if data.count + chunk.count > maxBytes {
                try? stdout.fileHandleForReading.close(); proc.terminate(); proc.waitUntilExit()
                throw ImportError("This ZIP entry exceeds the local import size limit.")
            }
            data.append(chunk)
        }
        proc.waitUntilExit()
        guard proc.terminationStatus == 0 else { throw ImportError("Could not read this ZIP archive. Ensure it is a valid ChatGPT or Claude export.") }
        return data
    }

    private static func parseDate(_ raw: Any?) -> Date? {
        if let e = raw as? Double, e > 0 { return Date(timeIntervalSince1970: e) }
        if let e = raw as? Int, e > 0 { return Date(timeIntervalSince1970: Double(e)) }
        return (raw as? String).flatMap { $0.isEmpty ? nil : Venice.parseISO8601($0) }
    }
}

public enum AIProfileExtractor {
    public static func extractionPrompt(for conversation: ImportedConversation, transcript: String) -> String {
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

    public static func parseCandidates(
        response: String, conversation: ImportedConversation, scrubbedTranscript: String, admittedUserMessages: [String]? = nil,
        secretsRedacted: Int = 0, detectSecrets: (String) -> [String] = { _ in [] }, now: Date = .now
    ) -> [AIProfileItem] {
        guard let arr = extractJSONArray(from: response) else { return [] }
        let rawEntries: [(category: String, text: String, quote: String)] = arr.compactMap { e in
            guard let cat = (e["category"] as? String) ?? (e["section"] as? String), let txt = (e["text"] as? String) ?? (e["fact"] as? String) ?? (e["summary"] as? String) else { return nil }
            return (cat, txt, (e["quote"] as? String) ?? (e["source_quote"] as? String) ?? "")
        }
        return buildVerifiedCandidates(rawEntries: rawEntries, conversation: conversation, scrubbedTranscript: scrubbedTranscript,
                                       admittedUserMessages: admittedUserMessages, secretsRedacted: secretsRedacted, detectSecrets: detectSecrets, now: now)
    }

    public static func buildVerifiedCandidates(
        rawEntries: [(category: String, text: String, quote: String)], conversation: ImportedConversation, scrubbedTranscript: String,
        admittedUserMessages: [String]? = nil, secretsRedacted: Int = 0, detectSecrets: (String) -> [String] = { _ in [] }, now: Date = .now
    ) -> [AIProfileItem] {
        let prepared = (admittedUserMessages ?? extractAdmittedUserMessages(from: scrubbedTranscript)).map { ($0, normalizeForQuoteCheck($0)) }
        var results: [AIProfileItem] = [], seen = Set<String>()
        for entry in rawEntries {
            guard let category = AIProfileCategory.parse(entry.category) else { continue }
            let cleaned = AIProfileItem.clampedText(entry.text); guard cleaned.count >= 6, detectSecrets(cleaned).isEmpty else { continue }
            let quote = verifyQuote(entry.quote, in: prepared)
            let flags = [secretsRedacted > 0 ? "Source had redacted credentials" : nil, quote == nil ? "No verbatim quote matched in a user message — verify carefully" : nil].compactMap { $0 }
            let item = AIProfileItem(category: category, text: cleaned, isEnabled: true, reviewState: .pending,
                                     provenance: .init(kind: conversation.provider.sourceKind, sourceTitle: conversation.title, sourceDate: conversation.effectiveDate, quote: quote, flags: flags),
                                     createdAt: now, updatedAt: now)
            guard seen.insert(item.normalizedKey).inserted else { continue }
            results.append(item); if results.count >= 8 { break }
        }
        return results
    }

    private static func extractJSONArray(from response: String) -> [[String: Any]]? {
        let trimmed = response.trimmingCharacters(in: .whitespacesAndNewlines); guard !trimmed.isEmpty else { return nil }
        if let direct = decodeArray(trimmed) { return direct }
        if let s = trimmed.range(of: "```") {
            let after = trimmed[s.upperBound...], start = after.firstIndex(of: "\n").map { after.index(after: $0) } ?? after.startIndex
            if let e = trimmed[start...].range(of: "```"), let fenced = decodeArray(String(trimmed[start..<e.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)) { return fenced }
        }
        guard let a = trimmed.firstIndex(of: "["), let b = trimmed.lastIndex(of: "]"), a < b else { return nil }
        return decodeArray(String(trimmed[a...b]))
    }

    private static func decodeArray(_ text: String) -> [[String: Any]]? {
        guard let data = text.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: data) else { return nil }
        return (obj as? [[String: Any]]) ?? (obj as? [String: Any]).flatMap { ($0["items"] as? [[String: Any]]) ?? ($0["candidates"] as? [[String: Any]]) }
    }

    private static func verifyQuote(_ rawQuote: String, in userMessages: [(raw: String, normalized: String)]) -> String? {
        let trimmed = rawQuote.trimmingCharacters(in: CharacterSet(charactersIn: "“”\"' \t\n\r")); guard trimmed.count >= 8 else { return nil }
        for m in userMessages { if let r = m.raw.range(of: trimmed, options: [.caseInsensitive, .diacriticInsensitive]) { return AIProfileItem.clampedQuote(String(m.raw[r])) } }
        let norm = normalizeForQuoteCheck(trimmed); guard norm.count >= 8 else { return nil }
        return userMessages.contains(where: { $0.normalized.contains(norm) }) ? AIProfileItem.clampedQuote(trimmed) : nil
    }

    private static func extractAdmittedUserMessages(from scrubbedTranscript: String) -> [String] {
        var out: [String] = [], activeRole: String?, lines: [String] = []
        func flush() { if activeRole == "User" { let j = lines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines); if !j.isEmpty { out.append(j) } }; lines.removeAll(keepingCapacity: true) }
        for raw in scrubbedTranscript.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let line = String(raw)
            if line.hasPrefix("User: ") { flush(); activeRole = "User"; lines.append(String(line.dropFirst(6))) }
            else if line.hasPrefix("Assistant: ") { flush(); activeRole = "Assistant"; lines.append(String(line.dropFirst(11))) }
            else if activeRole != nil { lines.append(line) }
        }
        flush(); return out
    }

    private static func normalizeForQuoteCheck(_ text: String) -> String {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current).split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }
}
