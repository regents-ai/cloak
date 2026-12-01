import CloakChat
import CloakDarkbloom
import Foundation
import Testing

@Suite("0.6.0 Native Automation, Local RAG, Offline Voice Notes & Darkbloom Coexistence")
struct V06AutomationVoiceDarkbloomTests {
    private static func makeTempDir(prefix: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appending(path: "\(prefix)-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    // MARK: - #2: Private Local Folder RAG Index

    @Test("LocalFolderRAGIndex indexes code/markdown with line citations and strictly excludes secrets")
    func ragIndexesLineCitationsAndSkipsSecrets() throws {
        let root = try Self.makeTempDir(prefix: "cloak-rag-repo")
        let dbDir = try Self.makeTempDir(prefix: "cloak-rag-db")
        defer {
            try? FileManager.default.removeItem(at: root)
            try? FileManager.default.removeItem(at: dbDir)
        }

        // Write normal source files
        let srcDir = root.appending(path: "Sources", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: srcDir, withIntermediateDirectories: true)
        let authSwift = srcDir.appending(path: "AuthVerifier.swift")
        try """
        import Foundation

        /// Verifies cryptographic enclave attestation quotes before session setup.
        struct EnclaveQuoteVerifier {
            func verifyHardwareQuote(nonce: Data, tdxReport: Data) -> Bool {
                return !nonce.isEmpty && !tdxReport.isEmpty
            }
        }
        """.write(to: authSwift, atomically: true, encoding: .utf8)

        let notesMD = root.appending(path: "ARCHITECTURE.md")
        try """
        # Architecture Notes
        Our local RAG subsystem uses SQLite FTS5 with BM25 ranking and Apple NaturalLanguage reranking.
        """.write(to: notesMD, atomically: true, encoding: .utf8)

        // Write secret files that MUST NEVER be indexed
        try "OPENAI_API_KEY=sk-proj-supersecret1234567890abcdef".write(
            to: root.appending(path: ".env"), atomically: true, encoding: .utf8
        )
        try "-----BEGIN PRIVATE KEY-----\nTOP_SECRET_PEM_MATERIAL\n-----END PRIVATE KEY-----".write(
            to: root.appending(path: "deploy.pem"), atomically: true, encoding: .utf8
        )
        try "SECRET_VAULT_DATA_SHOULD_NEVER_MATCH".write(
            to: root.appending(path: "backup.cloakvault"), atomically: true, encoding: .utf8
        )
        try "PRIVATE_KEY_TEXT_NEVER_INDEXED".write(
            to: root.appending(path: "id_ed25519"), atomically: true, encoding: .utf8
        )

        let rag = LocalFolderRAGIndex(databaseURL: dbDir.appending(path: "index.sqlite"))
        let stats = rag.index(folders: [root.path])
        #expect(stats.fileCount == 2)
        #expect(stats.chunkCount >= 2)
        #expect(stats.databaseBytes > 0)

        // Search finds exact line-cited Swift code
        let hits = rag.search(query: "verifyHardwareQuote enclave attestation", folders: [root.path], refreshIndex: false)
        #expect(!hits.isEmpty)
        #expect(hits[0].relativePath.hasSuffix("Sources/AuthVerifier.swift"))
        #expect(hits[0].citation.hasPrefix("L"))
        #expect(hits[0].snippet.contains("verifyHardwareQuote"))

        // Secret files produce ZERO matches
        #expect(rag.search(query: "supersecret1234567890abcdef", folders: [root.path], refreshIndex: false).isEmpty)
        #expect(rag.search(query: "TOP_SECRET_PEM_MATERIAL", folders: [root.path], refreshIndex: false).isEmpty)
        #expect(rag.search(query: "SECRET_VAULT_DATA_SHOULD_NEVER_MATCH", folders: [root.path], refreshIndex: false).isEmpty)
        #expect(rag.search(query: "PRIVATE_KEY_TEXT_NEVER_INDEXED", folders: [root.path], refreshIndex: false).isEmpty)

        // Deleting a file prunes it cleanly on incremental re-index
        try FileManager.default.removeItem(at: authSwift)
        let afterDelete = rag.index(folders: [root.path])
        #expect(afterDelete.fileCount == 1)
        #expect(rag.search(query: "verifyHardwareQuote", folders: [root.path], refreshIndex: false).isEmpty)

        // Clearing wipes the on-disk DB
        rag.clear()
        #expect(rag.stats().chunkCount == 0)
    }

    @Test("LocalFolderRAGIndex.isAllowedFile rejects dotfiles, .env, keys, and vaults")
    func ragSecretFileFilter() {
        #expect(LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/README.md")))
        #expect(LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/App.swift")))
        #expect(LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/Spec.pdf")))
        #expect(!LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/.env")))
        #expect(!LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/.env.local")))
        #expect(!LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/prod.env.yaml")))
        #expect(!LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/server.pem")))
        #expect(!LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/wallet.key")))
        #expect(!LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/recovery.cloakvault")))
        #expect(!LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/id_rsa")))
        #expect(!LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/tmp/secrets.yaml")))
    }

    // MARK: - #4: Offline Voice Notes & Summarizer

    @Test("VoiceNotesStore persists owner-only notes, searches full text, updates summaries, and deletes cleanly")
    func voiceNotesRoundTripAndSearch() throws {
        let dir = try Self.makeTempDir(prefix: "cloak-voice-notes")
        defer { try? FileManager.default.removeItem(at: dir) }

        let store = VoiceNotesStore(folder: dir)
        let note = VoiceNote(
            title: "Architecture Sync",
            durationSeconds: 185,
            source: .liveMic,
            transcript: "We decided to ship the SQLite FTS5 RAG index and verify Darkbloom local handoff latency."
        )
        let saved = try store.save(note)
        #expect(saved.count == 1)
        #expect(saved[0].formattedDuration == "3:05")
        #expect(FileManager.default.fileExists(atPath: dir.appending(path: ".metadata_never_index").path))

        let matches = store.search("sqlite darkbloom")
        #expect(matches.count == 1)
        #expect(matches[0].id == note.id)
        #expect(store.search("nonexistent-topic").isEmpty)

        let updated = try store.updateSummary(
            id: note.id,
            summary: "Team agreed to ship FTS5 RAG and Darkbloom handoff.",
            actionItems: ["Benchmark FTS5 latency", "Add Darkbloom handoff tests"],
            modelUsed: "Inkling 2 Mini"
        )
        #expect(updated[0].summary == "Team agreed to ship FTS5 RAG and Darkbloom handoff.")
        #expect(updated[0].actionItems.count == 2)
        #expect(store.search("benchmark").count == 1)

        let remaining = try store.delete(id: note.id)
        #expect(remaining.isEmpty)
    }

    @Test("VoiceNoteSummarizer parses Summary and Action Items sections deterministically")
    func voiceNoteSummarizerParsesResponse() {
        let raw = """
        Summary:
        Discussed cutting Cloak 0.5.6 and scoping native macOS Services plus offline Voice Notes for 0.6.0.

        Action Items:
        - Publish signed 0.5.6 DMG to GitHub Releases
        - Verify Spotlight & Shortcuts intents locally
        """
        let parsed = VoiceNoteSummarizer.parse(response: raw)
        #expect(parsed.summary.contains("0.5.6"))
        #expect(parsed.actionItems == [
            "Publish signed 0.5.6 DMG to GitHub Releases",
            "Verify Spotlight & Shortcuts intents locally",
        ])
    }

