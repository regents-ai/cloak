import Foundation

/// Pure, testable logic for Cloak's non-blocking 3-step Coding-Agent Protection
/// Quickstart: persists completion state, scans `PATH` and standard macOS binary
/// folders for supported coding CLIs (`claude`, `codex`, `opencode`, `goose`,
/// `grok`), computes shimmer/reduce-motion button presentation, and builds safe
/// copyable shell snippets targeting `CloakDoor` (`127.0.0.1`).
public enum CodingAgentQuickstart {
    /// Persisted `UserDefaults` key shared with `AppSettings.Key.completedCodingAgentQuickstart`.
    public static let completedUserDefaultsKey = "completedCodingAgentQuickstart"

    /// Core coding-agent CLI tool IDs featured in Step 1 of the quickstart.
    public static let featuredToolIDs: [String] = [
        "claude-code",
        "codex",
        "opencode",
        "goose",
        "grok-build",
    ]

    /// Ordered `LocalToolDetector.Spec` list matching `featuredToolIDs`.
    public static var featuredSpecs: [LocalToolDetector.Spec] {
        let byID = Dictionary(uniqueKeysWithValues: LocalToolDetector.knownSpecs.map { ($0.id, $0) })
        return featuredToolIDs.compactMap { byID[$0] }
    }

    /// The three sequential steps inside `CodingAgentQuickstartSheet`.
    public enum Step: Int, CaseIterable, Identifiable, Sendable {
        case connect = 0
        case verifySecret = 1
        case inspectOutbound = 2

        public var id: Int { rawValue }

        public var stepNumber: Int { rawValue + 1 }

        public var shortTitle: String {
            switch self {
            case .connect: "Connect"
            case .verifySecret: "Intercept"
            case .inspectOutbound: "Inspect"
            }
        }

        public var title: String {
            switch self {
            case .connect: "Connect Your Coding Agent"
            case .verifySecret: "Verify Secret Interception"
            case .inspectOutbound: "Inspect What Was Sent Onward"
            }
        }

        public var next: Step? {
            Step(rawValue: rawValue + 1)
        }

        public var previous: Step? {
            Step(rawValue: rawValue - 1)
        }
    }

    /// Deterministic visual presentation state for the Chat-bar quickstart icon.
    public struct BadgeState: Equatable, Sendable {
        public let completed: Bool
        public let reduceMotion: Bool

        public init(completed: Bool, reduceMotion: Bool) {
            self.completed = completed
            self.reduceMotion = reduceMotion
        }

        /// True while the user has not yet completed the quickstart (renders accent halo).
        public var showsAccentHalo: Bool { !completed }

        /// True only when incomplete AND macOS Reduce Motion is off.
        public var animatesShimmer: Bool { !completed && !reduceMotion }

        /// SF Symbol name for the Chat-bar icon.
        public var symbolName: String {
            completed ? "checkmark.shield" : "shield.lefthalf.filled"
        }

        /// Tooltip shown on hover over the Chat-bar button.
        public var tooltip: String {
            if completed {
                return "Coding-Agent Protection Quickstart (completed) — click to review or re-run checks."
            }
            return "Protect Claude Code & Codex (5-min check)"
        }

        /// Accessibility value announced alongside the button label.
        public var accessibilityValue: String {
            completed ? "Completed" : "Quickstart available"
        }
    }

    public static func isCompleted(in defaults: UserDefaults) -> Bool {
        defaults.bool(forKey: completedUserDefaultsKey)
    }

    public static func setCompleted(_ completed: Bool, in defaults: UserDefaults) {
        defaults.set(completed, forKey: completedUserDefaultsKey)
    }

    /// Scans `PATH` and standard macOS binary directories for the 5 featured coding CLIs.
    public static func detectFeaturedTools(
        searchDirectories: [URL]? = nil,
        checkAppBundles: Bool = true
    ) -> [DetectedCodingTool] {
        LocalToolDetector.detectInstalled(
            specs: featuredSpecs,
            searchDirectories: searchDirectories,
            checkAppBundles: checkAppBundles
        )
    }

    /// Ready-to-paste environment snippet for Claude Code (Anthropic Messages API).
    public static func claudeCodeEnvSnippet(
        port: UInt16 = 8742,
        apiKey: String = "<cloak-app-key>"
    ) -> String {
        """
        ANTHROPIC_BASE_URL=http://127.0.0.1:\(port) \\
        ANTHROPIC_API_KEY=\(apiKey) \\
        CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \\
        claude
        """
    }

    /// Ready-to-paste environment snippet for OpenAI-compatible CLIs (Codex, OpenCode, Goose, Grok Build).
    public static func openAICompatibleEnvSnippet(
        port: UInt16 = 8742,
        apiKey: String = "<cloak-app-key>"
    ) -> String {
        """
        export OPENAI_BASE_URL=http://127.0.0.1:\(port)/v1
        export OPENAI_API_KEY=\(apiKey)
        """
    }

    /// Safe synthetic secret-interception `curl` command hitting `CloakDoor`'s Anthropic `/v1/messages`
    /// endpoint so users can watch Cloak hard-block credentials locally (`0 bytes sent`).
    public static func syntheticSecretCurlCommand(
        port: UInt16 = 8742,
        apiKey: String = "<cloak-app-key>"
    ) -> String {
        // Dynamically assembled synthetic canaries so source never contains real-looking tokens.
        let syntheticStripe = "sk_live_" + "CloakDemoSyntheticKey00001"
        let syntheticAWS = "AKIA" + "IOSFODNN7EXAMPLE"
        return """
        curl -i http://127.0.0.1:\(port)/v1/messages \\
          -H "x-api-key: \(apiKey)" \\
          -H "anthropic-version: 2023-06-01" \\
          -H "content-type: application/json" \\
          -d '{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"demo_1","content":"STRIPE_KEY=\(syntheticStripe)\\nAWS_ACCESS_KEY_ID=\(syntheticAWS)"},{"type":"text","text":"Debug checkout."}]}]}'
        """
    }
}
