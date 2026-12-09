import Foundation
import Security

public enum Darkbloom {
    public static let cli = URL.homeDirectory.appending(path: ".darkbloom/bin/darkbloom")
    public static let installer = URL(string: "https://api.darkbloom.dev/install.sh")!
    public static let oldest = [0, 10, 16]
    public static let requirement = #"anchor apple generic and identifier "io.darkbloom.provider" and certificate leaf[subject.OU] = "SLDQ2GJ6TL" and certificate leaf = H"95b67556e04653f56ba5411d20d33dd263ef6e2a""#
    public static var systemFits: Bool { ProcessInfo.processInfo.isOperatingSystemAtLeast(OperatingSystemVersion(majorVersion: 27, minorVersion: 0, patchVersion: 0)) }

    public struct Found: Sendable {
        public var binary: URL; public var version: String; public var flags: Set<String>
        public var control: DarkbloomControlClient?; public var snapshot: DarkbloomSnapshot?
        public init(binary: URL, version: String, flags: Set<String>, control: DarkbloomControlClient? = nil, snapshot: DarkbloomSnapshot? = nil) {
            self.binary = binary; self.version = version; self.flags = flags; self.control = control; self.snapshot = snapshot
        }
    }

    public enum Lookup: Sendable { case missing, outdated(version: String), ready(Found) }
    private struct VerifiedBinary: Sendable { let path: String; let inode: UInt64; let mtimeSec: Int; let version: String; let flags: Set<String> }
    private static let cacheLock = NSLock()
    private nonisolated(unsafe) static var cachedBinary: VerifiedBinary?

    private static func fileIdentity(_ binary: URL) -> (inode: UInt64, mtimeSec: Int)? {
        var st = stat(); return stat(binary.path, &st) == 0 ? (st.st_ino, st.st_mtimespec.tv_sec) : nil
    }

    @concurrent public static func find() async throws(DarkbloomFailure) -> Lookup {
        guard FileManager.default.fileExists(atPath: cli.path) else { return .missing }
        let binary = cli.resolvingSymlinksInPath(), identity = fileIdentity(binary)
        let version: String, flags: Set<String>
        if let c = cacheLock.withLock({ cachedBinary.flatMap { c in identity.flatMap { id in c.path == binary.path && c.inode == id.inode && c.mtimeSec == id.mtimeSec ? c : nil } } }) {
            version = c.version; flags = c.flags
        } else {
            try verify(binary)
            guard let v = await installedVersion(binary), let nums = release(v) else {
                throw DarkbloomFailure("Unknown version", detail: "Darkbloom's command line didn't give a release Cloak can read.")
            }
            guard !nums.lexicographicallyPrecedes(oldest) else { return .outdated(version: v) }
            let f = await startFlags(binary); version = v; flags = f
            if let id = identity { cacheLock.withLock { cachedBinary = VerifiedBinary(path: binary.path, inode: id.inode, mtimeSec: id.mtimeSec, version: v, flags: f) } }
        }
        var found = Found(binary: binary, version: version, flags: flags)
        guard let control = try DarkbloomControl.discover() else { return .ready(found) }
        do {
            let snapshot = try await control.state()
            guard snapshot.version == version else { return .ready(found) }
            found.control = .live(control); found.snapshot = snapshot
        } catch .unreachable { return .ready(found) } catch { throw DarkbloomFailure("Unknown Darkbloom", detail: error.reason) }
        return .ready(found)
    }

