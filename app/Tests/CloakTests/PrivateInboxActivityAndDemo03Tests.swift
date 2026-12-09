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
        let inboxDir = root.appending(path: "inbox", directoryHint: .isDirectory), profileDir = root.appending(path: "profile", directoryHint: .isDirectory), memoryDir = root.appending(path: "memory", directoryHint: .isDirectory)
        let approvedDir = root.appending(path: "ApprovedContracts", directoryHint: .isDirectory), unapprovedDir = root.appending(path: "UnapprovedFolder", directoryHint: .isDirectory), sourceDir = root.appending(path: "Incoming", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: approvedDir, withIntermediateDirectories: true); try FileManager.default.createDirectory(at: unapprovedDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: sourceDir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: root) }
        let store = PrivateInboxStore(folder: inboxDir), profileStore = PortableAIProfileStore(folder: profileDir), memoryStore = LocalMemoryStore(folder: memoryDir, hermesFolder: root.appending(path: "hermes"))

        let note = try store.capture(title: "", body: "# Weekly Architecture Note\nPrefer strict Swift 6 concurrency and local-first storage.", source: .note)
        #expect(note.title == "Weekly Architecture Note"); #expect(note.status == .inbox); #expect(store.pendingCount() == 1); #expect(FileManager.default.fileExists(atPath: inboxDir.appending(path: ".metadata_never_index").path))

        let incomingNoteURL = sourceDir.appending(path: "vendor-call.md"); try "Vendor confirmed 45 days written notice for cancellation.".write(to: incomingNoteURL, atomically: true, encoding: .utf8)
        let fileItem = try await store.captureFile(url: incomingNoteURL); #expect(fileItem.source == .file); #expect(fileItem.body.contains("45 days written notice"))
        let envURL = sourceDir.appending(path: ".env"); try "SECRET=never_import_me\n".write(to: envURL, atomically: true, encoding: .utf8)
        await #expect(throws: PrivateInboxError.self) { _ = try await store.captureFile(url: envURL) }
        let pemURL = sourceDir.appending(path: "server.pem"); try "fake pem".write(to: pemURL, atomically: true, encoding: .utf8)
        await #expect(throws: PrivateInboxError.self) { _ = try await store.captureFile(url: pemURL) }

        let staged = try store.stageInProfileReviewQueue(item: note, category: .howIWork, text: "Prefers strict Swift 6 concurrency and local-first storage.", profileStore: profileStore)
        #expect(staged.reviewState == .pending); #expect(staged.provenance.kind == .privateInbox); #expect(staged.provenance.sourceTitle == "Weekly Architecture Note")
        let loadedProfile = profileStore.load(); #expect(loadedProfile.pendingCount == 1); #expect(loadedProfile.approvedCount == 0)

        try store.appendToMemory(item: note, noteLine: "Prefer strict Swift 6 concurrency.", memoryStore: memoryStore, syncHermes: false)
        let loadedMemory = memoryStore.load(syncHermes: false); #expect(loadedMemory.memory.contains("- Prefer strict Swift 6 concurrency."))

        #expect(throws: PrivateInboxError.self) { _ = try store.saveToApprovedLibraryFolder(item: fileItem, folderPath: unapprovedDir.path, approvedFolders: [approvedDir.path]) }
        let savedMD = try store.saveToApprovedLibraryFolder(item: fileItem, folderPath: approvedDir.path, approvedFolders: [approvedDir.path]); #expect(FileManager.default.fileExists(atPath: savedMD.path))
        let savedMD2 = try store.saveToApprovedLibraryFolder(item: fileItem, folderPath: approvedDir.path, approvedFolders: [approvedDir.path]); #expect(savedMD2.lastPathComponent != savedMD.lastPathComponent)
        #expect(!LocalFolderRAGIndex(databaseURL: root.appending(path: "rag.sqlite")).search(query: "45 days written notice", folders: [approvedDir.path], refreshIndex: true).isEmpty)

        let conv = note.asImportedConversation(); #expect(conv.provider == .privateInbox); #expect(conv.messages.count == 1); #expect(conv.messages[0].role == .user)

        let allItems = store.loadAll(), bundle = LibraryArchive.IntelligenceBundle(profile: loadedProfile, userMemory: loadedMemory.user, notesMemory: loadedMemory.memory, projects: [], recipes: [], inboxItems: allItems)
        let sealed = try LibraryArchive.sealIntelligence(bundle, files: [], password: "correct horse battery staple")
        let opened = try LibraryArchive.open(sealed, password: "correct horse battery staple", into: nil)
        #expect(opened.version == 2); #expect(opened.intelligence?.inboxItems?.count == allItems.count); #expect(opened.intelligence?.inboxItems?.contains(where: { $0.id == note.id }) == true)
    }

    @Test("LibraryArchive v2 decodes cross-platform ISO-8601 timestamps from Windows/Linux exports")
    func libraryArchiveV2DecodesCrossPlatformISO8601Dates() throws {
        let isoJson = #"{"files":[],"intelligence":{"profile":{"version":1,"updatedAt":"2026-12-06T18:00:00Z","items":[{"id":"11111111-2222-4333-8444-555555555555","category":"how_i_work","text":"Cross-platform backup verified.","isEnabled":true,"reviewState":"approved","provenance":{"kind":"manual","flags":[]},"createdAt":"2026-12-06T18:00:00.123Z","updatedAt":"2026-12-06T18:00:00Z"}]},"userMemory":"Cross-platform owner","notesMemory":"- Works across Mac, Windows, and Linux","projects":[],"recipes":[{"title":"Renewals","phrases":["renew"]}],"inboxItems":[{"id":"44444444-2222-4333-8444-555555555555","createdAt":"2026-12-06T18:00:00Z","updatedAt":"2026-12-06T18:00:00Z","title":"Windows note","body":"Exported with ISO-8601 dates.","source":"note","sourceName":null,"detailBadge":null,"status":"inbox","promotedTo":[]}],"exportedAt":"2026-12-06T18:00:00Z"}}"#
        let pass = Array("correct horse battery staple".utf8), salt = Data(repeating: 0x2A, count: 16); var derived = [UInt8](repeating: 0, count: 32)
        let status = pass.withUnsafeBytes { p in salt.withUnsafeBytes { s in CCKeyDerivationPBKDF(CCPBKDFAlgorithm(kCCPBKDF2), p.bindMemory(to: Int8.self).baseAddress, p.count, s.bindMemory(to: UInt8.self).baseAddress, salt.count, CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256), 600_000, &derived, 32) } }
        #expect(status == kCCSuccess)
        let box = try AES.GCM.seal(Data(isoJson.utf8), using: SymmetricKey(data: derived), authenticating: Data("sh.regents.cloak.library/2".utf8))
        let sealed = try JSONSerialization.data(withJSONObject: ["format": "sh.regents.cloak.library", "version": 2, "salt": salt.base64EncodedString(), "nonce": Data(box.nonce).base64EncodedString(), "ciphertext": (box.ciphertext + box.tag).base64EncodedString()])
        let opened = try LibraryArchive.open(sealed, password: "correct horse battery staple", into: nil)
        #expect(opened.version == 2); #expect(opened.intelligence?.profile.items.count == 1); #expect(opened.intelligence?.profile.items.first?.text == "Cross-platform backup verified.")
        #expect(opened.intelligence?.inboxItems?.count == 1); #expect(opened.intelligence?.inboxItems?.first?.body == "Exported with ISO-8601 dates."); #expect(opened.intelligence?.recipes.count == 1)
    }

    @Test("SecretFirewallDemo (Demo 03) blocks synthetic Stripe & AWS credentials before dispatch and reversibly masks/restores PII locally")
    func secretFirewallDemo03Verification() {
        let report = SecretFirewallDemo.run()
        #expect(report.passed && report.secretBlocked && report.secretErrorCode == "secret_blocked" && report.bytesSentOnSecretAttempt == 0)
        #expect(report.detectedSecretKinds.contains("Stripe Live Key") && report.detectedSecretKinds.contains("AWS Access Key") && report.maskedEntityCount >= 3)
        #expect(!report.maskedOutboundPrompt.contains("alex.mercer@northstar.example") && !report.maskedOutboundPrompt.contains("/Users/alex/northstar-contracts/lease.md") && !report.maskedOutboundPrompt.contains("Northstar Holdings"))
        #expect(report.restoredLocalReply.contains("alex.mercer@northstar.example") && report.restoredLocalReply.contains("/Users/alex/northstar-contracts/lease.md") && report.restoredLocalReply.contains("Northstar Holdings"))
        #expect(report.restoredPlaceholderCount >= 3 && report.durationMs >= 1)

        let disabledPolicy = PrivacyShieldPolicy(blockSecrets: false, maskEntities: true, neuralPII: false, privateTerms: ["Acme Corp"])
        let unblocked = SecretFirewallDemo.run(input: SecretFirewallDemo.SamplePreset.stripeAndAWS.text, policy: disabledPolicy)
        #expect(unblocked.usedActivePolicy && !unblocked.policyBlockSecrets && !unblocked.secretBlocked && !unblocked.detectedSecretKinds.isEmpty && unblocked.secretBlockMessage.contains("OFF"))

        let piiReport = SecretFirewallDemo.run(input: "Send report to bob@acme.example for Acme Corp.", policy: disabledPolicy)
        #expect(!piiReport.secretBlocked && piiReport.detectedSecretKinds.isEmpty && piiReport.maskedEntityCount >= 2)
        #expect(!piiReport.maskedOutboundPrompt.contains("bob@acme.example") && !piiReport.maskedOutboundPrompt.contains("Acme Corp") && piiReport.restoredLocalReply.contains("bob@acme.example"))
    }

    @Test("ActivityDashboardSummary aggregates Context API audits, active grants, and SpendSnapshot per-app rollups")
    @MainActor
    func activityDashboardSummaryAggregation() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-activity-test-\(UUID().uuidString)"), permDir = root.appending(path: "permissions", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: permDir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: root) }
        let center = PermissionCenter(folder: permDir), appID = UUID()
        center.grant(appID: appID, appName: "Claude Code", scopes: [.readLibraryFiles, .readAIProfile], purpose: "Weekly synthesis", duration: .oneHour)
        _ = await center.authorize(appID: appID, appName: "Claude Code", scope: .readLibraryFiles, endpoint: "/v1/context/search", purpose: "Check renewal date")
        _ = await center.authorize(appID: appID, appName: "Claude Code", scope: .readFinancialInfo, endpoint: "/v1/context/financial", purpose: "Read wallet")

        let ledger = SpendLedger(file: root.appending(path: "spend.json")), arcNet = PaymentNetwork.network(for: .arc)
        let quote = SpendQuote(idempotencyKey: "k-1", appID: appID, service: "NEAR AI", provider: "near", recipient: nil, network: .arc, expectedChainID: arcNet.chainID, asset: "USDC", maxMicroUSD: 250_000, leavesThisMac: "Masked prompt via NEAR AI")
        guard case .approved(let resID) = await ledger.authorize(quote, policy: SpendPolicy(enabled: true)) else { Issue.record("Expected SpendLedger to approve valid test quote"); return }
        await ledger.settle(reservationID: resID, actualMicroUSD: 120_000)
        let summary = ActivityDashboardSummary.build(apps: [], requests: [], auditEvents: center.auditLog, activeGrants: center.activeGrants, spendSnapshot: await ledger.snapshot())
        #expect(summary.contextAllowedCount == 1 && summary.contextDeniedCount == 1 && summary.contextHardBlockedCount == 1 && summary.activeGrantCount == 1)
        #expect(summary.spendTodayMicroUSD == 120_000 && summary.spendMonthMicroUSD == 120_000 && summary.timeline.count == 3)
        #expect(summary.timeline.contains { $0.category == .contextAPI } && summary.timeline.contains { $0.category == .blocked } && summary.timeline.contains { $0.category == .spend })
    }
}
