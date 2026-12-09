import CryptoKit
import Foundation
import Observation
import Security

public struct SGLNodeFailure: Error, Equatable, Sendable {
    public var words: String; public var detail: String?
    public init(_ words: String, detail: String? = nil) { self.words = words; self.detail = detail }
    public var message: String { detail ?? words }
}

public struct SGLNodeConfig: Codable, Equatable, Sendable {
    public var nodeId: String; public var authToken: String; public var walletAddress: String
    public var teeType: String; public var orchestratorUrl: String; public var keypairPath: String
    public init(nodeId: String, authToken: String, walletAddress: String, teeType: String = "apple_se", orchestratorUrl: String = SGLNode.orchestratorURL.absoluteString, keypairPath: String = "") {
        self.nodeId = nodeId; self.authToken = authToken; self.walletAddress = walletAddress; self.teeType = teeType; self.orchestratorUrl = orchestratorUrl; self.keypairPath = keypairPath
    }
    public var shortWallet: String { walletAddress.count > 12 ? "\(walletAddress.prefix(6))…\(walletAddress.suffix(4))" : walletAddress }
}

public struct SGLDeviceSession: Decodable, Equatable, Sendable {
    public var deviceCode: String; public var userCode: String; public var verifyUrl: String; public var interval: UInt64?; public var expiresIn: UInt64?
}
public struct SGLDevicePoll: Decodable, Equatable, Sendable {
    public var status: String; public var registrationCode: String?; public var walletAddress: String?
}
public struct SGLNodeStatus: Decodable, Equatable, Sendable {
    public var status: String?; public var attestationVerified: Bool?; public var reputationScore: Double?
    public var jobsCompleted: UInt64?; public var totalJobsCompleted: UInt64?; public var jobsFailed: UInt64?; public var totalJobsFailed: UInt64?
    public var resolvedJobsCompleted: UInt64 { jobsCompleted ?? totalJobsCompleted ?? 0 }
    public var resolvedJobsFailed: UInt64 { jobsFailed ?? totalJobsFailed ?? 0 }
}
public struct SGLGridModel: Decodable, Identifiable, Equatable, Sendable {
    public var model: String; public var nodeCount: Int?; public var priceInputPerM: Double?; public var priceOutputPerM: Double?; public var category: String?
    public var id: String { model }
    public init(model: String, nodeCount: Int? = nil, priceInputPerM: Double? = nil, priceOutputPerM: Double? = nil, category: String? = nil) {
        self.model = model; self.nodeCount = nodeCount; self.priceInputPerM = priceInputPerM; self.priceOutputPerM = priceOutputPerM; self.category = category
    }
    public var isGGUFChat: Bool {
        let l = model.lowercased()
        return category == nil && !["whisper", "embedding", "kokoro", "flux", "wan2", "xmesh"].contains { l.contains($0) }
    }
}
public struct SGLBinaryInfo: Equatable, Sendable {
    public var url: URL; public var version: String; public var sha256: String; public var allowlisted: Bool
    public init(url: URL, version: String, sha256: String, allowlisted: Bool) { self.url = url; self.version = version; self.sha256 = sha256; self.allowlisted = allowlisted }
}

public enum SGLNode {
    public static let orchestratorURL = URL(string: "https://grid.x402compute.cc")!
    public static let stakingURL = URL(string: "https://staking.x402layer.cc")!
    public static let repoURL = URL(string: "https://github.com/Singularity-Layer/sgl-network-node")!
    public static let latestReleaseAPI = URL(string: "https://api.github.com/repos/Singularity-Layer/sgl-network-node/releases/latest")!
    public static let codeSigningRequirement = #"anchor apple generic and identifier "cc.x402compute.node.sgl" and certificate leaf[subject.OU] = "YQ5K7S5VPQ""#
    public static let fallbackModels: [SGLGridModel] = [
        .init(model: "llama-3.2-3b", priceInputPerM: 0.005, priceOutputPerM: 0.005),
        .init(model: "qwen-2.5-32b", priceInputPerM: 0.01, priceOutputPerM: 0.02),
        .init(model: "singularity-layer/Singularity-MARC-0.8B", priceInputPerM: 0.01, priceOutputPerM: 0.02),
    ]
    public static let allowedDownloadHosts: Set<String> = ["api.github.com", "github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"]
    private static let gridHosts: Set<String> = ["grid.x402compute.cc"]
    public static var systemFits: Bool {
        #if arch(arm64)
        true
        #else
        false
        #endif
    }

    public static func binaryURL(in root: URL) -> URL { root.appending(path: "bin/sgl") }
    public static func configDir(in root: URL) -> URL { root.appending(path: "config") }
    public static func sandboxProfileURL(in root: URL) -> URL { root.appending(path: "cloak-sgl.sb") }

    /// Forces `SGL_HEARTBEAT_TELEMETRY=0` and strips unrelated host env vars.
    public static func processEnvironment(base: [String: String] = ProcessInfo.processInfo.environment) -> [String: String] {
        var env: [String: String] = ["PATH": "/usr/bin:/bin", "SGL_HEARTBEAT_TELEMETRY": "0", "RUST_LOG": "sgl_node=info"]
        for k in ["HOME", "USER", "TMPDIR"] { if let v = base[k], !v.isEmpty { env[k] = v } }
        return env
    }

