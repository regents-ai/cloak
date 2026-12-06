import AppKit
import CloakChat
import CloakControl
import CloakDoor
import Foundation
import PDFKit
import Testing

@Suite("Portable AI Profile, ChatGPT/Claude Importer, Time Machine, and Demos 01 & 04")
struct PortableLibraryAndDemosTests {
    // MARK: - ChatGPT & Claude Export Importers (.json & .zip)

    @Test("ConversationExportImporter parses ChatGPT mapping JSON and ZIP exports while flagging secrets")
    func chatGPTJSONAndZipImport() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-chatgpt-import-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let chatGPTJSON = """
        [
          {
            "id": "conv-swift-style",
            "title": "Swift Architecture Conventions",
            "create_time": 1730000000.0,
            "update_time": 1730001200.0,
            "current_node": "node-3",
            "mapping": {
              "node-root": {
                "id": "node-root",
                "parent": null,
                "children": ["node-1"],
                "message": {
                  "author": { "role": "system" },
                  "content": { "content_type": "text", "parts": ["System prompt"] },
                  "metadata": { "is_visually_hidden_from_conversation": true }
                }
              },
              "node-1": {
                "id": "node-1",
                "parent": "node-root",
                "children": ["node-2"],
                "message": {
                  "author": { "role": "user" },
                  "create_time": 1730000100.0,
                  "content": {
                    "content_type": "text",
                    "parts": ["I build macOS apps in Swift 6 and prefer value types over classes. Keep replies concise."]
                  }
                }
              },
              "node-2": {
                "id": "node-2",
                "parent": "node-1",
                "children": ["node-3"],
                "message": {
                  "author": { "role": "assistant" },
                  "create_time": 1730000200.0,
                  "content": { "content_type": "text", "parts": ["Noted—value types and concise Swift 6 replies."] }
                }
              },
              "node-3": {
                "id": "node-3",
                "parent": "node-2",
                "children": [],
                "message": {
                  "author": { "role": "user" },
                  "create_time": 1730000500.0,
                  "content": {
                    "content_type": "text",
                    "parts": ["Accidentally pasted token ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890 here."]
                  }
                }
              }
            }
          },
          {
            "id": "conv-empty",
            "title": "Empty",
            "mapping": {}
          }
        ]
        """

        let jsonURL = root.appending(path: "conversations.json")
        try chatGPTJSON.write(to: jsonURL, atomically: true, encoding: .utf8)

        let fromJSON = try ConversationExportImporter.load(from: jsonURL) { text in
            PrivacyShield.detectSecrets(in: text).map(\.kind)
        }
        #expect(fromJSON.provider == .chatGPT)
        #expect(fromJSON.conversations.count == 1)
        #expect(fromJSON.skippedEmptyCount == 1)
        #expect(fromJSON.totalSecretWarnings == 1)
        let conv = try #require(fromJSON.conversations.first)
        #expect(conv.title == "Swift Architecture Conventions")
        #expect(conv.userMessageCount == 2)
        #expect(conv.messages.count == 3)
        #expect(conv.hasSecretWarnings)

        // Transcript extraction scrubs raw secrets before passing to any local model.
        let (transcript, redacted) = conv.transcriptForExtraction { text in
            PrivacyShield.scrubSecrets(in: text)
        }
        #expect(redacted >= 1)
        #expect(!transcript.contains("ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"))
        #expect(transcript.contains("prefer value types over classes"))

        // Zip round-trip with nested folder containing spaces.
        let zipURL = root.appending(path: "chatgpt-export.zip")
        try createZip(at: zipURL, entries: [
            ("chatgpt export/conversations.json", Data(chatGPTJSON.utf8)),
            ("chatgpt export/user.json", Data("{}".utf8)),
        ])
        let fromZip = try ConversationExportImporter.load(from: zipURL) { text in
            PrivacyShield.detectSecrets(in: text).map(\.kind)
        }
        #expect(fromZip.provider == .chatGPT)
        #expect(fromZip.conversations.count == 1)
        #expect(fromZip.conversations[0].id == "conv-swift-style")