    public static func verify(_ binary: URL) throws(DarkbloomFailure) {
        var code: SecStaticCode?, req: SecRequirement?
        guard SecStaticCodeCreateWithPath(binary as CFURL, [], &code) == errSecSuccess, let code,
              SecRequirementCreateWithString(Self.requirement as CFString, [], &req) == errSecSuccess, let req else {
            throw DarkbloomFailure("Signature check failed", detail: "The system couldn't read \(binary.path).")
        }
        var error: Unmanaged<CFError>?
        guard SecStaticCodeCheckValidityWithErrors(code, SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckAllArchitectures | kSecCSCheckNestedCode), req, &error) == errSecSuccess else {
            throw DarkbloomFailure("Signature check failed", detail: error.map { $0.takeRetainedValue().localizedDescription } ?? "It isn't signed by Darkbloom's developer.")
        }
    }

    private static func installedVersion(_ binary: URL) async -> String? {
        var words: [String] = []
        do { for try await line in lines(binary, ["--version"]) { words += line.split(separator: " ").map(String.init) } } catch { return nil }
        return words.first { release($0) != nil }
    }

    public static func release(_ text: String) -> [Int]? {
        let p = text.split(separator: ".", omittingEmptySubsequences: false)
        let n = p.compactMap { $0.allSatisfy { $0.isASCII && $0.isNumber } ? Int($0) : nil }
        return p.count == 3 && n.count == 3 ? n : nil
    }

    private static func startFlags(_ binary: URL) async -> Set<String> {
        var flags = Set<String>()
        do { for try await l in lines(binary, ["start", "--help"]) { for w in l.split(whereSeparator: { " ,/<>[]=".contains($0) }) where w.hasPrefix("--") { flags.insert(String(w)) } } } catch { return [] }
        return flags
    }

    @concurrent public static func modelRequiredCapabilities(_ binary: URL) async -> [String: [String]] {
        struct Entry: Decodable { let id: String; let requiredProviderCapabilities: [String]? }
        var out = ""; do { for try await l in lines(binary, ["models", "--json"]) { out += l + "\n" } } catch { return [:] }
        guard let entries = try? JSONDecoder.darkbloom.decode([Entry].self, from: Data(out.utf8)) else { return [:] }
        return Dictionary(uniqueKeysWithValues: entries.compactMap { e in e.requiredProviderCapabilities.flatMap { $0.isEmpty ? nil : (e.id, $0) } })
    }

    public static func hostSupports(requiredCapabilities: [String], cpuBrand: String? = nil, physicalMemoryBytes: UInt64? = nil) -> Bool {
        guard !requiredCapabilities.isEmpty else { return true }
        let brand = (cpuBrand ?? cpuBrandString()).lowercased(), memory = physicalMemoryBytes ?? ProcessInfo.processInfo.physicalMemory
        let chipGen = brand.range(of: #"apple m(\d+)"#, options: .regularExpression).flatMap { Int(brand[$0].filter(\.isNumber)) } ?? 0
        let isM5 = chipGen >= 5, isMaxUltra = brand.contains("max") || brand.contains("ultra"), min256GiB: UInt64 = 256 * 1_073_741_824
        for cap in requiredCapabilities {
            switch cap.lowercased() {
            case "model_revisions_v1", "cache_policy_v1": continue
            case "apple_m5", "mlx_nax": if !isM5 { return false }
            case "glm5_next_v1": if !(isM5 && isMaxUltra && memory >= min256GiB) { return false }
            case let other where other.hasPrefix("apple_m5"): if !isM5 { return false }
            default: return false
            }
        }
        return true
    }

    private static func cpuBrandString() -> String {
        var size = 0; guard sysctlbyname("machdep.cpu.brand_string", nil, &size, nil, 0) == 0, size > 1 else { return "" }
        var buf = [CChar](repeating: 0, count: size); guard sysctlbyname("machdep.cpu.brand_string", &buf, &size, nil, 0) == 0 else { return "" }
        return String(decoding: buf.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    public static let computeCapFlag = "--max-compute-percent"
    public static func startNeeds(alsoServe: Bool) -> Set<String> { [alsoServe ? "--me-first" : "--local", "--route", "--bind", "--model"] }

    public static func startArguments(model: String, alsoServe: Bool, allowWhileInUse: Bool = false, meFirstIdleMinutes: Int = 2, computePercent: Int? = nil, availableFlags: Set<String> = []) -> [String] {
        var args = ["start"]
        if alsoServe {
            if allowWhileInUse, availableFlags.contains("--local-endpoint"), availableFlags.contains("--no-me-first") { args += ["--local-endpoint", "--no-me-first"] }
            else {
                args += ["--me-first"]
                if meFirstIdleMinutes != 2, availableFlags.contains("--me-first-idle") { args += ["--me-first-idle", String(max(1, min(120, meFirstIdleMinutes)))] }
            }
            if let pct = computePercent, (1..<100).contains(pct), availableFlags.contains(Self.computeCapFlag) { args += [Self.computeCapFlag, String(pct)] }
        } else { args += ["--local"] }
        return args + ["--route", "this-mac", "--bind", "127.0.0.1", "--model", model]
    }

    public static func isDaemonAlive() -> Bool {
        struct DaemonState: Decodable { let pid: Int32; let writtenAt: Double? }
        guard let data = try? Data(contentsOf: URL.homeDirectory.appending(path: ".darkbloom/daemon-state.json")),
              let s = try? JSONDecoder.darkbloom.decode(DaemonState.self, from: data), s.pid > 0, kill(s.pid, 0) == 0 || errno == EPERM else { return false }
        return s.writtenAt.map { Date.now.timeIntervalSince1970 - $0 <= 120 } ?? true
    }

    @concurrent public static func capture(_ executable: URL, _ arguments: [String]) async -> String {
        var collected: [String] = [], total = 0
        do { for try await line in lines(executable, arguments) where total < 65_536 { collected.append(line); total += line.utf8.count + 1 } }
        catch { if collected.isEmpty { return "Command failed: \(error.localizedDescription)" } }
        return collected.joined(separator: "\n")
    }

    public static func lines(_ executable: URL, _ arguments: [String], environment: [String: String]? = nil) -> AsyncThrowingStream<String, any Error> {
        AsyncThrowingStream { c in
            let p = Process(), out = Pipe()
            p.executableURL = executable; p.arguments = arguments; if let environment { p.environment = environment }
            p.standardOutput = out; p.standardError = out; p.standardInput = FileHandle.nullDevice
            let (ends, end) = AsyncStream.makeStream(of: Int32.self)
            p.terminationHandler = { end.yield($0.terminationStatus); end.finish() }
            do { try p.run() } catch { c.finish(throwing: error); return }
            let task = Task {
                do {
                    for try await line in out.fileHandleForReading.bytes.lines { c.yield(line) }
                    for await status in ends { c.finish(throwing: status == 0 ? nil : Exit(status: status)) }
                } catch { c.finish(throwing: error) }
            }
            c.onTermination = { _ in task.cancel(); if p.isRunning { p.terminate() } }
        }
    }

    public struct Exit: Error { public let status: Int32 }

    @concurrent public static func run(_ binary: URL, _ arguments: [String], failing words: String) async throws(DarkbloomFailure) {
        var reasons = DarkbloomReasons()
        do { for try await line in lines(binary, arguments) { reasons.hear(line) } } catch { throw DarkbloomFailure(words, detail: reasons.reason) }
    }

    @concurrent public static func install(step: @escaping @MainActor @Sendable (Int) -> Void) async throws(DarkbloomFailure) {
        let folder = URL.temporaryDirectory.appending(path: "darkbloom-\(UUID().uuidString)"); defer { try? FileManager.default.removeItem(at: folder) }
        let script = folder.appending(path: "install.sh")
        do {
            guard installer.scheme == "https", installer.user == nil, installer.password == nil else {
                throw URLError(.unsupportedURL)
            }
            var req = URLRequest(url: installer); req.setValue("curl/8.7.1", forHTTPHeaderField: "User-Agent")
            let cfg = URLSessionConfiguration.ephemeral
            cfg.urlCache = nil; cfg.httpCookieStorage = nil; cfg.httpShouldSetCookies = false
            let session = URLSession(configuration: cfg, delegate: NoRedirectDelegate(), delegateQueue: nil)
            defer { session.finishTasksAndInvalidate() }
            let (data, resp) = try await session.data(for: req)
            guard (resp as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false); try data.write(to: script)
        } catch { throw DarkbloomFailure("Couldn't download", detail: "Darkbloom's installer didn't download from api.darkbloom.dev.") }
        var env = ProcessInfo.processInfo.environment; env["COORD_URL"] = "https://api.darkbloom.dev"; var reasons = DarkbloomReasons()
        do {
            for try await line in lines(URL(filePath: "/bin/bash"), [script.path], environment: env) {
                reasons.hear(line); if line.hasPrefix("→ ["), let n = line.dropFirst(3).first?.wholeNumberValue { await step(n) }
            }
        } catch { throw DarkbloomFailure("Couldn't install", detail: reasons.reason) }
    }

    @concurrent public static func readSetup(listening: Bool) async -> DarkbloomSetup {
        let home = URL.homeDirectory; var setup = DarkbloomSetup(), hasConfig = false
        if let data = try? Data(contentsOf: home.appending(path: "Library/LaunchAgents/io.darkbloom.provider.plist")),
           let plist = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any], let args = plist["ProgramArguments"] as? [String] {
            let mode: DarkbloomSetup.Mode = args.contains("--local") ? .onlyMe : (args.contains("--local-endpoint") || args.contains("--me-first")) ? .both : .network
            let bind = args.firstIndex(of: "--bind").flatMap { args.indices.contains($0 + 1) ? args[$0 + 1] : nil }
            let models = args.indices.compactMap { args[$0] == "--model" && args.indices.contains($0 + 1) ? args[$0 + 1] : nil }
            let allowInUse: Bool? = mode == .onlyMe ? nil : (args.contains("--no-me-first") || (mode == .network && !args.contains("--me-first")))
            let idleMins = args.firstIndex(of: "--me-first-idle").flatMap { args.indices.contains($0 + 1) ? Int(args[$0 + 1]) : nil } ?? (allowInUse == false ? 2 : nil)
            let capPct = args.firstIndex(of: Self.computeCapFlag).flatMap { args.indices.contains($0 + 1) ? Int(args[$0 + 1]) : nil }
            let (loaded, running) = await launchd()
            setup.job = .init(mode: mode, bind: bind, models: models, loaded: loaded, running: running, runsAtLoad: plist["RunAtLoad"] as? Bool == true, allowWhileInUse: allowInUse, meFirstIdleMinutes: idleMins, computePercent: capPct)
            hasConfig = args.contains("--config")
        }
        if listening, let data = try? Data(contentsOf: home.appending(path: ".darkbloom/local.json")) {
            struct Record: Decodable { let host: String }; setup.listens = (try? JSONDecoder().decode(Record.self, from: data))?.host
        }
        if !hasConfig, let toml = try? String(contentsOf: home.appending(path: ".config/darkbloom/provider.toml"), encoding: .utf8) { setup.route = DarkbloomSetup.route(in: toml) }
        return setup
    }

    private static func launchd() async -> (loaded: Bool, running: Bool) {
        var running = false
        do { for try await l in lines(URL(filePath: "/bin/launchctl"), ["print", "gui/\(getuid())/io.darkbloom.provider"]) { if l.trimmingCharacters(in: .whitespaces).hasPrefix("pid = ") { running = true } } } catch { return (false, false) }
        return (true, running)
    }

    @concurrent public static func fetchPricing() async -> DarkbloomPricing? {
        guard DarkbloomPricing.endpoint.scheme == "https",
              DarkbloomPricing.endpoint.user == nil,
              DarkbloomPricing.endpoint.password == nil else { return nil }
        var req = URLRequest(url: DarkbloomPricing.endpoint); req.timeoutInterval = 10; req.setValue("application/json", forHTTPHeaderField: "Accept")
        let cfg = URLSessionConfiguration.ephemeral; cfg.urlCache = nil; cfg.httpCookieStorage = nil; cfg.httpShouldSetCookies = false
        let session = URLSession(configuration: cfg, delegate: NoRedirectDelegate(), delegateQueue: nil); defer { session.finishTasksAndInvalidate() }
        guard let (data, resp) = try? await session.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200 else { return nil }
        return try? JSONDecoder.darkbloom.decode(DarkbloomPricing.self, from: data)
    }

    private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ s: URLSession, task: URLSessionTask, willPerformHTTPRedirection r: HTTPURLResponse, newRequest: URLRequest) async -> URLRequest? { nil }
    }
}

