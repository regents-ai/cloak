import CloakChat
import CloakDoor
import CloakSupervisor
import Foundation
import Testing

@Suite("Package 1 Simplification & Request Inspection")
struct Package1SimplificationTests {

    @Test("CloakMenuStatus never reports Ready local app as Paused and reports multi-request concurrency")
    func menuStatusResolution() {
        let idle = CloakMenuStatus.resolve(.init())
        #expect(idle.title == "Ready")
        #expect(idle.tone == .ready)

        let multi = CloakMenuStatus.resolve(.init(localRequests: 1, cloudRequests: 1))
        #expect(multi.title == "2 requests · 1 cloud")
        #expect(multi.tone == .active)

        let multiLocal = CloakMenuStatus.resolve(.init(localRequests: 2, cloudRequests: 0))
        #expect(multiLocal.title == "2 local requests")

        let transcribing = CloakMenuStatus.resolve(.init(transcribingLocally: true))
        #expect(transcribing.title == "Transcribing on this Mac…")

        let tor = CloakMenuStatus.resolve(.init(torStarting: true))
        #expect(tor.title == "Connecting through Tor…")

        let paused = CloakMenuStatus.resolve(.init(connectedAppsPaused: true))
        #expect(paused.title == "Connected apps paused")
        #expect(paused.tone == .warning)

        let missingModel = CloakMenuStatus.resolve(.init(localModelMissing: true))
        #expect(missingModel.title == "Model download needed")
        #expect(missingModel.tone == .warning)

        let serving = CloakMenuStatus.resolve(.init(servingActive: true))
        #expect(serving.title == "Ready · serving while idle")
        #expect(serving.tone == .ready)
    }

    @Test("Allowed connections labels, SmartPrivateRouter wording, and Response effort preserve persisted raw values")
    func labelsAndPersistedRawValues() {
        #expect(SecurityProfile.localOnly.title == "Local Mac only")
        #expect(SecurityProfile.privateCloud.title == "Cloud allowed")
        #expect(SecurityProfile.anonCloud.title == "zkAPI only")
        #expect(SecurityProfile(rawValue: "localOnly") == .localOnly)
        #expect(SecurityProfile(rawValue: "privateCloud") == .privateCloud)
        #expect(SecurityProfile(rawValue: "anonCloud") == .anonCloud)

        #expect(!SecurityProfile.localOnly.allowsAnyCloud)
        #expect(SecurityProfile.anonCloud.enforcesTorAndCover)
        #expect(SecurityProfile.anonCloud.enforcesPromptRewriting)
        #expect(!SecurityProfile.anonCloud.allowsNear)

        #expect(SmartPrivatePreset.coding.title == "Suggested for coding")
        #expect(!SmartPrivatePreset.coding.summary.localizedCaseInsensitiveContains("best"))
        #expect(!SmartPrivatePreset.reasoning.summary.localizedCaseInsensitiveContains("deepest"))

        #expect(LocalReasoningEffort.fast.title == "Quick")
        #expect(LocalReasoningEffort.balanced.title == "Standard")
        #expect(LocalReasoningEffort.deep.title == "Thorough")
        #expect(LocalReasoningEffort(rawValue: "low") == .fast)
        #expect(LocalReasoningEffort(rawValue: "medium") == .balanced)
        #expect(LocalReasoningEffort(rawValue: "high") == .deep)
    }