    public static func startArguments(configDir: URL, modelPath: String, modelName: String, resourcePercent: Int, contextSize: Int) -> [String] {
        ["--config-dir", configDir.path, "--orchestrator-url", orchestratorURL.absoluteString, "start", "--model-path", modelPath, "--model-name", modelName,
         "--resource-percent", String(max(10, min(100, resourcePercent))), "--context-size", String(max(512, min(131_072, contextSize)))]
    }

    private static func sbEscape(_ p: String) -> String { p.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") }
    private static func canonicalPath(_ path: String) -> String {
        if let rp = realpath(path, nil) { defer { free(rp) }; return String(cString: rp) }
        var url = URL(filePath: path), tail: [String] = []
        while url.path != "/" {
            tail.append(url.lastPathComponent); url.deleteLastPathComponent()
            if let rp = realpath(url.path, nil) { defer { free(rp) }; return ([String(cString: rp)] + tail.reversed()).joined(separator: "/") }
        }
        return path
    }

    /// Seatbelt profile denying Cloak vaults/chats/RAG + host secrets while allowing only `sglRoot` (RW) and optional GGUF (RO).
    public static func seatbeltProfile(home: URL, supportRoot: URL, sglRoot: URL, modelPath: String?) -> String {
        let h = canonicalPath(home.path), sup = canonicalPath(supportRoot.path), sgl = canonicalPath(sglRoot.path)
        let denySubpaths = [
            sup, "\(h)/Library/Application Support/Regents Cloak", "\(h)/Library/Application Support/Cloak", "\(h)/Library/Application Support/Cloak Dev",
            "\(h)/Library/Group Containers/group.sh.regents.cloak", "\(h)/Library/Group Containers/group.sh.regents.cloak.dev", "\(h)/.cloak",
            "\(h)/.ssh", "\(h)/.gnupg", "\(h)/.aws", "\(h)/.config/solana", "\(h)/.config/gcloud", "\(h)/Library/Keychains", "\(h)/Library/Cookies",
            "\(h)/Library/Application Support/Google/Chrome", "\(h)/Library/Application Support/Firefox", "\(h)/Library/Application Support/BraveSoftware",
            "\(h)/Library/Application Support/Exodus", "\(h)/Library/Application Support/Electrum", "\(h)/Documents", "\(h)/Desktop", "\(h)/Downloads",
        ]
        let deny = denySubpaths.map { "    (subpath \"\(sbEscape($0))\")" }.joined(separator: "\n")
        let modelRule = modelPath.flatMap { $0.isEmpty ? nil : "\n(allow file-read*\n    (literal \"\(sbEscape(canonicalPath($0)))\"))" } ?? ""
        return "(version 1)\n(allow default)\n(deny file-read* file-write*\n\(deny)\n    (literal \"\(sbEscape("\(h)/.zsh_history"))\")\n    (literal \"\(sbEscape("\(h)/.bash_history"))\"))\n(allow file-read* file-write*\n    (subpath \"\(sbEscape(sgl))\"))\(modelRule)\n"
    }

    public static func sha256File(_ url: URL) throws -> String {
        let h = try FileHandle(forReadingFrom: url); defer { try? h.close() }
        var hasher = SHA256()
        while let chunk = try h.read(upToCount: 1 << 20), !chunk.isEmpty { hasher.update(data: chunk) }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }

    public static func verifyCodeSignature(_ binary: URL) throws(SGLNodeFailure) {
        var st = stat()
        guard lstat(binary.path, &st) == 0, st.st_mode & S_IFMT == S_IFREG, st.st_mode & 0o022 == 0 else {
            throw SGLNodeFailure("Unsafe binary", detail: "sgl binary must be a regular, non-group/world-writable file.")
        }
        var code: SecStaticCode?, req: SecRequirement?, err: Unmanaged<CFError>?
        let flags = SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckAllArchitectures | kSecCSCheckNestedCode)
        guard SecStaticCodeCreateWithPath(binary as CFURL, [], &code) == errSecSuccess, let code,
              SecRequirementCreateWithString(codeSigningRequirement as CFString, [], &req) == errSecSuccess, let req,
              SecStaticCodeCheckValidityWithErrors(code, flags, req, &err) == errSecSuccess else {
            throw SGLNodeFailure("Signature check failed", detail: err.map { $0.takeRetainedValue().localizedDescription } ?? "Not signed by Singularity Layer (YQ5K7S5VPQ).")
        }
    }

    public static func verifyBinary(_ binary: URL, allowedHashes: Set<String>?, checkSignature: (URL) throws(SGLNodeFailure) -> Void = verifyCodeSignature) throws(SGLNodeFailure) -> String {
        try checkSignature(binary)
        guard let digest = try? sha256File(binary) else { throw SGLNodeFailure("Hash failed", detail: "Could not hash sgl binary.") }
        if let allowedHashes, !allowedHashes.contains(digest) { throw SGLNodeFailure("Update required", detail: "Binary sha256 \(digest.prefix(12))… is not on grid.x402compute.cc's allowlist.") }
        return digest
    }