public struct DarkbloomControlClient: Sendable {
    public var state: @Sendable () async throws(DarkbloomError) -> DarkbloomSnapshot
    public var cloud: @Sendable () async throws(DarkbloomError) -> DarkbloomCloudEarnings
    public var endpointKey: @Sendable () async throws(DarkbloomError) -> String?
    public var act: @Sendable (DarkbloomAction) async throws(DarkbloomError) -> DarkbloomSnapshot.Operation
    public var events: @Sendable () -> AsyncThrowingStream<DarkbloomSnapshot, any Error>

    public init(
        state: @escaping @Sendable () async throws(DarkbloomError) -> DarkbloomSnapshot,
        cloud: @escaping @Sendable () async throws(DarkbloomError) -> DarkbloomCloudEarnings,
        endpointKey: @escaping @Sendable () async throws(DarkbloomError) -> String?,
        act: @escaping @Sendable (DarkbloomAction) async throws(DarkbloomError) -> DarkbloomSnapshot.Operation,
        events: @escaping @Sendable () -> AsyncThrowingStream<DarkbloomSnapshot, any Error>
    ) { self.state = state; self.cloud = cloud; self.endpointKey = endpointKey; self.act = act; self.events = events }

    public static func live(_ control: DarkbloomControl) -> DarkbloomControlClient {
        DarkbloomControlClient(
            state: { () async throws(DarkbloomError) in try await control.state() },
            cloud: { () async throws(DarkbloomError) in try await control.cloud() },
            endpointKey: { () async throws(DarkbloomError) in try await control.endpointKey() },
            act: { action throws(DarkbloomError) in try await control.act(action) },
            events: { control.events() })
    }
}

