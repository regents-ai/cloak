import Foundation

public enum DarkbloomLocalHandoff {
    public struct Input: Equatable, Sendable {
        public let enabled, hasExplicitExternalServer, darkbloomRunning: Bool
        public let darkbloomEndpoint: URL?; public let darkbloomServingModelIDs: [String]; public let requestedModelID: String?
        public let builtInWorkerMemoryGB, darkbloomMemoryGB, totalMacMemoryGB: Double

        public init(
            enabled: Bool, hasExplicitExternalServer: Bool = false, darkbloomRunning: Bool,
            darkbloomEndpoint: URL?, darkbloomServingModelIDs: [String], requestedModelID: String? = nil,
            builtInWorkerMemoryGB: Double = 0, darkbloomMemoryGB: Double = 0, totalMacMemoryGB: Double = 32
        ) {
            self.enabled = enabled; self.hasExplicitExternalServer = hasExplicitExternalServer; self.darkbloomRunning = darkbloomRunning
            self.darkbloomEndpoint = darkbloomEndpoint; self.darkbloomServingModelIDs = darkbloomServingModelIDs; self.requestedModelID = requestedModelID
            self.builtInWorkerMemoryGB = builtInWorkerMemoryGB; self.darkbloomMemoryGB = darkbloomMemoryGB; self.totalMacMemoryGB = totalMacMemoryGB
        }
    }

    public enum Decision: Equatable, Sendable { case routeViaDarkbloom(endpoint: URL, modelID: String), yieldDarkbloomForBuiltIn(reason: String), useBuiltIn }

    public static func decide(_ input: Input) -> Decision {
        guard input.enabled, !input.hasExplicitExternalServer, input.darkbloomRunning else { return .useBuiltIn }
        if let endpoint = input.darkbloomEndpoint, isLoopbackURL(endpoint), let target = pickDarkbloomModel(requested: input.requestedModelID, serving: input.darkbloomServingModelIDs) {
            return .routeViaDarkbloom(endpoint: endpoint, modelID: target)
        }
        if input.builtInWorkerMemoryGB > 0, input.darkbloomMemoryGB > 0, input.darkbloomMemoryGB + input.builtInWorkerMemoryGB > max(8.0, input.totalMacMemoryGB * 0.78) {
            return .yieldDarkbloomForBuiltIn(reason: String(format: "Yielded Darkbloom (%.0f GB) while local worker (%.0f GB) runs on %.0f GB Mac", input.darkbloomMemoryGB, input.builtInWorkerMemoryGB, input.totalMacMemoryGB))
        }
        return .useBuiltIn
    }

    private static func pickDarkbloomModel(requested: String?, serving: [String]) -> String? {
        guard let first = serving.first else { return nil }
        guard let raw = requested?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return first }
        let lower = raw.lowercased()
        if let exact = serving.first(where: { $0.lowercased() == lower }) { return exact }
        if ["claude-", "gpt-", "o1", "o3", "o4", "grok-", "auto", "default", "cloak-local", "darkbloom"].contains(where: { lower.hasPrefix($0) }) { return first }
        let norm: (String) -> String = { $0.lowercased().replacingOccurrences(of: "-", with: "").replacingOccurrences(of: "_", with: "") }
        let req = norm(lower)
        return serving.first { let s = norm($0); return s.contains(req) || req.contains(s) }
    }

    private static func isLoopbackURL(_ url: URL) -> Bool {
        guard url.scheme?.lowercased() == "http", let host = url.host()?.lowercased() else { return false }
        return host == "127.0.0.1" || host == "localhost" || host == "::1" || host == "[::1]"
    }
}
