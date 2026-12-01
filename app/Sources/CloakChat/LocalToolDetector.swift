import Foundation

/// Read-only local detector for coding agent CLIs and apps installed on this Mac.
/// Performs only local filesystem checks (zero network calls, zero subprocesses) so
/// onboarding and Connected Apps can recognize tools the user already has.
public struct DetectedCodingTool: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let path: String

    public init(id: String, name: String, path: String) {
        self.id = id
        self.name = name
        self.path = path
    }
}

public enum LocalToolDetector {
    public struct Spec: Sendable {
        public let id: String
        public let name: String
        public let binaries: [String]
        public let appBundles: [String]

        public init(id: String, name: String, binaries: [String], appBundles: [String] = []) {
            self.id = id
            self.name = name
            self.binaries = binaries
            self.appBundles = appBundles
        }
    }

    public static let knownSpecs: [Spec] = [
        Spec(id: "claude-code", name: "Claude Code", binaries: ["claude"]),
        Spec(id: "opencode", name: "OpenCode", binaries: ["opencode"]),
        Spec(id: "goose", name: "Goose", binaries: ["goose"]),
        Spec(
            id: "grok-build",
            name: "Grok Build",
            binaries: ["grok", "grok-build", "cursor"],
            appBundles: ["/Applications/Grok Build.app", "/Applications/Cursor.app"]
        ),
        Spec(id: "codex", name: "Codex", binaries: ["codex"]),
        Spec(id: "prime-agent", name: "Prime Agent", binaries: ["prime-agent"]),
        Spec(id: "fx", name: "fx (Vercel Labs)", binaries: ["fx"]),
        Spec(id: "hermes", name: "Hermes", binaries: ["hermes"]),
        Spec(id: "aider", name: "Aider", binaries: ["aider"]),
        Spec(id: "cline", name: "Cline", binaries: ["cline"]),
        Spec(id: "continue", name: "Continue", binaries: ["cn", "continue"]),
        Spec(id: "zed", name: "Zed", binaries: ["zed"], appBundles: ["/Applications/Zed.app"]),
    ]

    /// Standard macOS CLI binary directories plus the current process PATH.
    public static func defaultSearchDirectories(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> [URL] {
        var seen = Set<String>()
        var dirs: [URL] = []
        let candidates: [URL] = [
            home.appending(path: ".local/bin"),
            home.appending(path: ".npm-global/bin"),
            home.appending(path: ".bun/bin"),
            home.appending(path: ".cargo/bin"),
            URL(filePath: "/opt/homebrew/bin"),
            URL(filePath: "/usr/local/bin"),
        ] + (ProcessInfo.processInfo.environment["PATH"] ?? "")
            .split(separator: ":")
            .map { URL(filePath: String($0)) }

        for url in candidates {
            let standardized = url.standardizedFileURL.path
            if !standardized.isEmpty, seen.insert(standardized).inserted {
                dirs.append(url)
            }
        }
        return dirs
    }

    /// Scans `searchDirectories` (and known `.app` bundles) for installed coding agents.
    public static func detectInstalled(
        specs: [Spec] = knownSpecs,
        searchDirectories: [URL]? = nil,
        checkAppBundles: Bool = true
    ) -> [DetectedCodingTool] {
        let fm = FileManager.default
        let dirs = searchDirectories ?? defaultSearchDirectories()
        var found: [DetectedCodingTool] = []
        for spec in specs {
            if let match = firstMatch(for: spec, in: dirs, checkAppBundles: checkAppBundles, fm: fm) {
                found.append(DetectedCodingTool(id: spec.id, name: spec.name, path: match))
            }
        }
        return found
    }

    private static func firstMatch(
        for spec: Spec,
        in dirs: [URL],
        checkAppBundles: Bool,
        fm: FileManager
    ) -> String? {
        for dir in dirs {
            for bin in spec.binaries {
                let path = dir.appending(path: bin).path
                if fm.isExecutableFile(atPath: path) {
                    return path
                }
            }
        }
        if checkAppBundles {
            for bundle in spec.appBundles {
                if fm.fileExists(atPath: bundle) {
                    return bundle
                }
            }
        }
        return nil
    }
}