    public static func parseSha256Text(_ text: String) -> String? {
        guard let hex = text.split(whereSeparator: \.isWhitespace).first?.lowercased(), hex.count == 64, hex.allSatisfy(\.isHexDigit) else { return nil }; return hex
    }

    public static func isAllowedHTTPS(_ url: URL, hosts: Set<String>) -> Bool {
        url.scheme?.lowercased() == "https" && url.user == nil && url.password == nil && url.host().map { hosts.contains($0.lowercased()) } == true
    }

    private final class PinnedRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        let hosts: Set<String>; init(hosts: Set<String>) { self.hosts = hosts }
        func urlSession(_ s: URLSession, task: URLSessionTask, willPerformHTTPRedirection r: HTTPURLResponse, newRequest: URLRequest) async -> URLRequest? {
            newRequest.url.flatMap { SGLNode.isAllowedHTTPS($0, hosts: hosts) ? newRequest : nil }
        }
    }

    private static func makeSession(hosts: Set<String>, timeout: TimeInterval = 25) -> URLSession {
        let cfg = URLSessionConfiguration.ephemeral; cfg.urlCache = nil; cfg.requestCachePolicy = .reloadIgnoringLocalCacheData
        cfg.httpCookieStorage = nil; cfg.httpShouldSetCookies = false; cfg.timeoutIntervalForRequest = timeout
        return URLSession(configuration: cfg, delegate: PinnedRedirectDelegate(hosts: hosts), delegateQueue: nil)
    }

    private static func encodePathSeg(_ s: String) -> String? { s.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed.subtracting(CharacterSet(charactersIn: "/?#"))) }

    private static func gridRequest<T: Decodable>(_ path: String, method: String = "GET", auth: String? = nil, body: Data? = nil, timeout: TimeInterval = 20) async throws(SGLNodeFailure) -> T {
        let s = makeSession(hosts: gridHosts, timeout: timeout); defer { s.finishTasksAndInvalidate() }
        guard let url = URL(string: "\(orchestratorURL.absoluteString)/\(path)") else { throw SGLNodeFailure("Invalid grid URL") }
        var req = URLRequest(url: url); req.httpMethod = method
        if let auth { req.setValue(auth, forHTTPHeaderField: "X-Node-Auth") }
        if let body { req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = body }
        guard let (data, resp) = try? await s.data(for: req), let code = (resp as? HTTPURLResponse)?.statusCode, (200..<300).contains(code),
              let decoded = try? JSONDecoder.darkbloom.decode(T.self, from: data) else { throw SGLNodeFailure("Grid request failed", detail: "Could not read /\(path) from grid.x402compute.cc.") }
        return decoded
    }

    @concurrent public static func fetchAllowedHashes() async throws(SGLNodeFailure) -> Set<String> {
        struct Wire: Decodable { let hashes: [String] }; let wire: Wire = try await gridRequest("grid/allowed-binaries")
        guard !wire.hashes.isEmpty else { throw SGLNodeFailure("Grid unreachable") }; return Set(wire.hashes.map { $0.lowercased() })
    }
    @concurrent public static func fetchGridModels() async -> [SGLGridModel] {
        guard let list: [SGLGridModel] = try? await gridRequest("grid/models", timeout: 12) else { return fallbackModels }
        let chat = list.filter(\.isGGUFChat); return chat.isEmpty ? fallbackModels : chat
    }
    @concurrent public static func startDeviceLogin() async throws(SGLNodeFailure) -> SGLDeviceSession {
        let s: SGLDeviceSession = try await gridRequest("grid/auth/device/start", method: "POST", body: Data("{}".utf8))
        guard URL(string: s.verifyUrl)?.scheme?.lowercased() == "https" else { throw SGLNodeFailure("Invalid login URL") }; return s
    }
    @concurrent public static func pollDeviceLogin(deviceCode: String) async throws(SGLNodeFailure) -> SGLDevicePoll {
        try await gridRequest("grid/auth/device/poll", method: "POST", body: try? JSONSerialization.data(withJSONObject: ["device_code": deviceCode]))
    }
    @concurrent public static func fetchNodeStatus(config: SGLNodeConfig) async throws(SGLNodeFailure) -> SGLNodeStatus {
        guard let seg = encodePathSeg(config.nodeId) else { throw SGLNodeFailure("Invalid node ID") }; return try await gridRequest("grid/nodes/\(seg)", auth: config.authToken, timeout: 12)
    }
    @concurrent public static func setOffGrid(config: SGLNodeConfig, offGrid: Bool) async -> Bool {
        let s = makeSession(hosts: gridHosts, timeout: 3); defer { s.finishTasksAndInvalidate() }
        guard let seg = encodePathSeg(config.nodeId), let url = URL(string: "\(orchestratorURL.absoluteString)/grid/nodes/\(seg)/status") else { return false }
        var req = URLRequest(url: url); req.httpMethod = "POST"; req.setValue(config.authToken, forHTTPHeaderField: "X-Node-Auth")
        req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = Data("{\"off_grid\":\(offGrid ? "true" : "false")}".utf8)
        guard let (_, resp) = try? await s.data(for: req), let code = (resp as? HTTPURLResponse)?.statusCode else { return false }; return (200..<300).contains(code)
    }

    @concurrent public static func installLatest(into root: URL) async throws(SGLNodeFailure) -> SGLBinaryInfo {
        struct Asset: Decodable { let name: String; let browserDownloadUrl: URL }; struct Release: Decodable { let tagName: String; let assets: [Asset] }
        let gh = makeSession(hosts: allowedDownloadHosts, timeout: 120); defer { gh.finishTasksAndInvalidate() }
        var relReq = URLRequest(url: latestReleaseAPI); relReq.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept"); relReq.setValue("RegentsCloak", forHTTPHeaderField: "User-Agent")
        guard let (relData, relResp) = try? await gh.data(for: relReq), (relResp as? HTTPURLResponse)?.statusCode == 200,
              let rel = try? JSONDecoder.darkbloom.decode(Release.self, from: relData),
              let binAsset = rel.assets.first(where: { $0.name == "sgl-darwin-arm64" }), let sumAsset = rel.assets.first(where: { $0.name == "sgl-darwin-arm64.sha256" }),
              isAllowedHTTPS(binAsset.browserDownloadUrl, hosts: allowedDownloadHosts), isAllowedHTTPS(sumAsset.browserDownloadUrl, hosts: allowedDownloadHosts) else {
            throw SGLNodeFailure("Release lookup failed", detail: "Could not locate sgl-darwin-arm64 on GitHub Releases.")
        }
        let allowed = try await fetchAllowedHashes()
        guard let (sumData, sumResp) = try? await gh.data(from: sumAsset.browserDownloadUrl), (sumResp as? HTTPURLResponse)?.statusCode == 200,
              let expected = parseSha256Text(String(decoding: sumData, as: UTF8.self)) else { throw SGLNodeFailure("Checksum failed") }
        guard allowed.contains(expected) else { throw SGLNodeFailure("Release not allowlisted", detail: "\(rel.tagName) is not yet on grid.x402compute.cc's allowlist.") }
        guard let (binData, binResp) = try? await gh.data(from: binAsset.browserDownloadUrl), (binResp as? HTTPURLResponse)?.statusCode == 200,
              binData.count > 1_000_000, binData.count <= 128 * 1024 * 1024 else { throw SGLNodeFailure("Download failed", detail: "Could not download sgl-darwin-arm64 (\(rel.tagName)).") }
        let fm = FileManager.default, binDir = root.appending(path: "bin"), dst = binaryURL(in: root), tmp = binDir.appending(path: ".sgl-\(UUID().uuidString).tmp")
        var installed = false; defer { if !installed { try? fm.removeItem(at: tmp) } }
        do { try fm.createDirectory(at: binDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700]); try binData.write(to: tmp, options: .atomic); try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: tmp.path) }
        catch { throw SGLNodeFailure("Install failed", detail: error.localizedDescription) }
        let actual = try verifyBinary(tmp, allowedHashes: allowed)
        guard actual == expected else { throw SGLNodeFailure("Checksum mismatch", detail: "Downloaded binary did not match \(rel.tagName) checksum.") }
        guard rename(tmp.path, dst.path) == 0 else { throw SGLNodeFailure("Install failed", detail: "Atomic rename failed (errno \(errno)).") }
        installed = true; return SGLBinaryInfo(url: dst, version: rel.tagName, sha256: actual, allowlisted: true)
    }

    public static func loadConfig(in configDir: URL) -> SGLNodeConfig? {
        let file = configDir.appending(path: "node.json"); var st = stat()
        guard lstat(file.path, &st) == 0, st.st_mode & S_IFMT == S_IFREG, st.st_mode & 0o022 == 0, st.st_size <= 65_536, let data = try? Data(contentsOf: file) else { return nil }
        return try? JSONDecoder.darkbloom.decode(SGLNodeConfig.self, from: data)
    }
    public static func hardenConfigPermissions(in configDir: URL) {
        let fm = FileManager.default; try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: configDir.path)
        for name in ["node.json", "keypair.json", "e2e_mlkem768.json", "se_identity.key"] {
            let p = configDir.appending(path: name).path; if fm.fileExists(atPath: p) { try? fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: p) }
        }
    }
    public static func discoverLocalGGUFs(roots: [URL]) -> [URL] {
        let fm = FileManager.default; var found: [URL] = []
        for root in roots where fm.fileExists(atPath: root.path) {
            guard let it = fm.enumerator(at: root, includingPropertiesForKeys: [.fileSizeKey], options: [.skipsHiddenFiles, .skipsPackageDescendants]) else { continue }
            for case let url as URL in it where url.pathExtension.lowercased() == "gguf" {
                if ((try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0) >= 100_000_000 { found.append(url); if found.count >= 12 { return found } }
            }
        }
        return found
    }
    @concurrent public static func runCLI(_ binary: URL, arguments: [String], sandboxProfile: URL? = nil) async throws(SGLNodeFailure) -> String {
        var lines: [String] = [], total = 0
        let exe = sandboxProfile != nil ? URL(filePath: "/usr/bin/sandbox-exec") : binary
        let args = sandboxProfile.map { ["-f", $0.path, binary.path] + arguments } ?? arguments
        do { for try await line in Darkbloom.lines(exe, args, environment: processEnvironment()) where total < 32_768 { lines.append(DarkbloomReasons.clean(line)); total += line.utf8.count + 1 }; return lines.joined(separator: "\n") }
        catch { throw SGLNodeFailure("sgl command failed", detail: lines.last ?? error.localizedDescription) }
    }
}