public struct DarkbloomControl: Sendable {
    public let port: Int; private let token: String
    public init(port: Int, token: String) { self.port = port; self.token = token }

    public static func discover() throws(DarkbloomFailure) -> DarkbloomControl? {
        struct Record: Decodable { let version, port: Int; let token: String; let pid: Int }
        let file = URL.homeDirectory.appending(path: ".darkbloom/desktop/connection.json"); var info = stat()
        guard lstat(file.path, &info) == 0 else { return nil }
        guard info.st_mode & S_IFMT == S_IFREG, info.st_mode & 0o077 == 0, info.st_uid == getuid(), info.st_size <= 4096,
              let data = try? Data(contentsOf: file), let r = try? JSONDecoder().decode(Record.self, from: data),
              r.version == 1, (1...65535).contains(r.port), r.token.count >= 32, r.pid > 0 else {
            throw DarkbloomFailure("Unsafe connection", detail: "Darkbloom's connection file isn't as Darkbloom writes it.")
        }
        return (kill(pid_t(r.pid), 0) != 0 && errno == ESRCH) ? nil : DarkbloomControl(port: r.port, token: r.token)
    }

    public func state() async throws(DarkbloomError) -> DarkbloomSnapshot { try await send(request("state")) }
    public func cloud() async throws(DarkbloomError) -> DarkbloomCloudEarnings { try await send(request("cloud")) }
    public func endpointKey() async throws(DarkbloomError) -> String? { struct Key: Decodable { let key: String }; let k: Key? = try await send(request("endpoint-key")); return k?.key }

