import CloakFFI
import Foundation

public struct DetectedCodingTool: Identifiable, Equatable, Hashable, Sendable, Decodable {
    public let id, name, path: String
    public init(id: String, name: String, path: String) { self.id = id; self.name = name; self.path = path }
}

public enum LocalToolDetector {
    public struct Spec: Sendable, Equatable {
        public let id, name: String
        public let binaries, appBundles, configDirs: [String]
        public init(id: String, name: String, binaries: [String], appBundles: [String] = [], configDirs: [String] = []) {
            self.id = id; self.name = name; self.binaries = binaries; self.appBundles = appBundles; self.configDirs = configDirs
        }
    }

    public static let knownSpecs: [Spec] = [
        Spec(id: "claude-code", name: "Claude Code", binaries: ["claude"]),
        Spec(
            id: "claude-desktop",
            name: "Claude Desktop",
            binaries: [],
            appBundles: ["/Applications/Claude.app"],
            configDirs: ["Library/Application Support/Claude"]
        ),
        Spec(
            id: "antigravity",
            name: "Antigravity",
            binaries: ["agy", "antigravity"],
            appBundles: ["/Applications/Antigravity.app", "/Applications/Antigravity IDE.app"],
            configDirs: [".gemini/antigravity"]
        ),
        Spec(id: "opencode", name: "OpenCode", binaries: ["opencode"]),
        Spec(id: "goose", name: "Goose", binaries: ["goose"]),
        Spec(
            id: "grok-build",
            name: "Grok Build",
            binaries: ["grok", "grok-build", "cursor"],
            appBundles: ["/Applications/Grok Build.app", "/Applications/Cursor.app"]
        ),
        Spec(
            id: "codex",
            name: "ChatGPT",
            binaries: ["codex"],
            appBundles: ["/Applications/ChatGPT.app", "/Applications/Codex.app"],
            configDirs: [".codex"]
        ),
        Spec(id: "pi", name: "Pi", binaries: ["pi"], configDirs: [".pi/agent"]),
        Spec(id: "omp", name: "Oh My Pi", binaries: ["omp"], configDirs: [".omp/agent"]),
        Spec(
            id: "t3-desktop",
            name: "T3 Desktop",
            binaries: ["t3", "t3code"],
            appBundles: ["/Applications/T3 Code.app", "/Applications/T3 Desktop.app"],
            configDirs: [".t3", "Library/Application Support/T3 Code"]
        ),
        Spec(id: "prime-agent", name: "Prime Agent", binaries: ["prime-agent"]),
        Spec(id: "fx", name: "fx (Vercel Labs)", binaries: ["fx"]),
        Spec(
            id: "hermes",
            name: "Hermes",
            binaries: ["hermes", "hermes-light"],
            appBundles: [
                "/Applications/Hermes.app",
                "/Applications/Hermes Agent.app",
                "/Applications/Hermes Light.app",
            ],
            configDirs: [".hermes"]
        ),
        Spec(id: "aider", name: "Aider", binaries: ["aider"]),
        Spec(id: "cline", name: "Cline", binaries: ["cline"]),
        Spec(id: "continue", name: "Continue", binaries: ["cn", "continue"]),
        Spec(id: "zed", name: "Zed", binaries: ["zed"], appBundles: ["/Applications/Zed.app"]),
    ]

    public static func defaultSearchDirectories(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> [URL] {
        var seen = Set<String>()
        let nvmBins = ((try? FileManager.default.contentsOfDirectory(at: home.appending(path: ".nvm/versions/node"), includingPropertiesForKeys: nil, options: [.skipsHiddenFiles])) ?? [])
            .map { $0.appending(path: "bin") }.sorted { $0.path > $1.path }
        let candidates = [home.appending(path: ".hermes/bin"), home.appending(path: ".local/bin"), home.appending(path: ".npm-global/bin"), home.appending(path: ".bun/bin"), home.appending(path: ".cargo/bin"), home.appending(path: ".gemini/antigravity/bin")]
            + nvmBins + [URL(filePath: "/opt/homebrew/bin"), URL(filePath: "/usr/local/bin")]
            + (ProcessInfo.processInfo.environment["PATH"] ?? "").split(separator: ":").map { URL(filePath: String($0)) }
        return candidates.filter { let p = $0.standardizedFileURL.path; return !p.isEmpty && seen.insert(p).inserted }
    }

    private struct DetectReq: Encodable { let home, baseUrl, openaiBaseUrl: String; let searchDirs: [String]?; let checkAppBundles: Bool }

    public static func detectInstalled(
        specs: [Spec] = knownSpecs, searchDirectories: [URL]? = nil, checkAppBundles: Bool = true,
        home: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> [DetectedCodingTool] {
        if specs == knownSpecs,
           let res: [DetectedCodingTool] = try? CloakFFI.invoke("agents.detect_installed", params: DetectReq(
               home: home.path, baseUrl: "", openaiBaseUrl: "", searchDirs: searchDirectories?.map(\.path), checkAppBundles: checkAppBundles)) {
            return res
        }
        let fm = FileManager.default, dirs = searchDirectories ?? defaultSearchDirectories(home: home)
        return specs.compactMap { spec in
            if let bin = dirs.lazy.flatMap({ d in spec.binaries.map { d.appending(path: $0).path } }).first(where: { fm.isExecutableFile(atPath: $0) }) {
                return DetectedCodingTool(id: spec.id, name: spec.name, path: bin)
            }
            guard checkAppBundles else { return nil }
            if let b = spec.appBundles.first(where: { fm.fileExists(atPath: $0) }) { return DetectedCodingTool(id: spec.id, name: spec.name, path: b) }
            if let c = spec.configDirs.map({ home.appending(path: $0).path }).first(where: { var d: ObjCBool = false; return fm.fileExists(atPath: $0, isDirectory: &d) && d.boolValue }) {
                return DetectedCodingTool(id: spec.id, name: spec.name, path: c)
            }
            return nil
        }
    }
}