        // Path traversal entry inside ZIP must be ignored/rejected.
        let badZipURL = root.appending(path: "bad.zip")
        try createZip(at: badZipURL, entries: [
            ("../conversations.json", Data(chatGPTJSON.utf8)),
        ])
        #expect(throws: ConversationExportImporter.ImportError.self) {
            _ = try ConversationExportImporter.load(from: badZipURL)
        }
    }

    @Test("ConversationExportImporter parses Claude JSON and ZIP exports cleanly")
    func claudeJSONAndZipImport() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-claude-import-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let claudeJSON = """
        [
          {
            "uuid": "claude-1",
            "name": "Cloak Product Strategy",
            "created_at": "2026-10-15T14:22:00.123Z",
            "updated_at": "2026-10-15T15:01:00Z",
            "chat_messages": [
              {
                "sender": "human",
                "created_at": "2026-10-15T14:22:00.123Z",
                "content": [
                  { "type": "text", "text": "I am building Cloak as a local-first AI workspace on macOS." }
                ]
              },
              {
                "sender": "assistant",
                "created_at": "2026-10-15T14:23:00Z",
                "text": "That gives users full ownership over their context."
              },
              {
                "sender": "human",
                "created_at": "2026-10-15T14:25:00Z",
                "text": "Always use plain English and avoid corporate jargon in UI copy."
              }
            ]
          }
        ]
        """

        let zipURL = root.appending(path: "claude-export.zip")
        try createZip(at: zipURL, entries: [("conversations.json", Data(claudeJSON.utf8))])
        let result = try ConversationExportImporter.load(from: zipURL)
        #expect(result.provider == .claude)
        #expect(result.conversations.count == 1)
        let conv = try #require(result.conversations.first)
        #expect(conv.title == "Cloak Product Strategy")
        #expect(conv.userMessageCount == 2)
        #expect(conv.messages[0].text.contains("local-first AI workspace"))
        #expect(conv.messages[2].text.contains("avoid corporate jargon"))
    }

    // MARK: - Candidate Extraction, Quote Grounding, Review Queue & Selective Context Sharing

    @Test("AIProfileExtractor verifies literal quotes, rejects secrets, and enforces review-before-share")
    func candidateExtractionReviewQueueAndSelectiveSharing() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-profile-test-\(UUID().uuidString)")
        let profileDir = root.appending(path: "profile", directoryHint: .isDirectory)
        let memDir = root.appending(path: "memories", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let conversation = ImportedConversation(
            id: "c1",
            provider: .claude,
            title: "Working Preferences",
            createdAt: .now,
            updatedAt: .now,
            messages: [
                .init(role: .user, text: "I build macOS privacy software in Swift 6. Always give concise answers without hype."),
                .init(role: .assistant, text: "Understood."),
            ]
        )
        let (transcript, _) = conversation.transcriptForExtraction()

        let modelReply = """
        Here are the proposed items:
        ```json
        [
          {
            "category": "my_projects",
            "text": "Builds macOS privacy software in Swift 6.",
            "quote": "I build macOS privacy software in Swift 6."
          },
          {
            "category": "my_instructions",
            "text": "Give concise answers without hype.",
            "quote": "Always give concise answers without hype."
          },
          {
            "category": "about_me",
            "text": "Lives in Tokyo.",
            "quote": "I moved to Tokyo last year."
          },
          {
            "category": "how_i_work",
            "text": "Uses GitHub token ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890 for builds.",
            "quote": "I build macOS privacy software"
          }
        ]
        ```
        """

        let candidates = AIProfileExtractor.parseCandidates(
            response: modelReply,
            conversation: conversation,
            scrubbedTranscript: transcript,
            detectSecrets: { PrivacyShield.detectSecrets(in: $0).map(\.kind) }
        )

        // Secret-bearing candidate is dropped; 3 candidates remain, all in .pending.
        #expect(candidates.count == 3)
        #expect(candidates.allSatisfy { $0.reviewState == .pending })

        let projectsCandidate = try #require(candidates.first { $0.category == .myProjects })
        #expect(projectsCandidate.provenance.quote == "I build macOS privacy software in Swift 6.")
        #expect(projectsCandidate.provenance.flags.isEmpty)

        // Fabricated quote is stripped and flagged for reviewer attention.
        let ungroundedCandidate = try #require(candidates.first { $0.category == .aboutMe })
        #expect(ungroundedCandidate.provenance.quote == nil)
        #expect(ungroundedCandidate.provenance.flags.contains { $0.contains("No verbatim quote") })

        let store = PortableAIProfileStore(folder: profileDir)
        let firstStage = try store.stageCandidates(candidates)
        #expect(firstStage.addedCount == 3)
        #expect(firstStage.skippedDuplicates == 0)

        // Re-staging identical candidates is idempotent.
        let secondStage = try store.stageCandidates(candidates)
        #expect(secondStage.addedCount == 0)
        #expect(secondStage.skippedDuplicates == 3)

        // Pending items NEVER leak into LocalContextBuilder!
        let memStore = LocalMemoryStore(folder: memDir, hermesFolder: root.appending(path: "hermes"))
        let pendingContext = await LocalContextBuilder.build(
            query: "hello",
            options: LocalContextOptions(useAIProfile: true, sharedProfileCategories: Set(AIProfileCategory.allCases)),
            memoryStore: memStore,
            profileStore: store
        )
        #expect(pendingContext == nil)
    }

    @Test("AIProfileExtractor verifies quotes strictly within a single admitted user message and rejects assistant-only matches")
    func quoteProvenanceRejectsAssistantOnlyAndCrossMessageMatches() throws {
        let conversation = ImportedConversation(
            id: "c-provenance",
            provider: .chatGPT,
            title: "Provenance Guard",
            createdAt: .now,
            updatedAt: .now,
            messages: [
                .init(role: .user, text: "I prefer Elixir and Swift for local-first developer tools."),
                .init(role: .assistant, text: "You mentioned you live in Zurich and love alpine skiing every weekend."),
                .init(role: .user, text: "Please keep every technical answer under five bullet points."),
            ]
        )

        let extraction = conversation.extractionTranscript()
        #expect(extraction.admittedUserMessages.count == 2)

        let modelReply = """
        [
          {
            "category": "how_i_work",
            "text": "Prefers Elixir and Swift for local-first developer tools.",
            "quote": "I prefer Elixir and Swift for local-first developer tools."
          },
          {
            "category": "about_me",
            "text": "Lives in Zurich and loves alpine skiing.",
            "quote": "you live in Zurich and love alpine skiing every weekend"
          },
          {
            "category": "my_instructions",
            "text": "Combines two separate user turns into one fake quote.",
            "quote": "developer tools. Please keep every technical answer"
          }
        ]
        """

        // Verify both with explicit admittedUserMessages and via fallback transcript parsing.
        for explicitMessages in [extraction.admittedUserMessages, nil] {
            let candidates = AIProfileExtractor.parseCandidates(
                response: modelReply,
                conversation: conversation,
                scrubbedTranscript: extraction.text,
                admittedUserMessages: explicitMessages
            )
            #expect(candidates.count == 3)

            // 1. True single-user-message quote succeeds with no warning flag.
            let trueUser = try #require(candidates.first { $0.category == .howIWork })
            #expect(trueUser.provenance.quote == "I prefer Elixir and Swift for local-first developer tools.")
            #expect(trueUser.provenance.flags.isEmpty)

            // 2. Assistant-only verbatim quote MUST fail provenance and carry warning flag.
            let assistantOnly = try #require(candidates.first { $0.category == .aboutMe })
            #expect(assistantOnly.provenance.quote == nil)
            #expect(assistantOnly.provenance.flags.contains { $0.contains("No verbatim quote") })

            // 3. Cross-message quote spanning two separate user turns MUST fail provenance.
            let crossTurn = try #require(candidates.first { $0.category == .myInstructions })
            #expect(crossTurn.provenance.quote == nil)
            #expect(crossTurn.provenance.flags.contains { $0.contains("No verbatim quote") })
        }
    }

    @Test("AIProfileExtractor review queue approval promotes only approved categories into local context")
    func candidateApprovalFlowStillWorks() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-profile-approve-\(UUID().uuidString)")
        let profileDir = root.appending(path: "profile", directoryHint: .isDirectory)
        let memDir = root.appending(path: "memories", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let conversation = ImportedConversation(
            id: "c1-approve",
            provider: .claude,
            title: "Working Preferences",
            createdAt: .now,
            updatedAt: .now,
            messages: [
                .init(role: .user, text: "I build macOS privacy software in Swift 6. Always give concise answers without hype."),
                .init(role: .assistant, text: "Understood."),
            ]
        )
        let extraction = conversation.extractionTranscript()
        let modelReply = """
        [
          {"category": "my_projects", "text": "Builds macOS privacy software in Swift 6.", "quote": "I build macOS privacy software in Swift 6."},
          {"category": "my_instructions", "text": "Give concise answers without hype.", "quote": "Always give concise answers without hype."},
          {"category": "about_me", "text": "Lives in Tokyo.", "quote": "I moved to Tokyo last year."}
        ]
        """
        let candidates = AIProfileExtractor.parseCandidates(
            response: modelReply,
            conversation: conversation,
            scrubbedTranscript: extraction.text,
            admittedUserMessages: extraction.admittedUserMessages
        )
        let projectsCandidate = try #require(candidates.first { $0.category == .myProjects })
        let ungroundedCandidate = try #require(candidates.first { $0.category == .aboutMe })
        let store = PortableAIProfileStore(folder: profileDir)
        _ = try store.stageCandidates(candidates)
        let memStore = LocalMemoryStore(folder: memDir, hermesFolder: root.appending(path: "hermes"))

        // Approve two items (one edited) and dismiss the ungrounded one.
        let instructionsCandidate = try #require(candidates.first { $0.category == .myInstructions })
        _ = try store.reviewCandidate(id: projectsCandidate.id, text: "Builds Cloak on macOS in Swift 6.", state: .approved)
        _ = try store.reviewCandidate(id: instructionsCandidate.id, state: .approved)
        _ = try store.reviewCandidate(id: ungroundedCandidate.id, state: .dismissed)

        // Second review on an already-approved item is a no-op.
        _ = try store.reviewCandidate(id: projectsCandidate.id, text: "Should not overwrite", state: .dismissed)

        let loaded = store.load()
        #expect(loaded.approvedCount == 2)
        #expect(loaded.pendingCount == 0)
        #expect(loaded.dismissedItems().count == 1)

        // Selective subset sharing: grant ONLY `myInstructions` -> `myProjects` stays excluded!
        let subsetContext = await LocalContextBuilder.build(
            query: "help me draft notes",
            options: LocalContextOptions(useAIProfile: true, sharedProfileCategories: [.myInstructions]),
            memoryStore: memStore,
            profileStore: store
        )
        let rendered = try #require(subsetContext)
        #expect(rendered.contains("## Portable AI Profile"))
        #expect(rendered.contains("Give concise answers without hype."))
        #expect(!rendered.contains("Builds Cloak on macOS in Swift 6."))
        #expect(!rendered.contains("Tokyo"))

        // Markdown & JSON portable exports honor category selection and exclude dismissed/unselected items.
        let md = loaded.exportMarkdown(categories: [.myProjects])
        #expect(md.contains("## My projects"))
        #expect(md.contains("Builds Cloak on macOS in Swift 6."))
        #expect(!md.contains("Give concise answers"))

        let jsonNoProv = try loaded.exportJSON(categories: [.myProjects], includeProvenance: false)
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let decodedExport = try decoder.decode(PortableAIProfileExport.self, from: jsonNoProv)
        #expect(decodedExport.items.count == 1)
        #expect(decodedExport.items[0].source == nil)
        #expect(decodedExport.items[0].quote == nil)
    }

    // MARK: - Personal Data Time Machine (Snapshots & Reversible Rollback)

    @Test("LocalKnowledgeHistoryStore records snapshots, skips duplicate no-ops, prunes overflow, and rolls back reversibly")
    func knowledgeHistorySnapshotsAndReversibleRollback() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-history-test-\(UUID().uuidString)")
        let profileStore = PortableAIProfileStore(folder: root.appending(path: "profile"))
        let memoryStore = LocalMemoryStore(folder: root.appending(path: "memories"), hermesFolder: root.appending(path: "hermes"))
        let historyStore = LocalKnowledgeHistoryStore(folder: root.appending(path: "snapshots"), maxSnapshots: 5)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        // State V1
        _ = try profileStore.addManualItem(category: .aboutMe, text: "V1 founder note")
        try memoryStore.save(.init(user: "User V1", memory: "Memory V1"))
        let proj1 = ProjectProfile(name: "Alpha", localNotes: "Alpha v1")
        let snap1 = try historyStore.record(
            reason: "Initial state",
            profile: profileStore.load(),
            memory: memoryStore.load(),
            projects: [proj1],
            activeProjectID: proj1.id,
            now: Date(timeIntervalSince1970: 1_700_000_000)
        )

        // Identical non-forced snapshot is deduplicated.
        let dedup = try historyStore.record(
            reason: "Duplicate state",
            profile: profileStore.load(),
            memory: memoryStore.load(),
            projects: [proj1],
            activeProjectID: proj1.id,
            now: Date(timeIntervalSince1970: 1_700_000_100)
        )
        #expect(dedup.id == snap1.id)
        #expect(historyStore.list().count == 1)

        // State V2
        _ = try profileStore.addManualItem(category: .howIWork, text: "V2 workflow note")
        try memoryStore.save(.init(user: "User V2", memory: "Memory V2"))
        let proj2 = ProjectProfile(name: "Beta", localNotes: "Beta v2")
        let snap2 = try historyStore.record(
            reason: "Added workflow and Beta",
            profile: profileStore.load(),
            memory: memoryStore.load(),
            projects: [proj1, proj2],
            activeProjectID: proj2.id,
            now: Date(timeIntervalSince1970: 1_700_000_200)
        )
        let deltas = snap2.changes(from: snap1)
        #expect(deltas.contains("+1 approved profile item"))
        #expect(deltas.contains("Memory updated"))
        #expect(deltas.contains("Projects: 1 → 2"))

        // Roll back to V1 -> saves pre-rollback snapshot of V2 first, restores exact V1 state!
        let restored = try historyStore.restore(
            id: snap1.id,
            currentProfile: profileStore.load(),
            currentMemory: memoryStore.load(),
            currentProjects: [proj1, proj2],
            currentActiveProjectID: proj2.id,
            profileStore: profileStore,
            memoryStore: memoryStore
        )
        #expect(restored.id == snap1.id)
        #expect(profileStore.load().approvedCount == 1)
        #expect(memoryStore.load().user == "User V1")
        #expect(restored.projects.count == 1)
        #expect(restored.activeProjectID == proj1.id)

        // Pre-rollback snapshot exists so rollback itself is undoable!
        let timeline = historyStore.list()
        #expect(timeline.count == 3)
        #expect(timeline[0].reason.hasPrefix("Before restoring"))
        #expect(timeline[0].profile.approvedCount == 2)
        #expect(timeline[0].userMemory == "User V2")

        // Bounded retention (maxSnapshots = 5) prunes oldest cleanly.
        for step in 1...6 {
            _ = try historyStore.record(
                reason: "Checkpoint \(step)",
                profile: profileStore.load(),
                memory: memoryStore.load(),
                projects: [proj1],
                activeProjectID: proj1.id,
                force: true,
                now: Date(timeIntervalSince1970: 1_700_001_000 + Double(step * 10))
            )
        }
        #expect(historyStore.list().count == 5)
    }

    // MARK: - Encrypted .cloaklibrary Archive (v1 Backward Compat & v2 Full Intelligence)

    @Test("LibraryArchive supports v2 encrypted intelligence backup/restore and preserves v1 collection compatibility")
    func libraryArchiveV1AndV2RoundTrip() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-archive-test-\(UUID().uuidString)")
        let docsDir = root.appending(path: "Contracts", directoryHint: .isDirectory)
        let restoreV1Dir = root.appending(path: "RestoreV1", directoryHint: .isDirectory)
        let restoreV2Dir = root.appending(path: "RestoreV2", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: docsDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: restoreV1Dir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: restoreV2Dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        try "Auto-renewal requires 60 days written notice.\n".write(
            to: docsDir.appending(path: "lease.md"), atomically: true, encoding: .utf8
        )
        let rag = LocalFolderRAGIndex(databaseURL: root.appending(path: "rag.sqlite"))
        let files = try LibraryArchive.contents(folder: docsDir, index: rag)
        #expect(files.count == 1)

        // v1 archive still opens via both restore() and open().
        let pass = "correct-horse-battery-staple"
        let v1Data = try LibraryArchive.seal(files, password: pass)
        let v1Restored = try LibraryArchive.restore(v1Data, password: pass, into: restoreV1Dir)
        #expect(FileManager.default.fileExists(atPath: v1Restored.appending(path: "lease.md").path))

        // v2 intelligence backup bundles Profile + Memory + Projects + Recipes + optional files.
        let profile = PortableAIProfile(items: [
            AIProfileItem(category: .myInstructions, text: "Always cite source lines."),
        ])
        let project = ProjectProfile(name: "Legal Review", privateTerms: "Northstar Holdings")
        let recipe = RenewalRecipe(title: "Rent & Notice", phrases: ["written notice", "monthly rent"])
        let bundle = LibraryArchive.IntelligenceBundle(
            profile: profile,
            userMemory: "Owner: Sean",
            notesMemory: "Focus on local-first design.",
            projects: [project],
            recipes: [recipe]
        )

        let v2Data = try LibraryArchive.sealIntelligence(bundle, files: files, password: pass)
        let outcome = try LibraryArchive.open(v2Data, password: pass, into: restoreV2Dir)
        #expect(outcome.version == 2)
        let restoredIntel = try #require(outcome.intelligence)
        #expect(restoredIntel.profile.approvedItems().first?.text == "Always cite source lines.")
        #expect(restoredIntel.userMemory == "Owner: Sean")
        #expect(restoredIntel.projects == [project])
        #expect(restoredIntel.recipes == [recipe])
        let restoredDocs = try #require(outcome.restoredFolder)
        #expect(FileManager.default.fileExists(atPath: restoredDocs.appending(path: "lease.md").path))

        // Wrong passphrase fails closed.
        #expect(throws: LibraryArchive.Invalid.self) {
            _ = try LibraryArchive.open(v2Data, password: "wrong-passphrase-value", into: restoreV2Dir)
        }
    }

    // MARK: - Demo 01 & Demo 04 End-to-End Verification

    @Test("Demo 01 multi-page PDF citations and stale-source recovery work end-to-end")
    func demo01MultiPagePDFAndStaleRecovery() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-demo01-\(UUID().uuidString)")
        let contractsDir = root.appending(path: "Contracts", directoryHint: .isDirectory)
        let dbURL = root.appending(path: "rag.sqlite")
        try FileManager.default.createDirectory(at: contractsDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let leaseURL = contractsDir.appending(path: "lease.md")
        try """
        # Office Lease
        Monthly rent is $3,200 due on the first day of each month.
        Automatic renewal requires 60 days written notice of nonrenewal.
        """.write(to: leaseURL, atomically: true, encoding: .utf8)

        let pdfData = try makeMultiPagePDF(pages: [
            "Service Agreement Page 1\nProvider delivers monthly maintenance.",
            "Termination Terms Page 2\nEarly cancellation incurs a $450 administrative fee.",
        ])
        try pdfData.write(to: contractsDir.appending(path: "service.pdf"))

        let rag = LocalFolderRAGIndex(databaseURL: dbURL)
        let report = rag.indexReport(folders: [contractsDir.path])
        #expect(report.stats.fileCount == 2)

        // Page 2 citation resolves accurately to PDF page 2 selection.
        let pdfHits = rag.search(query: "early cancellation administrative fee", folders: [contractsDir.path], refreshIndex: false, includeWikilinkNeighbors: false)
        let p2Hit = try #require(pdfHits.first { $0.relativePath.hasSuffix("service.pdf") })
        #expect(p2Hit.citation.hasPrefix("p.2"))
        if case .pdf(_, let selection)? = LocalLibraryOriginal.read(p2Hit, folders: [contractsDir.path]) {
            #expect(selection.string?.contains("$450") == true)
        } else {
            Issue.record("Expected verified page-2 PDF selection")
        }

        // Editing lease.md invalidates the old hit, and re-indexing immediately recovers fresh verified hits.
        let leaseHitsBefore = rag.search(query: "monthly rent", folders: [contractsDir.path], refreshIndex: false, includeWikilinkNeighbors: false)
        let oldLeaseHit = try #require(leaseHitsBefore.first { $0.relativePath.hasSuffix("lease.md") })
        try """
        # Office Lease (Amended)
        Monthly rent is $3,500 due on the first day of each month.
        Automatic renewal requires 90 days written notice of nonrenewal.
        """.write(to: leaseURL, atomically: true, encoding: .utf8)
        #expect(LocalLibraryOriginal.read(oldLeaseHit, folders: [contractsDir.path]) == nil)

        _ = rag.indexReport(folders: [contractsDir.path])
        let leaseHitsAfter = rag.search(query: "monthly rent 90 days", folders: [contractsDir.path], refreshIndex: false, includeWikilinkNeighbors: false)
        let freshHit = try #require(leaseHitsAfter.first { $0.relativePath.hasSuffix("lease.md") })
        if case .text(let text, let range)? = LocalLibraryOriginal.read(freshHit, folders: [contractsDir.path]) {
            #expect((text as NSString).substring(with: range).contains("$3,500"))
        } else {
            Issue.record("Expected verified refreshed text range after re-index")
        }
    }

    @Test("Demo 04 RenewalRecipe drafting, shelf CRUD, offline execution, and clickable citations")
    @MainActor
    func demo04RecipeDraftShelfCRUDAndOfflineRun() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-demo04-\(UUID().uuidString)")
        let docsDir = root.appending(path: "Agreements", directoryHint: .isDirectory)
        let shelfFile = root.appending(path: "Recipes/renewal.json")
        let dbURL = root.appending(path: "rag.sqlite")
        try FileManager.default.createDirectory(at: docsDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        // Parse prose-wrapped fenced JSON draft cleanly while rejecting unauthorized extra keys.
        let fencedDraft = """
        Here is your recipe:
        ```json
        {"title": "Contract Deadlines", "phrases": ["written notice", "deductible", "rolls over"]}
        ```
        """
        let parsed = try RenewalRecipe.parseDraft(fencedDraft)
        #expect(parsed.title == "Contract Deadlines")
        #expect(parsed.phrases == ["written notice", "deductible", "rolls over"])

        #expect(throws: RecipeError.self) {
            _ = try RenewalRecipe.parseDraft(#"{"title":"Bad","phrases":["renew"],"shell":"rm -rf /"}"#)
        }

        // Shelf CRUD: save, update, protect built-in, and delete.
        let shelf = RenewalRecipeShelf(file: shelfFile)
        try shelf.save(parsed)
        #expect(try shelf.load() == [parsed])

        let updated = RenewalRecipe(title: "Contract Deadlines v2", phrases: ["written notice", "deductible"])
        try shelf.save(updated, replacing: parsed.id)
        #expect(try shelf.load() == [updated])

        #expect(throws: RecipeError.self) {
            try shelf.delete(id: RenewalRecipe.builtIn.id)
        }
        #expect(throws: RecipeError.self) {
            try shelf.save(RenewalRecipe(title: "Renewal review", phrases: ["renew"]))
        }

        // Run recipe offline across multiple documents and verify every matched citation reopens cleanly.
        try "Lease renews yearly unless 60 days written notice is given.\n".write(
            to: docsDir.appending(path: "lease.md"), atomically: true, encoding: .utf8
        )
        try "Auto policy has a $500 collision deductible.\n".write(
            to: docsDir.appending(path: "insurance.txt"), atomically: true, encoding: .utf8
        )
        try "General grocery shopping list: milk, coffee, oats.\n".write(
            to: docsDir.appending(path: "groceries.md"), atomically: true, encoding: .utf8
        )

        let rag = LocalFolderRAGIndex(databaseURL: dbURL)
        let sources = updated.run(in: [docsDir.path], index: rag)
        #expect(sources.count == 3)

        let leaseSource = try #require(sources.first { $0.name.hasSuffix("lease.md") })
        let policySource = try #require(sources.first { $0.name.hasSuffix("insurance.txt") })
        let grocerySource = try #require(sources.first { $0.name.hasSuffix("groceries.md") })
        #expect(leaseSource.hits.count == 1)
        #expect(policySource.hits.count == 1)
        #expect(grocerySource.hits.isEmpty && grocerySource.hadText)

        for hit in leaseSource.hits + policySource.hits {
            #expect(LocalLibraryOriginal.read(hit, folders: [docsDir.path]) != nil)
        }

        let report = RenewalRecipe.reportText(sources, title: updated.title)
        #expect(report.contains("Contract Deadlines v2"))
        #expect(report.contains("lease.md"))
        #expect(report.contains("insurance.txt"))
        #expect(report.contains("No matching clause found"))

        try shelf.delete(id: updated.id)
        #expect(try shelf.load().isEmpty)
    }

    // MARK: - Helpers

    private func createZip(at destination: URL, entries: [(String, Data)]) throws {
        // Build a valid stored-method ZIP archive via Python zipfile (standard on macOS).
        let staging = destination.deletingLastPathComponent().appending(path: "zip-stage-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: staging) }

        var payload: [[String: String]] = []
        for (idx, (name, data)) in entries.enumerated() {
            let tmpFile = staging.appending(path: "entry-\(idx).bin")
            try data.write(to: tmpFile)
            payload.append(["name": name, "src": tmpFile.path])
        }
        let manifestURL = staging.appending(path: "manifest.json")
        try JSONSerialization.data(withJSONObject: payload).write(to: manifestURL)

        let proc = Process()
        proc.executableURL = URL(filePath: "/usr/bin/python3")
        proc.arguments = [
            "-c",
            """
            import json, sys, zipfile
            dest, manifest = sys.argv[1], sys.argv[2]
            with open(manifest) as f:
                items = json.load(f)
            with zipfile.ZipFile(dest, "w", compression=zipfile.ZIP_DEFLATED) as zf:
                for item in items:
                    with open(item["src"], "rb") as src:
                        zf.writestr(item["name"], src.read())
            """,
            destination.path,
            manifestURL.path,
        ]
        try proc.run()
        proc.waitUntilExit()
        #expect(proc.terminationStatus == 0)
    }

    private func makeMultiPagePDF(pages: [String]) throws -> Data {
        let data = NSMutableData()
        var mediaBox = CGRect(x: 0, y: 0, width: 612, height: 792)
        guard let consumer = CGDataConsumer(data: data as CFMutableData),
              let cgContext = CGContext(consumer: consumer, mediaBox: &mediaBox, nil)
        else {
            throw NSError(domain: "PortableLibraryAndDemosTests", code: 1)
        }
        for text in pages {
            cgContext.beginPDFPage(nil)
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(cgContext: cgContext, flipped: false)
            NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: 12)])
                .draw(in: CGRect(x: 40, y: 40, width: 520, height: 700))
            NSGraphicsContext.restoreGraphicsState()
            cgContext.endPDFPage()
        }
        cgContext.closePDF()
        return data as Data
    }
}