@MainActor @Observable
public final class SGLNodeMode {
    public enum State: Equatable, Sendable { case unsupported, notInstalled, installing, notLinked, linking(userCode: String, verifyURL: URL), ready, starting, serving, stopping, failed(String) }
    public struct Parts: Sendable {
        public var systemFits: @Sendable () -> Bool; public var allowsNetworkServing: @MainActor @Sendable () -> Bool
        public var onWillStart: @MainActor @Sendable () -> Void; public var openURL: @MainActor @Sendable (URL) -> Void
        public var qosPolicy: @MainActor @Sendable () -> ServingQoSPolicy; public var hostCondition: @MainActor @Sendable () -> ServingHostCondition
        public var fetchAllowedHashes: @Sendable () async throws -> Set<String> = { try await SGLNode.fetchAllowedHashes() }
        public var fetchGridModels: @Sendable () async -> [SGLGridModel] = { await SGLNode.fetchGridModels() }
        public var installLatest: @Sendable (URL) async throws -> SGLBinaryInfo = { try await SGLNode.installLatest(into: $0) }
        public var verifyBinary: @Sendable (URL, Set<String>?) throws -> String = { try SGLNode.verifyBinary($0, allowedHashes: $1) }
        public var startDeviceLogin: @Sendable () async throws -> SGLDeviceSession = { try await SGLNode.startDeviceLogin() }
        public var pollDeviceLogin: @Sendable (String) async throws -> SGLDevicePoll = { try await SGLNode.pollDeviceLogin(deviceCode: $0) }
        public var fetchNodeStatus: @Sendable (SGLNodeConfig) async throws -> SGLNodeStatus = { try await SGLNode.fetchNodeStatus(config: $0) }
        public var setOffGrid: @Sendable (SGLNodeConfig, Bool) async -> Bool = { await SGLNode.setOffGrid(config: $0, offGrid: $1) }
        public var runCLI: @Sendable (URL, [String], URL?) async throws -> String = { try await SGLNode.runCLI($0, arguments: $1, sandboxProfile: $2) }
        public init(systemFits: @escaping @Sendable () -> Bool = { SGLNode.systemFits }, allowsNetworkServing: @escaping @MainActor @Sendable () -> Bool = { true },
                    onWillStart: @escaping @MainActor @Sendable () -> Void = {}, openURL: @escaping @MainActor @Sendable (URL) -> Void = { _ in },
                    qosPolicy: @escaping @MainActor @Sendable () -> ServingQoSPolicy = { .default }, hostCondition: @escaping @MainActor @Sendable () -> ServingHostCondition = { ServingHostCondition(onBattery: false, thermal: .nominal, hour: 12) }) {
            self.systemFits = systemFits; self.allowsNetworkServing = allowsNetworkServing; self.onWillStart = onWillStart; self.openURL = openURL; self.qosPolicy = qosPolicy; self.hostCondition = hostCondition
        }
    }