    // MARK: - #4: Darkbloom ↔ Local Coding Agent Coexistence

    @Test("DarkbloomLocalHandoff routes generic coding aliases and matching models straight to --me-first loopback")
    func darkbloomFastPathHandoff() {
        let endpoint = URL(string: "http://127.0.0.1:18442")!

        // Generic Claude Code alias routes straight to Darkbloom's active serving model
        let claudeDecision = DarkbloomLocalHandoff.decide(
            DarkbloomLocalHandoff.Input(
                enabled: true,
                darkbloomRunning: true,
                darkbloomEndpoint: endpoint,
                darkbloomServingModelIDs: ["qwen/qwen3.8-27b"],
                requestedModelID: "claude-sonnet-4-6"
            )
        )
        #expect(claudeDecision == .routeViaDarkbloom(endpoint: endpoint, modelID: "qwen/qwen3.8-27b"))

        // Fuzzy match works on model family
        let fuzzyDecision = DarkbloomLocalHandoff.decide(
            DarkbloomLocalHandoff.Input(
                enabled: true,
                darkbloomRunning: true,
                darkbloomEndpoint: endpoint,
                darkbloomServingModelIDs: ["qwen/qwen3.8-27b"],
                requestedModelID: "qwen3.8"
            )
        )
        #expect(fuzzyDecision == .routeViaDarkbloom(endpoint: endpoint, modelID: "qwen/qwen3.8-27b"))

        // Non-loopback endpoints are strictly rejected (fail closed to built-in)
        let remoteEndpoint = URL(string: "https://remote.example.com")!
        let remoteDecision = DarkbloomLocalHandoff.decide(
            DarkbloomLocalHandoff.Input(
                enabled: true,
                darkbloomRunning: true,
                darkbloomEndpoint: remoteEndpoint,
                darkbloomServingModelIDs: ["qwen/qwen3.8-27b"],
                requestedModelID: "claude-sonnet-4-6"
            )
        )
        #expect(remoteDecision == .useBuiltIn)
    }

    @Test("DarkbloomLocalHandoff yields Darkbloom cleanly when separate heavy built-in model would exceed RAM headroom")
    func darkbloomYieldsUnderMemoryContention() {
        let endpoint = URL(string: "http://127.0.0.1:18442")!
        let decision = DarkbloomLocalHandoff.decide(
            DarkbloomLocalHandoff.Input(
                enabled: true,
                darkbloomRunning: true,
                darkbloomEndpoint: endpoint,
                darkbloomServingModelIDs: ["qwen/qwen3.8-27b"],
                requestedModelID: "inkling-2-mini-nano", // explicitly distinct built-in model
                builtInWorkerMemoryGB: 18,
                darkbloomMemoryGB: 20,
                totalMacMemoryGB: 36
            )
        )
        if case .yieldDarkbloomForBuiltIn(let reason) = decision {
            #expect(reason.contains("Yielded Darkbloom"))
        } else {
            Issue.record("Expected yieldDarkbloomForBuiltIn, got \(decision)")
        }

        // On a 128 GB Mac where both fit comfortably, no yield is needed
        let fitsBoth = DarkbloomLocalHandoff.decide(
            DarkbloomLocalHandoff.Input(
                enabled: true,
                darkbloomRunning: true,
                darkbloomEndpoint: endpoint,
                darkbloomServingModelIDs: ["qwen/qwen3.8-27b"],
                requestedModelID: "inkling-2-mini-nano",
                builtInWorkerMemoryGB: 18,
                darkbloomMemoryGB: 20,
                totalMacMemoryGB: 128
            )
        )
        #expect(fitsBoth == .useBuiltIn)
    }
}
