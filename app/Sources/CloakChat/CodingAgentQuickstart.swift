import Foundation

public enum CodingAgentQuickstart {
    public static let completedUserDefaultsKey = "completedCodingAgentQuickstart"
    public static let featuredToolIDs = [
        "claude-code", "claude-desktop", "pi", "omp", "t3-desktop", "codex", "antigravity",
        "opencode", "goose", "grok-build",
    ]

    public static var featuredSpecs: [LocalToolDetector.Spec] {
        let byID = Dictionary(uniqueKeysWithValues: LocalToolDetector.knownSpecs.map { ($0.id, $0) })
        return featuredToolIDs.compactMap { byID[$0] }
    }

    public enum Step: Int, CaseIterable, Identifiable, Sendable {
        case connect = 0, verifySecret = 1, inspectOutbound = 2
        public var id: Int { rawValue }
        public var stepNumber: Int { rawValue + 1 }
        public var shortTitle: String {
            switch self { case .connect: "Connect"; case .verifySecret: "Intercept"; case .inspectOutbound: "Inspect" }
        }
        public var title: String {
            switch self {
            case .connect: "Connect Your Coding Agent"
            case .verifySecret: "Verify Secret Interception"
            case .inspectOutbound: "Inspect What Was Sent Onward"
            }
        }
        public var next: Step? { Step(rawValue: rawValue + 1) }
        public var previous: Step? { Step(rawValue: rawValue - 1) }
    }

    public struct BadgeState: Equatable, Sendable {
        public let completed, reduceMotion: Bool
        public init(completed: Bool, reduceMotion: Bool) { self.completed = completed; self.reduceMotion = reduceMotion }
        public var showsAccentHalo: Bool { !completed }
        public var animatesShimmer: Bool { !completed && !reduceMotion }
        public var symbolName: String { completed ? "checkmark.shield" : "shield.lefthalf.filled" }
        public var tooltip: String {
            completed ? "Coding-Agent Protection Quickstart (completed) — click to review or re-run checks."
                : "Protect Claude Code, Antigravity & ChatGPT (5-min check)"
        }
        public var accessibilityValue: String { completed ? "Completed" : "Quickstart available" }
    }

    public static func isCompleted(in defaults: UserDefaults) -> Bool { defaults.bool(forKey: completedUserDefaultsKey) }
    public static func setCompleted(_ completed: Bool, in defaults: UserDefaults) { defaults.set(completed, forKey: completedUserDefaultsKey) }

    public static func detectFeaturedTools(searchDirectories: [URL]? = nil, checkAppBundles: Bool = true) -> [DetectedCodingTool] {
        LocalToolDetector.detectInstalled(specs: featuredSpecs, searchDirectories: searchDirectories, checkAppBundles: checkAppBundles)
    }

    public static func claudeCodeEnvSnippet(port: UInt16 = 8742, apiKey: String = "<cloak-app-key>") -> String {
        """
        ANTHROPIC_BASE_URL=http://127.0.0.1:\(port) \\
        ANTHROPIC_API_KEY=\(apiKey) \\
        CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \\
        claude
        """
    }

    public static func openAICompatibleEnvSnippet(port: UInt16 = 8742, apiKey: String = "<cloak-app-key>") -> String {
        """
        export OPENAI_BASE_URL=http://127.0.0.1:\(port)/v1
        export OPENAI_API_KEY=\(apiKey)
        """
    }

    public static func syntheticSecretCurlCommand(port: UInt16 = 8742, apiKey: String = "<cloak-app-key>") -> String {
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