    public let root: URL; public let supportRoot: URL; private let parts: Parts; private let defaults: UserDefaults
    public private(set) var state: State = .notInstalled
    public private(set) var binaryInfo: SGLBinaryInfo?
    public private(set) var config: SGLNodeConfig?
    public private(set) var nodeStatus: SGLNodeStatus?
    public private(set) var gridModels: [SGLGridModel] = SGLNode.fallbackModels
    public private(set) var recentLogs: [String] = []
    public private(set) var lastNotice: String?
    public private(set) var qosDecision: ServingQoSDecision = .allow
    public private(set) var pausedByQoS = false
    public private(set) var pausedByLocalBurst = false
    public private(set) var refreshing = false
    public var modelPath: String { didSet { defaults.set(modelPath, forKey: "sglNode.modelPath") } }
    public var modelName: String { didSet { defaults.set(modelName, forKey: "sglNode.modelName") } }
    public var resourcePercent: Int { didSet { defaults.set(resourcePercent, forKey: "sglNode.resourcePercent") } }
    public var contextSize: Int { didSet { defaults.set(contextSize, forKey: "sglNode.contextSize") } }
    public var consentAccepted: Bool { didSet { defaults.set(consentAccepted, forKey: "sglNode.consentAccepted") } }
    private var childProcess: Process?; private var childTask: Task<Void, Never>?; private var loginTask: Task<Void, Never>?
    private var installTask: Task<Void, Never>?; private var burstTask: Task<Void, Never>?; private var qosBoundaryTask: Task<Void, Never>?
    private var pollTask: Task<Void, Never>?; private var qosTask: Task<Void, Never>?; private var userWantsServing = false

    public var isServing: Bool { state == .serving || state == .starting }
    public var modelFileSizeGB: Double? {
        guard !modelPath.isEmpty, let sz = (try? URL(filePath: modelPath).resourceValues(forKeys: [.fileSizeKey]).fileSize), sz > 0 else { return nil }
        return Double(sz) / 1_073_741_824.0 * 1.25
    }