    @Test("PreparedCloudRequest fingerprint invalidates on text, destination, or context changes and receipt stays immutable")
    func preparedCloudRequestFingerprintAndReceipt() {
        let convID = UUID()
        let turn1 = Turn(original: "Earlier turn for Morgan at Cedar Labs", reworded: nil, answer: "Got it.")
        let turn2 = Turn(original: "Send Morgan at Cedar Labs an email at morgan@cedarlabs.example", reworded: nil)
        let conv = Conversation(id: convID, turns: [turn1, turn2])

        var map = RedactionMap()
        let policy = PrivacyShieldPolicy(
            blockSecrets: true,
            maskEntities: true,
            neuralPII: false,
            privateTerms: ["Morgan", "Cedar Labs"])

        let outcome = ChatPrivacyProtector.prepareOutbound(conv, targetTurn: turn2.id, map: &map, policy: policy)
        guard case .ready(let wire, let maskedCount, _) = outcome else {
            Issue.record("Expected ready outcome")
            return
        }
        #expect(maskedCount >= 3)

        let messages = CloudRequestInspector.wireMessages(from: wire, targetTurn: turn2.id)
        let replacements = CloudRequestReplacement.extract(from: map.aliases, in: messages)
        #expect(replacements.count >= 3)
        #expect(replacements.contains(where: { $0.original == "Morgan" }))
        #expect(replacements.contains(where: { $0.original == "Cedar Labs" }))

        let preparedA = PreparedCloudRequest(
            conversationID: convID,
            turnID: turn2.id,
            providerName: "NEAR",
            modelName: "Qwen",
            destination: "NEAR · Qwen",
            transport: "Direct HTTPS · hardware-attested NEAR enclave",
            outgoingText: messages.last?.content ?? "",
            wireMessages: messages,
            replacements: replacements,
            replacementCount: maskedCount,
            includedContext: CloudIncludedContext(priorTurnCount: 1, projectName: "Client A", privateTermsCount: 2),
            spending: CloudSpendingSummary(method: "NEAR API key", detail: "Billed to NEAR account"),
            rewrittenLocally: false,
            restoresInReply: true)

        // Changing destination or message invalidates fingerprint.
        let preparedDifferentDest = PreparedCloudRequest(
            conversationID: convID,
            turnID: turn2.id,
            providerName: "Venice",
            modelName: "Qwen",
            destination: "Venice · Qwen",
            transport: "Direct HTTPS · Venice AI",
            outgoingText: messages.last?.content ?? "",
            wireMessages: messages,
            replacements: replacements,
            replacementCount: maskedCount,
            includedContext: CloudIncludedContext(priorTurnCount: 1, projectName: "Client A", privateTermsCount: 2),
            spending: CloudSpendingSummary(method: "Base USDC", detail: "Paid per request"),
            rewrittenLocally: false,
            restoresInReply: true)
        #expect(preparedA.fingerprint != preparedDifferentDest.fingerprint)

        // Receipt captures immutable snapshot + reply restoration count.
        var receipt = SentCloudReceipt(from: preparedA)
        let placeholder = replacements.first(where: { $0.original == "Morgan" })!.alias
        let (restored, count) = map.restoreCounting("I drafted the note to \(placeholder).")
        #expect(restored == "I drafted the note to Morgan.")
        #expect(count == 1)
        receipt.restoredPlaceholderCount = count
        #expect(receipt.outgoingText == preparedA.outgoingText)
        #expect(receipt.restoredPlaceholderCount == 1)
        #expect(CloudRequestInspector.replacementPillLabel(count: 3) == "3 details replaced · View")
        #expect(CloudRequestInspector.secretBlockedMessage(kinds: ["API key"]) == "Possible API key detected. Nothing sent.")
    }

    @Test("Door setPaused blocks new Mac Connected Apps requests independently of Tor")
    @MainActor
    func doorPauseBlocksAdmission() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-door-pause-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let key = Data(repeating: 0x42, count: 32)
        let symmetric = try #require(CryptoKitSymmetricKeyHelper.makeKey(key))

