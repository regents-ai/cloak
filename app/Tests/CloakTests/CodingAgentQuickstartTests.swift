import CloakChat
import CloakDoor
import Foundation
import Testing

@Suite("Coding-Agent Protection Quickstart State & CLI Detection")
struct CodingAgentQuickstartTests {

    @Test("Completion state defaults to false and persists cleanly across UserDefaults reads")
    func completionStatePersistsInUserDefaults() throws {
        let suiteName = "sh.regents.cloak.tests.quickstart.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        #expect(!CodingAgentQuickstart.isCompleted(in: defaults))

        CodingAgentQuickstart.setCompleted(true, in: defaults)
        #expect(CodingAgentQuickstart.isCompleted(in: defaults))
        #expect(defaults.bool(forKey: CodingAgentQuickstart.completedUserDefaultsKey))

        CodingAgentQuickstart.setCompleted(false, in: defaults)
        #expect(!CodingAgentQuickstart.isCompleted(in: defaults))
    }

    @Test("BadgeState animates shimmer only when incomplete and Reduce Motion is off, and settles quietly once completed")
    func badgeStateRespectsCompletionAndReduceMotion() {
        let inviting = CodingAgentQuickstart.BadgeState(completed: false, reduceMotion: false)
        #expect(inviting.showsAccentHalo)
        #expect(inviting.animatesShimmer)
        #expect(inviting.symbolName == "shield.lefthalf.filled")
        #expect(inviting.tooltip.contains("Claude Code"))

        let reducedMotion = CodingAgentQuickstart.BadgeState(completed: false, reduceMotion: true)
        #expect(reducedMotion.showsAccentHalo)
        #expect(!reducedMotion.animatesShimmer)
        #expect(reducedMotion.symbolName == "shield.lefthalf.filled")

        let settled = CodingAgentQuickstart.BadgeState(completed: true, reduceMotion: false)
        #expect(!settled.showsAccentHalo)
        #expect(!settled.animatesShimmer)
        #expect(settled.symbolName == "checkmark.shield")

        let settledReduced = CodingAgentQuickstart.BadgeState(completed: true, reduceMotion: true)
        #expect(!settledReduced.showsAccentHalo)
        #expect(!settledReduced.animatesShimmer)
        #expect(settledReduced.symbolName == "checkmark.shield")
    }

    @Test("Featured CLI detector scans PATH directories for claude, codex, opencode, goose, and grok in order")
    func detectsFeaturedCodingCLIsOnlyWhenExecutable() throws {
        let dir = FileManager.default.temporaryDirectory
            .appending(path: "cloak-quickstart-cli-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        for name in ["claude", "codex", "opencode", "goose", "grok"] {
            let fileURL = dir.appending(path: name)
            try Data("#!/bin/sh\nexit 0\n".utf8).write(to: fileURL)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fileURL.path)
        }
        // Unfeatured tool should not appear in the 5-item featured list.
        let extraURL = dir.appending(path: "aider")
        try Data("#!/bin/sh\nexit 0\n".utf8).write(to: extraURL)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: extraURL.path)

        let detected = CodingAgentQuickstart.detectFeaturedTools(searchDirectories: [dir], checkAppBundles: false)
        #expect(detected.map(\.id) == ["claude-code", "codex", "opencode", "goose", "grok-build"])

        // Non-executable stub must be ignored.
        let nonExecDir = FileManager.default.temporaryDirectory
            .appending(path: "cloak-quickstart-nonexec-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: nonExecDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: nonExecDir) }
        let stubURL = nonExecDir.appending(path: "claude")
        try Data("not executable".utf8).write(to: stubURL)
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: stubURL.path)

        let empty = CodingAgentQuickstart.detectFeaturedTools(searchDirectories: [nonExecDir], checkAppBundles: false)
        #expect(empty.isEmpty)
    }

    @Test("Env snippets and synthetic curl command target the configured localhost port and trigger real secret detection")
    func snippetsAndSyntheticCurlCommandTargetLocalhost() {
        let claudeSnippet = CodingAgentQuickstart.claudeCodeEnvSnippet(port: 8742)
        #expect(claudeSnippet.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:8742"))
        #expect(claudeSnippet.contains("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1"))

        let openAISnippet = CodingAgentQuickstart.openAICompatibleEnvSnippet(port: 8743)
        #expect(openAISnippet.contains("OPENAI_BASE_URL=http://127.0.0.1:8743/v1"))

        let curl = CodingAgentQuickstart.syntheticSecretCurlCommand(port: 8742)
        #expect(curl.contains("http://127.0.0.1:8742/v1/messages"))
        let detectedKinds = PrivacyShield.detectSecrets(in: curl).map(\.kind)
        #expect(detectedKinds.contains("Stripe Live Key"))
        #expect(detectedKinds.contains("AWS Access Key"))
    }

    @Test("Step navigation advances cleanly from step 1 through step 3")
    func stepNavigationOrder() {
        #expect(CodingAgentQuickstart.Step.connect.previous == nil)
        #expect(CodingAgentQuickstart.Step.connect.next == .verifySecret)
        #expect(CodingAgentQuickstart.Step.verifySecret.previous == .connect)
        #expect(CodingAgentQuickstart.Step.verifySecret.next == .inspectOutbound)
        #expect(CodingAgentQuickstart.Step.inspectOutbound.previous == .verifySecret)
        #expect(CodingAgentQuickstart.Step.inspectOutbound.next == nil)
    }
}