    public init(root: URL, supportRoot: URL, parts: Parts = Parts(), defaults: UserDefaults = .standard) {
        self.root = root; self.supportRoot = supportRoot; self.parts = parts; self.defaults = defaults
        self.modelPath = defaults.string(forKey: "sglNode.modelPath") ?? ""
        self.modelName = defaults.string(forKey: "sglNode.modelName") ?? "llama-3.2-3b"
        let pct = defaults.integer(forKey: "sglNode.resourcePercent"); self.resourcePercent = pct > 0 ? max(10, min(100, pct)) : 50
        let ctx = defaults.integer(forKey: "sglNode.contextSize"); self.contextSize = ctx >= 512 ? ctx : 4096
        self.consentAccepted = defaults.bool(forKey: "sglNode.consentAccepted")
        self.state = parts.systemFits() ? .notInstalled : .unsupported; reloadLocalState()
    }

    private func errMsg(_ e: any Error) -> String { (e as? SGLNodeFailure)?.message ?? e.localizedDescription }
    private func currentHostCondition() -> ServingHostCondition { var c = parts.hostCondition(); c.selectedModelMemoryGB = modelFileSizeGB; return c }
    private func writeSandboxProfile(modelPath: String?) throws -> URL {
        let sbURL = SGLNode.sandboxProfileURL(in: root)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try Data(SGLNode.seatbeltProfile(home: FileManager.default.homeDirectoryForCurrentUser, supportRoot: supportRoot, sglRoot: root, modelPath: modelPath).utf8).write(to: sbURL, options: .atomic)
        return sbURL
    }

    public func reloadLocalState() {
        guard parts.systemFits() else { state = .unsupported; return }
        config = SGLNode.loadConfig(in: SGLNode.configDir(in: root)); let bin = SGLNode.binaryURL(in: root)
        if FileManager.default.fileExists(atPath: bin.path), let sha = try? SGLNode.sha256File(bin) {
            if binaryInfo?.sha256 != sha { binaryInfo = SGLBinaryInfo(url: bin, version: binaryInfo?.version ?? "installed", sha256: sha, allowlisted: binaryInfo?.allowlisted ?? false) }
            if !isServing && state != .installing && state != .stopping {
                if case .linking = state {} else if case .failed = state {} else { state = config == nil ? .notLinked : .ready }
            }
        } else if !isServing && state != .installing { binaryInfo = nil; state = .notInstalled }
    }

    public func open() {
        reloadLocalState(); guard parts.systemFits() else { return }
        if parts.allowsNetworkServing() { Task { await refreshAll() } }
        pollTask?.cancel(); pollTask = Task { [weak self] in
            while !Task.isCancelled { try? await Task.sleep(for: .seconds(15)); guard let self, !Task.isCancelled, self.parts.allowsNetworkServing(), self.config != nil else { continue }; await self.refreshStatus() }
        }
    }
    public func close() { pollTask?.cancel(); pollTask = nil }

    public func refreshAll() async {
        guard parts.systemFits(), parts.allowsNetworkServing() else { return }
        refreshing = true; defer { refreshing = false }; reloadLocalState(); gridModels = await parts.fetchGridModels()
        let bin = SGLNode.binaryURL(in: root)
        if FileManager.default.fileExists(atPath: bin.path) {
            let allowed = try? await parts.fetchAllowedHashes()
            if let sha = try? parts.verifyBinary(bin, allowed) {
                let sb = try? writeSandboxProfile(modelPath: nil)
                let ver = (try? await parts.runCLI(bin, ["--version"], sb))?.split(whereSeparator: \.isWhitespace).dropFirst().first.map(String.init) ?? binaryInfo?.version ?? "verified"
                binaryInfo = SGLBinaryInfo(url: bin, version: ver, sha256: sha, allowlisted: allowed != nil)
            } else if let sha = try? SGLNode.sha256File(bin) { binaryInfo = SGLBinaryInfo(url: bin, version: binaryInfo?.version ?? "update needed", sha256: sha, allowlisted: false) }
        }
        await refreshStatus()
    }
    public func refreshStatus() async { guard parts.allowsNetworkServing(), let cfg = config, let st = try? await parts.fetchNodeStatus(cfg) else { return }; nodeStatus = st }

    public func installOrUpdate() {
        guard parts.systemFits(), parts.allowsNetworkServing(), !isServing, state != .installing else { return }; state = .installing; lastNotice = nil
        installTask?.cancel(); installTask = Task { [weak self] in
            guard let self else { return }
            do {
                let info = try await self.parts.installLatest(self.root); guard !Task.isCancelled else { self.state = .notInstalled; return }
                self.binaryInfo = info; self.config = SGLNode.loadConfig(in: SGLNode.configDir(in: self.root))
                self.state = self.config == nil ? .notLinked : .ready; self.lastNotice = "Verified \(info.version) (Developer ID YQ5K7S5VPQ + grid allowlist)."
            } catch is CancellationError { self.state = self.config == nil ? .notLinked : .ready }
            catch { self.state = .failed(self.errMsg(error)) }
        }
    }