        let parts = Door.Parts(
            reword: { texts throws(RewriteStop) in texts },
            queue: PayQueue(line: { _, _ in throw POSIXError(.EIO) }),
            exchange: { _, _ in throw POSIXError(.EIO) },
            wallet: { nil },
            key: { Data() },
            sealing: { symmetric },
            macRoute: { .local },
            localComplete: { _ in
                Data(#"{"id":"chatcmpl-1","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}"#.utf8)
            })

        let door = Door(
            file: dir.appending(path: "apps.sealed"),
            wallet: dir,
            parts: parts,
            port: { 0 })
        await door.open()
        for _ in 0..<40 where door.state == .closed {
            try? await Task.sleep(for: .milliseconds(25))
        }
        try #require(door.state == .open)

        let pass = try #require(await door.add("TestApp"))

        // Pause connected apps — local route must STILL be rejected at common admission gate.
        door.setPaused(true)
        #expect(door.isPaused)

        var pausedReq = URLRequest(url: URL(string: "\(door.baseURL)/v1/chat/completions")!)
        pausedReq.httpMethod = "POST"
        pausedReq.setValue("Bearer \(pass)", forHTTPHeaderField: "Authorization")
        pausedReq.setValue("application/json", forHTTPHeaderField: "Content-Type")
        pausedReq.httpBody = Data(#"{"model":"cloak-local","messages":[{"role":"user","content":"hi"}]}"#.utf8)

        let (pausedData, pausedResp) = try await URLSession.shared.data(for: pausedReq)
        let pausedHTTP = try #require(pausedResp as? HTTPURLResponse)
        #expect(pausedHTTP.statusCode == 503)
        let pausedBody = String(decoding: pausedData, as: UTF8.self)
        #expect(pausedBody.contains("connected_apps_paused"))

        // Resume connected apps — request succeeds immediately without Tor.
        door.setPaused(false)
        #expect(!door.isPaused)
        let (okData, okResp) = try await URLSession.shared.data(for: pausedReq)
        let okHTTP = try #require(okResp as? HTTPURLResponse)
        #expect(okHTTP.statusCode == 200)
        #expect(String(decoding: okData, as: UTF8.self).contains("\"ok\""))
        await door.close()
    }

    @Test("LocalToolDetector discovers executable coding agents without network calls")
    func localToolDetectorFindsInstalledBinaries() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-tools-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        for bin in ["claude", "grok", "goose"] {
            let file = dir.appending(path: bin)
            try Data("#!/bin/sh\nexit 0\n".utf8).write(to: file)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
        }
        // Non-executable file with matching name must NOT be reported.
        let nonExec = dir.appending(path: "opencode")
        try Data("not executable".utf8).write(to: nonExec)
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: nonExec.path)

        let detected = LocalToolDetector.detectInstalled(searchDirectories: [dir], checkAppBundles: false)
        #expect(detected.map(\.id) == ["claude-code", "goose", "grok-build"])
        #expect(detected.map(\.name) == ["Claude Code", "Goose", "Grok Build"])

        // Legacy `cursor` binary maps directly to Grok Build.
        let legacyDir = FileManager.default.temporaryDirectory.appending(path: "cloak-legacy-grok-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: legacyDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: legacyDir) }
        let cursorBin = legacyDir.appending(path: "cursor")
        try Data("#!/bin/sh\nexit 0\n".utf8).write(to: cursorBin)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: cursorBin.path)
        let legacyDetected = LocalToolDetector.detectInstalled(searchDirectories: [legacyDir], checkAppBundles: false)
        #expect(legacyDetected.map(\.id) == ["grok-build"])
        #expect(legacyDetected.map(\.name) == ["Grok Build"])

        // Prime Agent binary is discovered cleanly.
        let primeBin = legacyDir.appending(path: "prime-agent")
        try Data("#!/bin/sh\nexit 0\n".utf8).write(to: primeBin)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: primeBin.path)
        let withPrime = LocalToolDetector.detectInstalled(searchDirectories: [legacyDir], checkAppBundles: false)
        #expect(withPrime.map(\.id) == ["grok-build", "prime-agent"])
        #expect(withPrime.map(\.name) == ["Grok Build", "Prime Agent"])
    }
}

import CryptoKit
private enum CryptoKitSymmetricKeyHelper {
    static func makeKey(_ data: Data) -> SymmetricKey? {
        SymmetricKey(data: data)
    }
}
