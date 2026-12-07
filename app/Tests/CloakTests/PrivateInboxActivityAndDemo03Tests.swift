import CloakChat
import CloakDoor
import CommonCrypto
import CryptoKit
import Foundation
import Testing

@Suite("Private Inbox, Unified Activity Dashboard, and Firewall Demo 03")
struct PrivateInboxActivityAndDemo03Tests {
    @Test("PrivateInboxStore captures notes and files locally, blocks secret files, stages profile items as pending, appends memory, saves to approved Library folders, and round-trips in v2 archives")
    func privateInboxLifecycleSecurityAndArchiveRoundTrip() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-inbox-test-\(UUID().uuidString)")
        let inboxDir = root.appending(path: "inbox", directoryHint: .isDirectory)
        let profileDir = root.appending(path: "profile", directoryHint: .isDirectory)
        let memoryDir = root.appending(path: "memory", directoryHint: .isDirectory)
        let approvedDir = root.appending(path: "ApprovedContracts", directoryHint: .isDirectory)
        let unapprovedDir = root.appending(path: "UnapprovedFolder", directoryHint: .isDirectory)
        let sourceDir = root.appending(path: "Incoming", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: approvedDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: unapprovedDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: sourceDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let store = PrivateInboxStore(folder: inboxDir)
        let profileStore = PortableAIProfileStore(folder: profileDir)
        let memoryStore = LocalMemoryStore(folder: memoryDir, hermesFolder: root.appending(path: "hermes"))

        // 1. Capture note with blank title -> auto-derives title & creates .metadata_never_index.
        let note = try store.capture(
            title: "",
            body: "# Weekly Architecture Note\nPrefer strict Swift 6 concurrency and local-first storage.",
            source: .note
        )
        #expect(note.title == "Weekly Architecture Note")
        #expect(note.status == .inbox)
        #expect(store.pendingCount() == 1)
        #expect(FileManager.default.fileExists(atPath: inboxDir.appending(path: ".metadata_never_index").path))

        // 2. Capture valid local Markdown file, and refuse .env / .pem credential files.
        let incomingNoteURL = sourceDir.appending(path: "vendor-call.md")
        try "Vendor confirmed 45 days written notice for cancellation.".write(to: incomingNoteURL, atomically: true, encoding: .utf8)
        let fileItem = try await store.captureFile(url: incomingNoteURL)
        #expect(fileItem.source == .file)
        #expect(fileItem.body.contains("45 days written notice"))

        let envURL = sourceDir.appending(path: ".env")
        try "SECRET=never_import_me\n".write(to: envURL, atomically: true, encoding: .utf8)
        await #expect(throws: PrivateInboxError.self) {
            _ = try await store.captureFile(url: envURL)
        }
        let pemURL = sourceDir.appending(path: "server.pem")
        try "fake pem".write(to: pemURL, atomically: true, encoding: .utf8)
        await #expect(throws: PrivateInboxError.self) {
            _ = try await store.captureFile(url: pemURL)
        }

        // 3. Staging into Portable AI Profile ALWAYS enters Review Queue as .pending (never auto-approved).
        let staged = try store.stageInProfileReviewQueue(
            item: note,
            category: .howIWork,
            text: "Prefers strict Swift 6 concurrency and local-first storage.",
            profileStore: profileStore
        )
        #expect(staged.reviewState == .pending)
        #expect(staged.provenance.kind == .privateInbox)
        #expect(staged.provenance.sourceTitle == "Weekly Architecture Note")
        let loadedProfile = profileStore.load()
        #expect(loadedProfile.pendingCount == 1)
        #expect(loadedProfile.approvedCount == 0)

        // 4. Appending to Memory writes cleanly to MEMORY.md and records promotion.
        try store.appendToMemory(
            item: note,
            noteLine: "Prefer strict Swift 6 concurrency.",
            memoryStore: memoryStore,
            syncHermes: false
        )
        let loadedMemory = memoryStore.load(syncHermes: false)
        #expect(loadedMemory.memory.contains("- Prefer strict Swift 6 concurrency."))

        // 5. Save to approved Library folder succeeds (collision-safe) and rejects unapproved folders.
        #expect(throws: PrivateInboxError.self) {
            _ = try store.saveToApprovedLibraryFolder(
                item: fileItem,
                folderPath: unapprovedDir.path,
                approvedFolders: [approvedDir.path]
            )
        }
        let savedMD = try store.saveToApprovedLibraryFolder(
            item: fileItem,
            folderPath: approvedDir.path,
            approvedFolders: [approvedDir.path]
        )
        #expect(FileManager.default.fileExists(atPath: savedMD.path))
        let savedMD2 = try store.saveToApprovedLibraryFolder(
            item: fileItem,
            folderPath: approvedDir.path,
            approvedFolders: [approvedDir.path]
        )
        #expect(savedMD2.lastPathComponent != savedMD.lastPathComponent)

        // Saved file is immediately searchable via LocalFolderRAGIndex.
        let rag = LocalFolderRAGIndex(databaseURL: root.appending(path: "rag.sqlite"))
        let hits = rag.search(query: "45 days written notice", folders: [approvedDir.path], refreshIndex: true)
        #expect(!hits.isEmpty)

        // 6. Conversion to ImportedConversation preserves .privateInbox provenance.
        let conv = note.asImportedConversation()
        #expect(conv.provider == .privateInbox)
        #expect(conv.messages.count == 1)
        #expect(conv.messages[0].role == .user)

        // 7. Encrypted v2 .cloaklibrary archive preserves Private Inbox items cleanly.
        let allItems = store.loadAll()
        let bundle = LibraryArchive.IntelligenceBundle(
            profile: loadedProfile,
            userMemory: loadedMemory.user,
            notesMemory: loadedMemory.memory,
            projects: [],
            recipes: [],
            inboxItems: allItems
        )
        let sealed = try LibraryArchive.sealIntelligence(bundle, files: [], password: "correct horse battery staple")
        let opened = try LibraryArchive.open(sealed, password: "correct horse battery staple", into: nil)
        #expect(opened.version == 2)
        #expect(opened.intelligence?.inboxItems?.count == allItems.count)
        #expect(opened.intelligence?.inboxItems?.contains(where: { $0.id == note.id }) == true)
    }

    @Test("LibraryArchive v2 decodes cross-platform ISO-8601 timestamps from Windows/Linux exports")
    func libraryArchiveV2DecodesCrossPlatformISO8601Dates() throws {
        // Seal a v2 archive whose JSON plaintext uses ISO-8601 date strings (matching cross-platform exports)
        // and verify macOS `LibraryArchive.open` decodes it cleanly alongside Apple reference-date floats.
        let isoJson = """
        {
          "files": [],
          "intelligence": {
            "profile": {
              "version": 1,
              "updatedAt": "2026-12-06T18:00:00Z",
              "items": [
                {
                  "id": "11111111-2222-4333-8444-555555555555",
                  "category": "how_i_work",
                  "text": "Cross-platform backup verified.",
                  "isEnabled": true,
                  "reviewState": "approved",
                  "provenance": { "kind": "manual", "flags": [] },
                  "createdAt": "2026-12-06T18:00:00.123Z",
                  "updatedAt": "2026-12-06T18:00:00Z"
                }
              ]
            },
            "userMemory": "Cross-platform owner",
            "notesMemory": "- Works across Mac, Windows, and Linux",
            "projects": [],
            "recipes": [{ "title": "Renewals", "phrases": ["renew"] }],
            "inboxItems": [
              {
                "id": "44444444-2222-4333-8444-555555555555",
                "createdAt": "2026-12-06T18:00:00Z",
                "updatedAt": "2026-12-06T18:00:00Z",
                "title": "Windows note",
                "body": "Exported with ISO-8601 dates.",
                "source": "note",
                "sourceName": null,
                "detailBadge": null,
                "status": "inbox",
                "promotedTo": []
              }
            ],
            "exportedAt": "2026-12-06T18:00:00Z"
          }
        }
        """
        let pass = Array("correct horse battery staple".utf8)
        let salt = Data(repeating: 0x2A, count: 16)
        var derived = [UInt8](repeating: 0, count: 32)
        let status = pass.withUnsafeBytes { p in
            salt.withUnsafeBytes { s in
                CCKeyDerivationPBKDF(
                    CCPBKDFAlgorithm(kCCPBKDF2),
                    p.bindMemory(to: Int8.self).baseAddress,
                    p.count,
                    s.bindMemory(to: UInt8.self).baseAddress,
                    salt.count,
                    CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256),
                    600_000,
                    &derived,
                    32
                )
            }
        }
        #expect(status == kCCSuccess)
        let key = SymmetricKey(data: derived)
        let box = try AES.GCM.seal(
            Data(isoJson.utf8),
            using: key,
            authenticating: Data("sh.regents.cloak.library/2".utf8)
        )
        let envelope: [String: Any] = [
            "format": "sh.regents.cloak.library",
            "version": 2,
            "salt": salt.base64EncodedString(),
            "nonce": Data(box.nonce).base64EncodedString(),
            "ciphertext": (box.ciphertext + box.tag).base64EncodedString(),
        ]
        let sealed = try JSONSerialization.data(withJSONObject: envelope)

        let opened = try LibraryArchive.open(sealed, password: "correct horse battery staple", into: nil)
        #expect(opened.version == 2)
        #expect(opened.intelligence?.profile.items.count == 1)
        #expect(opened.intelligence?.profile.items.first?.text == "Cross-platform backup verified.")
        #expect(opened.intelligence?.inboxItems?.count == 1)
        #expect(opened.intelligence?.inboxItems?.first?.body == "Exported with ISO-8601 dates.")
        #expect(opened.intelligence?.recipes.count == 1)
    }

    @Test("SecretFirewallDemo (Demo 03) blocks synthetic Stripe & AWS credentials before dispatch and reversibly masks/restores PII locally")
    func secretFirewallDemo03Verification() {
        let report = SecretFirewallDemo.run()
        #expect(report.passed)
        #expect(report.secretBlocked)
        #expect(report.secretErrorCode == "secret_blocked")
        #expect(report.bytesSentOnSecretAttempt == 0)
        #expect(report.detectedSecretKinds.contains("Stripe Live Key"))
        #expect(report.detectedSecretKinds.contains("AWS Access Key"))
        #expect(report.maskedEntityCount >= 3)
        #expect(!report.maskedOutboundPrompt.contains("alex.mercer@northstar.example"))
        #expect(!report.maskedOutboundPrompt.contains("/Users/alex/northstar-contracts/lease.md"))
        #expect(!report.maskedOutboundPrompt.contains("Northstar Holdings"))
        #expect(report.restoredLocalReply.contains("alex.mercer@northstar.example"))
        #expect(report.restoredLocalReply.contains("/Users/alex/northstar-contracts/lease.md"))
        #expect(report.restoredLocalReply.contains("Northstar Holdings"))
        #expect(report.restoredPlaceholderCount >= 3)
        #expect(report.durationMs >= 1)

        // Live policy with blockSecrets=false must honestly report not-blocked instead of faking a pass.
        let disabledPolicy = PrivacyShieldPolicy(blockSecrets: false, maskEntities: true, neuralPII: false, privateTerms: ["Acme Corp"])
        let unblocked = SecretFirewallDemo.run(input: SecretFirewallDemo.SamplePreset.stripeAndAWS.text, policy: disabledPolicy)
        #expect(unblocked.usedActivePolicy)
        #expect(!unblocked.policyBlockSecrets)
        #expect(!unblocked.secretBlocked)
        #expect(!unblocked.detectedSecretKinds.isEmpty)
        #expect(unblocked.secretBlockMessage.contains("OFF"))

        // Custom PII-only payload without secrets is not falsely blocked, and masks custom private words.
        let piiReport = SecretFirewallDemo.run(input: "Send report to bob@acme.example for Acme Corp.", policy: disabledPolicy)
        #expect(!piiReport.secretBlocked)
        #expect(piiReport.detectedSecretKinds.isEmpty)
        #expect(piiReport.maskedEntityCount >= 2)
        #expect(!piiReport.maskedOutboundPrompt.contains("bob@acme.example"))
        #expect(!piiReport.maskedOutboundPrompt.contains("Acme Corp"))
        #expect(piiReport.restoredLocalReply.contains("bob@acme.example"))
    }

    @Test("ActivityDashboardSummary aggregates Context API audits, active grants, and SpendSnapshot per-app rollups")
    @MainActor
    func activityDashboardSummaryAggregation() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-activity-test-\(UUID().uuidString)")
        let permDir = root.appending(path: "permissions", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: permDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let center = PermissionCenter(folder: permDir)
        let appID = UUID()
        center.grant(
            appID: appID,
            appName: "Claude Code",
            scopes: [.readLibraryFiles, .readAIProfile],
            purpose: "Weekly synthesis",
            duration: .oneHour
        )
        _ = await center.authorize(
            appID: appID,
            appName: "Claude Code",
            scope: .readLibraryFiles,
            endpoint: "/v1/context/search",
            purpose: "Check renewal date"
        )
        _ = await center.authorize(
            appID: appID,
            appName: "Claude Code",
            scope: .readFinancialInfo,
            endpoint: "/v1/context/financial",
            purpose: "Read wallet"
        )

        let ledger = SpendLedger(file: root.appending(path: "spend.json"))
        let arcNet = PaymentNetwork.network(for: .arc)
        let quote = SpendQuote(
            idempotencyKey: "k-1",
            appID: appID,
            service: "NEAR AI",
            provider: "near",
            recipient: nil,
            network: .arc,
            expectedChainID: arcNet.chainID,
            asset: "USDC",
            maxMicroUSD: 250_000,
            leavesThisMac: "Masked prompt via NEAR AI"
        )
        let decision = await ledger.authorize(quote, policy: SpendPolicy(enabled: true))
        guard case .approved(let resID) = decision else {
            Issue.record("Expected SpendLedger to approve valid test quote")
            return
        }
        await ledger.settle(reservationID: resID, actualMicroUSD: 120_000)
        let spend = await ledger.snapshot()

        let summary = ActivityDashboardSummary.build(
            apps: [],
            requests: [],
            auditEvents: center.auditLog,
            activeGrants: center.activeGrants,
            spendSnapshot: spend
        )

        #expect(summary.contextAllowedCount == 1)
        #expect(summary.contextDeniedCount == 1)
        #expect(summary.contextHardBlockedCount == 1)
        #expect(summary.activeGrantCount == 1)
        #expect(summary.spendTodayMicroUSD == 120_000)
        #expect(summary.spendMonthMicroUSD == 120_000)
        #expect(summary.timeline.count == 3)
        #expect(summary.timeline.contains { $0.category == .contextAPI })
        #expect(summary.timeline.contains { $0.category == .blocked })
        #expect(summary.timeline.contains { $0.category == .spend })
    }
}