    public func beginDeviceLogin() {
        guard parts.allowsNetworkServing(), consentAccepted else { state = .failed(consentAccepted ? "Switch Cloak to All modes before linking SGL Node." : "Accept the privacy & staking notice first."); return }
        guard let bin = binaryInfo?.url else { state = .failed("Install SGL Node first."); return }
        loginTask?.cancel(); loginTask = Task {
            do {
                let allowed = try await parts.fetchAllowedHashes(); _ = try parts.verifyBinary(bin, allowed)
                let session = try await parts.startDeviceLogin(); guard let url = URL(string: session.verifyUrl) else { throw SGLNodeFailure("Invalid login URL") }
                state = .linking(userCode: session.userCode, verifyURL: url); parts.openURL(url)
                let interval = max(2, session.interval ?? 3), expires = session.expiresIn ?? 600, polls = expires > 0 ? Int(expires / interval) + 2 : 120
                for _ in 0..<polls {
                    try? await Task.sleep(for: .seconds(interval)); if Task.isCancelled { return }
                    let poll = try await parts.pollDeviceLogin(session.deviceCode)
                    if poll.status == "expired" { throw SGLNodeFailure("Login expired", detail: "Approval window expired. Start linking again.") }
                    if poll.status == "approved", let reg = poll.registrationCode, let wallet = poll.walletAddress, !reg.isEmpty, !wallet.isEmpty {
                        let cfgDir = SGLNode.configDir(in: root), baseArgs = ["--config-dir", cfgDir.path, "--orchestrator-url", SGLNode.orchestratorURL.absoluteString]
                        try FileManager.default.createDirectory(at: cfgDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
                        let sb = try writeSandboxProfile(modelPath: nil)
                        _ = try await parts.runCLI(bin, baseArgs + ["login", "--code", reg, "--wallet", wallet], sb)
                        SGLNode.hardenConfigPermissions(in: cfgDir)
                        _ = try? await parts.runCLI(bin, baseArgs + ["attest"], sb)
                        config = SGLNode.loadConfig(in: cfgDir); state = config != nil ? .ready : .failed("Linked, but node.json was not found.")
                        lastNotice = "Linked Solana wallet \(config?.shortWallet ?? wallet)."; await refreshStatus(); return
                    }
                }
                throw SGLNodeFailure("Login timed out", detail: "Approval timed out before wallet confirmation.")
            } catch { state = .failed(errMsg(error)) }
        }
    }
    public func cancelDeviceLogin() { loginTask?.cancel(); loginTask = nil; reloadLocalState() }

    public func attest() {
        guard parts.allowsNetworkServing(), let bin = binaryInfo?.url, config != nil else { return }
        Task {
            do {
                let sb = try writeSandboxProfile(modelPath: nil)
                _ = try await parts.runCLI(bin, ["--config-dir", SGLNode.configDir(in: root).path, "--orchestrator-url", SGLNode.orchestratorURL.absoluteString, "attest"], sb)
                lastNotice = "Hardware attestation submitted."; await refreshStatus()
            } catch { lastNotice = errMsg(error) }
        }
    }
    public func unlinkNode() {
        Task {
            await stopInternal(clearIntent: true); let dir = SGLNode.configDir(in: root)
            for name in ["node.json", "keypair.json", "e2e_mlkem768.json", "se_identity.key"] { try? FileManager.default.removeItem(at: dir.appending(path: name)) }
            config = nil; nodeStatus = nil; lastNotice = "Unlinked local node keys. Your Solana stake is unaffected."; reloadLocalState()
        }
    }

    public func start() {
        guard parts.systemFits() else { state = .unsupported; return }
        guard parts.allowsNetworkServing() else { state = .failed("Switch Security Profile to All modes before earning."); return }
        guard consentAccepted else { state = .failed("Accept the privacy & staking notice first."); return }
        guard let cfg = config else { state = .failed("Link your staked Solana wallet first."); return }
        guard !modelPath.isEmpty, FileManager.default.fileExists(atPath: modelPath) else { state = .failed("Choose a local .gguf model file first."); return }
        let decision = ServingQoS.evaluate(policy: parts.qosPolicy(), condition: currentHostCondition()); qosDecision = decision
        if case .pause(let reason) = decision { userWantsServing = true; pausedByQoS = true; lastNotice = reason.summary; return }
        userWantsServing = true; pausedByQoS = false; pausedByLocalBurst = false; Task { await launchSandboxed(config: cfg) }
    }
    public func stop() { userWantsServing = false; pausedByQoS = false; pausedByLocalBurst = false; Task { await stopInternal(clearIntent: true) } }
    public func stopForQuit() async { await stopInternal(clearIntent: true) }

    public func enforceSecurityProfile(allowsNetworkServing: Bool) {
        guard !allowsNetworkServing else { return }; loginTask?.cancel(); loginTask = nil; installTask?.cancel(); installTask = nil; burstTask?.cancel(); burstTask = nil
        if state == .installing { state = config == nil ? .notLinked : .ready }
        let hadActivity = isServing || userWantsServing || pausedByQoS || pausedByLocalBurst
        userWantsServing = false; pausedByQoS = false; pausedByLocalBurst = false
        if hadActivity { lastNotice = "Stopped because Security Profile changed."; Task { await stopInternal(clearIntent: true) } }
        nodeStatus = nil
    }
    public func beginLocalPriorityBurst(reason: String) {
        guard isServing else { return }; pausedByLocalBurst = true; lastNotice = reason
        let prev = burstTask; burstTask = Task { [weak self] in await prev?.value; await self?.stopInternal(clearIntent: false) }
    }
    public func endLocalPriorityBurst() {
        guard pausedByLocalBurst else { return }; pausedByLocalBurst = false
        let decision = ServingQoS.evaluate(policy: parts.qosPolicy(), condition: currentHostCondition()); qosDecision = decision
        if case .pause(let reason) = decision { pausedByQoS = true; lastNotice = reason.summary; return }
        if !pausedByQoS, userWantsServing, parts.allowsNetworkServing(), let cfg = config {
            let prev = burstTask; burstTask = Task { [weak self] in await prev?.value; guard let self, !self.pausedByLocalBurst, !self.pausedByQoS, self.userWantsServing else { return }; await self.launchSandboxed(config: cfg) }
        }
    }

    public func evaluateQoS() {
        let decision = ServingQoS.evaluate(policy: parts.qosPolicy(), condition: currentHostCondition()); qosDecision = decision
        switch decision {
        case .pause(let reason): if isServing { pausedByQoS = true; lastNotice = reason.summary; Task { await stopInternal(clearIntent: false) } }
        case .allow: if pausedByQoS, userWantsServing, !pausedByLocalBurst, parts.allowsNetworkServing(), let cfg = config { pausedByQoS = false; lastNotice = "Resumed after pause condition cleared."; Task { await launchSandboxed(config: cfg) } }
        }
    }
    public func startBackgroundQoSMonitoring(signals: AsyncStream<Void>) {
        qosTask?.cancel(); qosTask = Task { [weak self] in for await _ in signals { guard let self, !Task.isCancelled else { break }; self.evaluateQoS() } }
        qosBoundaryTask?.cancel(); qosBoundaryTask = Task { [weak self] in
            while !Task.isCancelled { try? await Task.sleep(for: .seconds(60)); guard let self, !Task.isCancelled else { break }; if self.isServing || self.pausedByQoS { self.evaluateQoS() } }
        }
    }
    public func stopBackgroundQoSMonitoring() { qosTask?.cancel(); qosTask = nil; qosBoundaryTask?.cancel(); qosBoundaryTask = nil }

    private func launchSandboxed(config cfg: SGLNodeConfig) async {
        guard !isServing else { return }; state = .starting; lastNotice = nil; parts.onWillStart(); let bin = SGLNode.binaryURL(in: root)
        do {
            let allowed = try await parts.fetchAllowedHashes(); let sha = try parts.verifyBinary(bin, allowed)
            binaryInfo = SGLBinaryInfo(url: bin, version: binaryInfo?.version ?? "verified", sha256: sha, allowlisted: true)
            let sbURL = try writeSandboxProfile(modelPath: modelPath); _ = await parts.setOffGrid(cfg, false)
            let p = Process(), out = Pipe(); p.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
            p.arguments = ["-f", sbURL.path, bin.path] + SGLNode.startArguments(configDir: SGLNode.configDir(in: root), modelPath: modelPath, modelName: modelName.trimmingCharacters(in: .whitespacesAndNewlines), resourcePercent: resourcePercent, contextSize: contextSize)
            p.environment = SGLNode.processEnvironment(); p.standardOutput = out; p.standardError = out; p.standardInput = FileHandle.nullDevice
            let (ends, end) = AsyncStream.makeStream(of: Int32.self); p.terminationHandler = { end.yield($0.terminationStatus); end.finish() }
            try p.run(); childProcess = p; state = .serving; childTask?.cancel()
            childTask = Task { [weak self] in
                do { for try await line in out.fileHandleForReading.bytes.lines { guard let self, !Task.isCancelled else { break }; let c = DarkbloomReasons.clean(line); if !c.isEmpty { self.recentLogs = Array((self.recentLogs + [c]).suffix(40)) } } } catch {}
                for await status in ends { guard let self else { break }; self.childProcess = nil; if self.state != .stopping { self.state = status == 0 ? .ready : .failed("SGL node exited (\(status)). See Sandbox & Logs.") } }
            }
            await refreshStatus()
        } catch { state = .failed(errMsg(error)) }
    }

    private func stopInternal(clearIntent: Bool) async {
        if clearIntent { userWantsServing = false; pausedByQoS = false; pausedByLocalBurst = false }
        let proc = childProcess, cfg = config; guard proc != nil || isServing else { reloadLocalState(); return }
        state = .stopping; if let cfg { _ = await parts.setOffGrid(cfg, true) }
        if let proc, proc.isRunning { proc.terminate(); for _ in 0..<20 where proc.isRunning { try? await Task.sleep(for: .milliseconds(100)) }; if proc.isRunning { kill(proc.processIdentifier, SIGKILL) } }
        childTask?.cancel(); childTask = nil; childProcess = nil; state = config == nil ? .notLinked : .ready
    }
}
