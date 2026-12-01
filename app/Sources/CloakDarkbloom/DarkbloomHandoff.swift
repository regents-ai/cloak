import Foundation

/// Pure, deterministic coexistence planner coordinating **Darkbloom Earn**
/// (`Network + Local` / `Local Only`) with Cloak's local coding-agent traffic
/// (`CloakDoor`) and local workers so hitting Cloak from Claude Code / OpenCode /
/// Goose while Darkbloom is serving achieves sub-second handoff without loading
/// duplicate multi-gigabyte models into unified RAM.
public enum DarkbloomLocalHandoff {
    public struct Input: Equatable, Sendable {
        /// User opt-in preference (default `true`).
        public let enabled: Bool
        /// True when the user explicitly pinned another external local server (e.g. Ollama / LM Studio).
        public let hasExplicitExternalServer: Bool
        /// True when Darkbloom is actively running (`state == .serving` / `isOn`).
        public let darkbloomRunning: Bool
        /// Loopback URL (`http://127.0.0.1:<port>`) exposed by Darkbloom when serving.
        public let darkbloomEndpoint: URL?
        /// Models currently loaded or routable on Darkbloom (`serving == true`).
        public let darkbloomServingModelIDs: [String]
        /// Optional model ID explicitly requested by the coding client (or nil for default).
        public let requestedModelID: String?
        /// Estimated RAM (GB) needed if Cloak were to spin up its own built-in worker.
        public let builtInWorkerMemoryGB: Double
        /// Estimated RAM (GB) currently held by Darkbloom's serving model.
        public let darkbloomMemoryGB: Double
        /// Total Mac unified memory (GB).
        public let totalMacMemoryGB: Double

        public init(
            enabled: Bool,
            hasExplicitExternalServer: Bool = false,
            darkbloomRunning: Bool,
            darkbloomEndpoint: URL?,
            darkbloomServingModelIDs: [String],
            requestedModelID: String? = nil,
            builtInWorkerMemoryGB: Double = 0,
            darkbloomMemoryGB: Double = 0,
            totalMacMemoryGB: Double = 32
        ) {
            self.enabled = enabled
            self.hasExplicitExternalServer = hasExplicitExternalServer
            self.darkbloomRunning = darkbloomRunning
            self.darkbloomEndpoint = darkbloomEndpoint
            self.darkbloomServingModelIDs = darkbloomServingModelIDs
            self.requestedModelID = requestedModelID
            self.builtInWorkerMemoryGB = builtInWorkerMemoryGB
            self.darkbloomMemoryGB = darkbloomMemoryGB
            self.totalMacMemoryGB = totalMacMemoryGB
        }
    }

    public enum Decision: Equatable, Sendable {
        /// Route directly to Darkbloom's `--me-first` loopback endpoint (`127.0.0.1`)
        /// for sub-second handoff with zero duplicate model weights in RAM.
        case routeViaDarkbloom(endpoint: URL, modelID: String)
        /// Temporarily yield Darkbloom's network serving while Cloak runs a heavy
        /// built-in worker that would otherwise exceed safe unified memory headroom,
        /// then auto-resume Darkbloom once the local burst finishes.
        case yieldDarkbloomForBuiltIn(reason: String)
        /// Run Cloak's built-in worker normally alongside Darkbloom (or Darkbloom is off).
        case useBuiltIn
    }

    /// Evaluates the optimal zero-stall handoff strategy for an incoming local request.
    public static func decide(_ input: Input) -> Decision {
        guard input.enabled,
              !input.hasExplicitExternalServer,
              input.darkbloomRunning
        else {
            return .useBuiltIn
        }

        // 1. Sub-second fast path: if Darkbloom exposes a loopback endpoint with a serving model,
        //    route local coding-agent traffic straight to Darkbloom (`--me-first` prioritizes local
        //    traffic ahead of network jobs) whenever no incompatible built-in model was explicitly forced.
        if let endpoint = input.darkbloomEndpoint,
           isLoopbackURL(endpoint),
           let targetModel = pickDarkbloomModel(
               requested: input.requestedModelID,
               serving: input.darkbloomServingModelIDs
           ) {
            return .routeViaDarkbloom(endpoint: endpoint, modelID: targetModel)
        }

        // 2. Memory coexistence guardrail: if Cloak must launch its own built-in worker and
        //    combining both models would exceed 78% of Mac unified RAM, yield Darkbloom cleanly
        //    for the local burst and auto-resume after a short idle grace period.
        let safeCeilingGB = max(8.0, input.totalMacMemoryGB * 0.78)
        let combinedGB = input.darkbloomMemoryGB + input.builtInWorkerMemoryGB
        if input.builtInWorkerMemoryGB > 0, input.darkbloomMemoryGB > 0, combinedGB > safeCeilingGB {
            let reason = String(
                format: "Yielded Darkbloom (%.0f GB) while local worker (%.0f GB) runs on %.0f GB Mac",
                input.darkbloomMemoryGB,
                input.builtInWorkerMemoryGB,
                input.totalMacMemoryGB
            )
            return .yieldDarkbloomForBuiltIn(reason: reason)
        }

        return .useBuiltIn
    }

    /// Matches a client's requested model ID to Darkbloom's active serving models.
    /// Generic Claude/OpenAI aliases (e.g. `claude-sonnet-*`, `gpt-*`, `cloak-local`, `auto`, nil)
    /// cleanly bind to Darkbloom's active serving model for instant handoff.
    private static func pickDarkbloomModel(requested: String?, serving: [String]) -> String? {
        guard let firstServing = serving.first else { return nil }
        guard let raw = requested?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return firstServing
        }
        let lower = raw.lowercased()
        // Exact or case-insensitive match on a serving Darkbloom model.
        if let exact = serving.first(where: { $0.lowercased() == lower }) {
            return exact
        }
        // Generic coding-client aliases route cleanly to Darkbloom's active local model.
        let genericPrefixes = ["claude-", "gpt-", "o1", "o3", "o4", "grok-", "auto", "default", "cloak-local", "darkbloom"]
        if genericPrefixes.contains(where: { lower.hasPrefix($0) }) {
            return firstServing
        }
        // Normalized substring match (e.g. "qwen3.8" matches "qwen/qwen3.8-27b").
        let compactRequested = lower.replacingOccurrences(of: "-", with: "").replacingOccurrences(of: "_", with: "")
        if let fuzzy = serving.first(where: {
            let compactServing = $0.lowercased().replacingOccurrences(of: "-", with: "").replacingOccurrences(of: "_", with: "")
            return compactServing.contains(compactRequested) || compactRequested.contains(compactServing)
        }) {
            return fuzzy
        }
        return nil
    }

    private static func isLoopbackURL(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), scheme == "http" else { return false }
        guard let host = url.host()?.lowercased() else { return false }
        return host == "127.0.0.1" || host == "localhost" || host == "::1" || host == "[::1]"
    }
}