    public func act(_ action: DarkbloomAction) async throws(DarkbloomError) -> DarkbloomSnapshot.Operation {
        var req = request("actions"); req.httpMethod = "POST"; req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = action.body
        return try await send(req)
    }

    public func events() -> AsyncThrowingStream<DarkbloomSnapshot, any Error> {
        let req = request("events")
        return AsyncThrowingStream { c in
            let task = Task {
                do {
                    let (bytes, resp) = try await Self.session.bytes(for: req)
                    guard (resp as? HTTPURLResponse)?.statusCode == 200 else { throw DarkbloomError.unreachable }
                    for try await line in bytes.lines where line.hasPrefix("data:") {
                        guard let snap = try? JSONDecoder.darkbloom.decode(DarkbloomSnapshot.self, from: Data(line.dropFirst(5).utf8)) else { throw DarkbloomError.unreadable }
                        c.yield(snap)
                    }
                    c.finish()
                } catch let error as DarkbloomError { c.finish(throwing: error) } catch { c.finish(throwing: DarkbloomError.unreachable) }
            }
            c.onTermination = { _ in task.cancel() }
        }
    }

    private func request(_ resource: String) -> URLRequest {
        var req = URLRequest(url: URL(string: "http://127.0.0.1:\(port)/control/v1/\(resource)")!)
        req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization"); return req
    }

    private struct Refusal: Decodable { let error: String }

    private func send<Answer: Decodable>(_ request: URLRequest) async throws(DarkbloomError) -> Answer {
        let data: Data, response: URLResponse
        do { (data, response) = try await Self.session.data(for: request) } catch { throw .unreachable }
        guard let status = (response as? HTTPURLResponse)?.statusCode else { throw .unreachable }
        guard (200..<300).contains(status) else { throw .refused((try? JSONDecoder.darkbloom.decode(Refusal.self, from: data))?.error ?? "Darkbloom refused.") }
        guard let answer = try? JSONDecoder.darkbloom.decode(Answer.self, from: data) else { throw .unreadable }
        return answer
    }

    private static let session: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.urlCache = nil; cfg.requestCachePolicy = .reloadIgnoringLocalCacheData; cfg.httpCookieStorage = nil
        cfg.httpShouldSetCookies = false; cfg.connectionProxyDictionary = [:]; cfg.timeoutIntervalForRequest = 25
        return URLSession(configuration: cfg, delegate: Unredirected(), delegateQueue: nil)
    }()

    private final class Unredirected: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ s: URLSession, task: URLSessionTask, willPerformHTTPRedirection r: HTTPURLResponse, newRequest: URLRequest) async -> URLRequest? { nil }
    }
}
