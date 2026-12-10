// Native Swift port of nearai/op-broker (MIT License).
// Original project: https://github.com/nearai/op-broker
// Copyright (c) 2026 op-broker contributors.
//
// Wire-compatible JSON-lines secrets broker (`secrets.sock`) + SSH agent proxy (`agent.sock`)
// with fail-closed policy.json validation, full-visibility biometric approval prompts,
// OpenSSH 8.9+ hostbound timed SSH approvals, git_signing_only isolation, dual-clock expiry,
// and secret-free rotating JSONL audit logging.

import CryptoKit
import Darwin
import Foundation

public struct SecretsBrokerPolicy: Equatable, Sendable {
    public struct KeySetting: Equatable, Sendable {
        public var cacheSeconds: Double?
        public var gitSigningOnly: Bool
        public init(cacheSeconds: Double? = nil, gitSigningOnly: Bool = false) {
            self.cacheSeconds = cacheSeconds; self.gitSigningOnly = gitSigningOnly
        }
    }

    public var hostLabel: String
    public var opPath: String
    public var allowedVaults: [String]
    public var sshKeys: [String]
    public var keySettings: [String: KeySetting]
    public var approvalCacheSeconds: Double
    public var sshApprovalMaxMinutes: Int
    public var approvalTimeoutSeconds: Int
    public var error: String?

    public static let failClosedDefault = SecretsBrokerPolicy(
        hostLabel: "remote", opPath: "", allowedVaults: [], sshKeys: [],
        keySettings: [:], approvalCacheSeconds: 0, sshApprovalMaxMinutes: 30, approvalTimeoutSeconds: 60, error: nil
    )

    public static func starter(hostLabel: String = "devbox") -> SecretsBrokerPolicy {
        SecretsBrokerPolicy(
            hostLabel: SecretsBroker.clean(hostLabel, limit: 40).isEmpty ? "devbox" : SecretsBroker.clean(hostLabel, limit: 40),
            opPath: "", allowedVaults: ["Agents"], sshKeys: [], keySettings: [:],
            approvalCacheSeconds: 0, sshApprovalMaxMinutes: 30, approvalTimeoutSeconds: 60, error: nil
        )
    }

    public func toJSONObject() -> [String: Any] {
        var ks: [String: Any] = [:]
        for (k, v) in keySettings {
            var obj: [String: Any] = [:]
            if let c = v.cacheSeconds { obj["cache_seconds"] = c }
            if v.gitSigningOnly { obj["git_signing_only"] = true }
            if !obj.isEmpty { ks[k] = obj }
        }
        return [
            "host_label": hostLabel, "op_path": opPath, "allowed_vaults": allowedVaults,
            "ssh_keys": sshKeys, "key_settings": ks, "approval_cache_seconds": approvalCacheSeconds,
            "ssh_approval_max_minutes": sshApprovalMaxMinutes, "approval_timeout_seconds": approvalTimeoutSeconds,
        ]
    }
}

public struct SecretsBrokerApprovalSnapshot: Identifiable, Equatable, Sendable {
    public let id: String
    public let hosts: [String]
    public let keys: [String]
    public let why: String
    public let secondsLeft: Int
}

public struct SecretsBrokerKnownHost: Identifiable, Equatable, Sendable {
    public var id: String { "\(alias):\(fingerprint)" }
    public let alias: String
    public let allNames: [String]
    public let keyType: String
    public let fingerprint: String
    public let rawLine: String
}

public struct SecretsBrokerAuditEntry: Identifiable, Equatable, Sendable {
    public let id: String
    public let ts: String
    public let kind: String
    public let decision: String
    public let host: String
    public let summary: String
    public let detail: String?
}

public final class SecretsBroker: @unchecked Sendable {
    public typealias ApproverFn = @Sendable (_ reason: String, _ timeoutSeconds: Int) -> (approved: Bool, detail: String)
    public typealias OpReadFn = @Sendable (_ opPath: String, _ ref: String) -> Result<String, SecretsBrokerError>

    public struct SecretsBrokerError: Error, LocalizedError, Sendable {
        public let message: String
        public init(_ message: String) { self.message = message }
        public var errorDescription: String? { message }
    }

    public static let maxRefs = 20
    public static let maxRefLen = 200
    public static let maxSecretsText = 320
    public static let maxWhy = 100
    public static let maxHostsText = 160
    public static let maxKeysText = 120
    public static let maxPromptLen = 520

    private static let refRegex = try! NSRegularExpression(pattern: #"^op://[^/\x00-\x1f]+/[^/\x00-\x1f]+/[^\x00-\x1f]+$"#)
    private static let userRegex = try! NSRegularExpression(pattern: #"^[A-Za-z0-9._-]{1,64}$"#)
    private static let quoteRegex = try! NSRegularExpression(pattern: #"["\u2018-\u201f\u00ab\u00bb\u2039\u203a\u300c-\u300f\uff02]"#)

    private static let sshAgentFailure: UInt8 = 5
    private static let sshAgentReqIdentities: UInt8 = 11
    private static let sshAgentIdentitiesAnswer: UInt8 = 12
    private static let sshAgentSignRequest: UInt8 = 13
    private static let sshAgentExtension: UInt8 = 27
    private static let ssh2MsgUserauthRequest: UInt8 = 50
    private static let failureMsg = Data([sshAgentFailure])

    private enum ApprovalScope: Hashable {
        case secret([String])
        case sign(key: String, namespace: String)
        case login(key: String, hostFP: String, user: String)
    }

    private struct ActiveApproval {
        let id: String
        let scopes: Set<ApprovalScope>
        let hosts: [String]?
        let keys: [String]?
        let why: String?
        let startWall: TimeInterval
        let endWall: TimeInterval
        let endMono: TimeInterval

        func secondsLeft(wall: TimeInterval, mono: TimeInterval) -> TimeInterval {
            guard wall >= startWall else { return 0 }
            return max(0, min(endWall - wall, endMono - mono))
        }
    }

    public let baseDir: URL
    public let upstreamAgentPath: String
    public let userSSHConfigPath: String
    public let userSSHKnownHostsPath: String
    public let maxAuditBytes: Int

    public var policyURL: URL { baseDir.appending(path: "policy.json") }
    public var auditURL: URL { baseDir.appending(path: "audit.log") }
    public var knownHostsURL: URL { baseDir.appending(path: "known_hosts") }
    public var secretsSocketURL: URL { baseDir.appending(path: "secrets.sock") }
    public var agentSocketURL: URL { baseDir.appending(path: "agent.sock") }

    private let approver: ApproverFn
    private let opRead: OpReadFn
    private let wallClock: @Sendable () -> TimeInterval
    private let monoClock: @Sendable () -> TimeInterval
    private let onStateChange: (@Sendable () -> Void)?

    private let promptLock = NSLock()
    private let approvalsLock = NSLock()
    private let auditLock = NSLock()
    private let lifecycleLock = NSLock()

    private var approvals: [String: ActiveApproval] = [:]
    private var running = false
    private var secretsListenFD: Int32 = -1
    private var agentListenFD: Int32 = -1

    public init(
        baseDir: URL = SecretsBroker.defaultBaseDir,
        upstreamAgentPath: String = SecretsBroker.defaultUpstreamAgentPath,
        userSSHConfigPath: String = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".ssh/config").path,
        userSSHKnownHostsPath: String = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".ssh/known_hosts").path,
        maxAuditBytes: Int = 10 * 1024 * 1024,
        approver: @escaping ApproverFn,
        opRead: @escaping OpReadFn = SecretsBroker.defaultOpRead,
        wallClock: @escaping @Sendable () -> TimeInterval = { Date().timeIntervalSince1970 },
        monoClock: @escaping @Sendable () -> TimeInterval = { Double(clock_gettime_nsec_np(CLOCK_UPTIME_RAW)) / 1_000_000_000.0 },
        onStateChange: (@Sendable () -> Void)? = nil
    ) {
        self.baseDir = baseDir
        self.upstreamAgentPath = upstreamAgentPath
        self.userSSHConfigPath = userSSHConfigPath
        self.userSSHKnownHostsPath = userSSHKnownHostsPath
        self.maxAuditBytes = maxAuditBytes
        self.approver = approver
        self.opRead = opRead
        self.wallClock = wallClock
        self.monoClock = monoClock
        self.onStateChange = onStateChange
    }

    public static var defaultBaseDir: URL {
        FileManager.default.homeDirectoryForCurrentUser.appending(path: ".local/share/op-broker", directoryHint: .isDirectory)
    }

    public static var defaultUpstreamAgentPath: String {
        FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock").path
    }

    public var isRunning: Bool {
        lifecycleLock.lock(); defer { lifecycleLock.unlock() }
        return running
    }

    // MARK: - Lifecycle

    public func ensureStateFiles(starterHostLabel: String = "devbox") throws {
        try FileManager.default.createDirectory(at: baseDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        _ = chmod(baseDir.path, 0o700)
        if !FileManager.default.fileExists(atPath: policyURL.path) {
            try savePolicy(.starter(hostLabel: starterHostLabel))
        }
        if !FileManager.default.fileExists(atPath: auditURL.path) {
            let fd = Darwin.open(auditURL.path, O_WRONLY | O_CREAT | O_APPEND, 0o600)
            if fd >= 0 { Darwin.close(fd) }
        }
        _ = chmod(auditURL.path, 0o600)
    }

    public func start(starterHostLabel: String = "devbox") throws {
        lifecycleLock.lock()
        if running { lifecycleLock.unlock(); return }
        lifecycleLock.unlock()

        try ensureStateFiles(starterHostLabel: starterHostLabel)
        let sFD = try Self.bindUnixSocket(at: secretsSocketURL.path)
        let aFD: Int32
        do { aFD = try Self.bindUnixSocket(at: agentSocketURL.path) } catch {
            Darwin.close(sFD); unlink(secretsSocketURL.path); throw error
        }

        lifecycleLock.lock()
        secretsListenFD = sFD; agentListenFD = aFD; running = true
        lifecycleLock.unlock()

        DispatchQueue.global(qos: .utility).async { [weak self] in self?.acceptLoop(listenFD: sFD, isAgent: false) }
        DispatchQueue.global(qos: .utility).async { [weak self] in self?.acceptLoop(listenFD: aFD, isAgent: true) }
        onStateChange?()
    }

    public func stop() {
        lifecycleLock.lock()
        let wasRunning = running
        running = false
        let sFD = secretsListenFD, aFD = agentListenFD
        secretsListenFD = -1; agentListenFD = -1
        lifecycleLock.unlock()

        if sFD >= 0 { Darwin.close(sFD) }
        if aFD >= 0 { Darwin.close(aFD) }
        unlink(secretsSocketURL.path)
        unlink(agentSocketURL.path)
        revokeAllApprovals()
        if wasRunning { onStateChange?() }
    }

    public func revokeAllApprovals() {
        approvalsLock.lock()
        let count = approvals.count
        approvals.removeAll()
        approvalsLock.unlock()
        if count > 0 { onStateChange?() }
    }

    @discardableResult
    public func revokeApproval(id: String) -> Bool {
        approvalsLock.lock()
        let removed = approvals.removeValue(forKey: id)
        approvalsLock.unlock()
        guard let removed, removed.secondsLeft(wall: wallClock(), mono: monoClock()) > 0 else { return false }
        let policy = loadPolicy()
        writeAudit(["kind": "ssh-approval", "host": policy.hostLabel, "approval": removed.id, "decision": "ended"])
        onStateChange?()
        return true
    }

    public func activeTimedApprovals() -> [SecretsBrokerApprovalSnapshot] {
        let policy = loadPolicy()
        guard policy.sshApprovalMaxMinutes > 0 else { return [] }
        let nowW = wallClock(), nowM = monoClock()
        return runningApprovals(wall: nowW, mono: nowM).compactMap { a in
            guard let hosts = a.hosts, let keys = a.keys, let why = a.why else { return nil }
            return SecretsBrokerApprovalSnapshot(id: a.id, hosts: hosts, keys: keys, why: why, secondsLeft: Int(a.secondsLeft(wall: nowW, mono: nowM)))
        }
    }

    // MARK: - Policy & Known Hosts

    public func loadPolicy() -> SecretsBrokerPolicy {
        func failClosed(_ err: String) -> SecretsBrokerPolicy {
            var p = SecretsBrokerPolicy.failClosedDefault
            p.sshApprovalMaxMinutes = 0; p.error = err; return p
        }
        guard let raw = try? Data(contentsOf: policyURL) else { return failClosed("policy.json not found or unreadable") }
        guard let json = try? JSONSerialization.jsonObject(with: raw), let dict = json as? [String: Any] else {
            return failClosed("policy.json must be a valid JSON object")
        }
        var p = SecretsBrokerPolicy.failClosedDefault
        var errs: [String] = []

        if let rawHost = dict["host_label"] {
            if let s = rawHost as? String, !Self.clean(s, limit: 40).isEmpty { p.hostLabel = Self.clean(s, limit: 40) }
            else { errs.append("host_label must be a non-empty string") }
        }
        if let rawOp = dict["op_path"] {
            if let s = rawOp as? String { p.opPath = s } else { errs.append("op_path must be a string") }
        }
        if let rawV = dict["allowed_vaults"] {
            if let arr = Self.strictStringList(rawV) { p.allowedVaults = arr }
            else { errs.append("allowed_vaults must be a list of strings"); p.allowedVaults = [] }
        }
        if let rawK = dict["ssh_keys"] {
            if let arr = Self.strictStringList(rawK) { p.sshKeys = arr }
            else { errs.append("ssh_keys must be a list of strings"); p.sshKeys = [] }
        }
        if let rawKS = dict["key_settings"] {
            if let obj = rawKS as? [String: [String: Any]] {
                var parsed: [String: SecretsBrokerPolicy.KeySetting] = [:]
                for (k, v) in obj {
                    let cache = Self.strictNonNegDouble(v["cache_seconds"])
                    let gitOnly = Self.strictBool(v["git_signing_only"]) ?? false
                    parsed[k] = .init(cacheSeconds: cache, gitSigningOnly: gitOnly)
                }
                p.keySettings = parsed
            } else { errs.append("key_settings must be an object mapping key names to objects"); p.keySettings = [:] }
        }
        if let rawCache = dict["approval_cache_seconds"] {
            if let v = Self.strictNonNegDouble(rawCache) { p.approvalCacheSeconds = v }
            else { errs.append("approval_cache_seconds must be a non-negative number"); p.approvalCacheSeconds = 0 }
        }
        if let rawMax = dict["ssh_approval_max_minutes"] {
            if let v = Self.strictNonNegInt(rawMax) { p.sshApprovalMaxMinutes = v }
            else { errs.append("ssh_approval_max_minutes must be a non-negative integer"); p.sshApprovalMaxMinutes = 0 }
        }
        if let rawTimeout = dict["approval_timeout_seconds"] {
            if let v = Self.strictNonNegInt(rawTimeout), (5...600).contains(v) { p.approvalTimeoutSeconds = v }
            else { errs.append("approval_timeout_seconds must be an integer between 5 and 600") }
        }
        if !errs.isEmpty { p.error = errs.joined(separator: "; ") }
        return p
    }

    public func savePolicy(_ policy: SecretsBrokerPolicy) throws {
        try FileManager.default.createDirectory(at: baseDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        _ = chmod(baseDir.path, 0o700)
        var data = try JSONSerialization.data(withJSONObject: policy.toJSONObject(), options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        data.append(0x0a)
        let tmp = baseDir.appending(path: "policy.json.tmp.\(UUID().uuidString)")
        let fd = Darwin.open(tmp.path, O_WRONLY | O_CREAT | O_TRUNC, 0o600)
        guard fd >= 0 else { throw SecretsBrokerError("Could not write policy.json") }
        _ = data.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
        Darwin.close(fd)
        _ = rename(tmp.path, policyURL.path)
        _ = chmod(policyURL.path, 0o600)
        onStateChange?()
    }

    public func listKnownHosts() -> [SecretsBrokerKnownHost] {
        Self.parseKnownHosts(at: knownHostsURL.path)
    }

    public func removeKnownHost(alias: String) throws {
        let existing = (try? String(contentsOf: knownHostsURL, encoding: .utf8)) ?? ""
        let kept = existing.split(separator: "\n", omittingEmptySubsequences: false).filter { line in
            let parts = line.split(whereSeparator: \.isWhitespace)
            guard parts.count >= 3, !parts[0].hasPrefix("#") else { return true }
            return !parts[0].split(separator: ",").contains { String($0) == alias }
        }
        let body = kept.joined(separator: "\n")
        let tmp = baseDir.appending(path: "known_hosts.tmp.\(UUID().uuidString)")
        let fd = Darwin.open(tmp.path, O_WRONLY | O_CREAT | O_TRUNC, 0o600)
        guard fd >= 0 else { throw SecretsBrokerError("Could not write known_hosts") }
        let bytes = Data(body.utf8)
        _ = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
        Darwin.close(fd)
        _ = rename(tmp.path, knownHostsURL.path)
        onStateChange?()
    }

    public func recentAuditEntries(limit: Int = 20) -> [SecretsBrokerAuditEntry] {
        auditLock.lock()
        let text = (try? String(contentsOf: auditURL, encoding: .utf8)) ?? ""
        auditLock.unlock()
        let lines = text.split(separator: "\n").suffix(limit).reversed()
        return lines.enumerated().compactMap { idx, line in
            guard let data = line.data(using: .utf8),
                  let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
            let ts = (obj["ts"] as? String) ?? ""
            let kind = (obj["kind"] as? String) ?? "event"
            let decision = (obj["decision"] as? String) ?? ""
            let host = (obj["host"] as? String) ?? ""
            let detail = obj["detail"] as? String
            let summary: String
            if let refs = obj["refs"] as? [String], !refs.isEmpty { summary = refs.joined(separator: ", ") }
            else if let hosts = obj["hosts"] as? [String], !hosts.isEmpty { summary = hosts.joined(separator: ", ") }
            else if let key = obj["key"] as? String {
                let user = (obj["user"] as? String).map { "\($0)@" } ?? ""
                let dest = (obj["dest"] as? String) ?? (obj["namespace"] as? String).map { "sshsig:\($0)" } ?? ""
                summary = dest.isEmpty ? key : "\(key) → \(user)\(dest)"
            } else { summary = (obj["why"] as? String) ?? (obj["approval"] as? String) ?? kind }
            return SecretsBrokerAuditEntry(id: "\(ts)-\(idx)-\(kind)-\(decision)", ts: ts, kind: kind, decision: decision, host: host, summary: summary, detail: detail)
        }
    }

    // MARK: - Sanitization & Detection Helpers

    public static func clean(_ text: String, limit: Int) -> String {
        let nfc = text.precomposedStringWithCanonicalMapping
        var out = ""
        out.reserveCapacity(min(nfc.count, limit))
        var lastWasSpace = true
        for scalar in nfc.unicodeScalars {
            let cat = scalar.properties.generalCategory
            let strip = cat == .control || cat == .format || cat == .surrogate || cat == .privateUse || cat == .unassigned
                || cat == .nonspacingMark || cat == .spacingMark || cat == .enclosingMark
            if strip || scalar.properties.isWhitespace {
                if !lastWasSpace { out.append(" "); lastWasSpace = true }
            } else {
                out.unicodeScalars.append(scalar); lastWasSpace = false
            }
        }
        let trimmed = out.trimmingCharacters(in: .whitespaces)
        return String(trimmed.prefix(limit))
    }

    public static func resolveOpPath(configured: String = "") -> String? {
        let c = configured.trimmingCharacters(in: .whitespacesAndNewlines)
        if !c.isEmpty {
            let expanded = (c as NSString).expandingTildeInPath
            return FileManager.default.isExecutableFile(atPath: expanded) ? expanded : nil
        }
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let pathDirs = (ProcessInfo.processInfo.environment["PATH"] ?? "").split(separator: ":").map(String.init)
        let candidates = pathDirs.map { "\($0)/op" } + ["/opt/homebrew/bin/op", "/usr/local/bin/op", "\(home)/.local/bin/op"]
        return candidates.first { path in
            guard FileManager.default.isExecutableFile(atPath: path) else { return false }
            let resolved = URL(filePath: path).resolvingSymlinksInPath().lastPathComponent
            return resolved != "op-remote"
        }
    }

    public static func defaultOpRead(opPath: String, ref: String) -> Result<String, SecretsBrokerError> {
        let proc = Process()
        proc.executableURL = URL(filePath: opPath)
        proc.arguments = ["read", "--no-newline", ref]
        let outPipe = Pipe(), errPipe = Pipe()
        proc.standardOutput = outPipe; proc.standardError = errPipe
        do { try proc.run() } catch { return .failure(.init("1Password CLI not found at '\(opPath)'")) }
        let outData = outPipe.fileHandleForReading.readDataToEndOfFile()
        let errData = errPipe.fileHandleForReading.readDataToEndOfFile()
        proc.waitUntilExit()
        if proc.terminationStatus != 0 {
            let errText = String(decoding: errData, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            let lastLine = errText.split(separator: "\n").last.map(String.init) ?? "op exit \(proc.terminationStatus)"
            return .failure(.init(lastLine))
        }
        return .success(String(decoding: outData, as: UTF8.self))
    }

    public static func fingerprint(_ blob: Data) -> String {
        let b64 = Data(SHA256.hash(data: blob)).base64EncodedString().replacingOccurrences(of: "=", with: "")
        return "SHA256:\(b64)"
    }

    // MARK: - Protocol Entrypoints (also testable directly)

    public func processSecretsRequest(_ req: [String: Any], clientFD: Int32 = -1) -> [String: Any] {
        let policy = loadPolicy()
        let host = policy.hostLabel
        let action = req["action"] as? String

        if action == "ping" {
            let active = activeTimedApprovals().map { a -> [String: Any] in
                ["id": a.id, "hosts": a.hosts, "keys": a.keys, "why": a.why, "seconds_left": a.secondsLeft]
            }
            var resp: [String: Any] = ["ok": true, "host_label": host, "approvals": active]
            if let err = policy.error { resp["policy_error"] = err }
            return resp
        }
        if action == "ssh-request" { return handleSSHRequest(req, policy: policy, clientFD: clientFD) }
        if action == "ssh-done" { return handleSSHDone(req, policy: policy) }
        guard action == "read" else { return ["ok": false, "error": "unsupported action: \(action ?? "nil")"] }

        if let err = policy.error, policy.allowedVaults.isEmpty {
            return ["ok": false, "error": "broker policy error (failing closed): \(err)"]
        }
        guard let rawRefs = req["refs"] as? [Any], !rawRefs.isEmpty, rawRefs.count <= Self.maxRefs else {
            return ["ok": false, "error": "refs must be a list of 1-\(Self.maxRefs) op:// references"]
        }
        var refs: [String] = []
        var seen = Set<String>()
        for item in rawRefs {
            guard let ref = item as? String, ref.count <= Self.maxRefLen, Self.matches(Self.refRegex, ref) else {
                return ["ok": false, "error": "not a valid op:// reference: '\(Self.clean(String(describing: item), limit: 120))'"]
            }
            if seen.insert(ref).inserted { refs.append(ref) }
        }
        for ref in refs {
            let vault = String(ref.dropFirst(5).prefix { $0 != "/" })
            if !policy.allowedVaults.contains("*") && !policy.allowedVaults.contains(vault) {
                writeAudit(["kind": "secret", "host": host, "refs": refs, "decision": "blocked-vault", "who": Self.sanitizeWho(req["who"]) as Any])
                return ["ok": false, "error": "vault '\(vault)' is not allowed by the broker policy"]
            }
        }

        let shown = refs.joined(separator: ", ")
        if shown.count > Self.maxSecretsText {
            return ["ok": false, "error": "too many secrets to display in one prompt (\(shown.count) chars > \(Self.maxSecretsText)); split into smaller requests"]
        }

        let seconds = policy.approvalCacheSeconds
        let span = seconds > 0 ? " for \(Self.formatMin(seconds)) min" : ""
        let requester = Self.describe(who: req["who"], why: req["why"] as? String)
        let reason = refs.count == 1
            ? "give \(host) the secret \(refs[0])\(span) (\(requester))"
            : "give \(host) \(refs.count) secrets\(span): \(shown) (\(requester))"

        let (ok, detail) = approve(scope: .secret(refs.sorted()), text: reason, policy: policy, seconds: seconds, clientFD: clientFD)
        writeAudit(["kind": "secret", "host": host, "refs": refs, "decision": ok ? "approved" : "denied", "detail": detail, "who": Self.sanitizeWho(req["who"]) as Any, "why": (req["why"] as? String).map { Self.clean($0, limit: 120) } as Any])
        guard ok else { return ["ok": false, "error": "not approved on the Mac (\(detail))"] }

        let opBin = Self.resolveOpPath(configured: policy.opPath) ?? (policy.opPath.isEmpty ? "op" : (policy.opPath as NSString).expandingTildeInPath)
        var values: [String: String] = [:]
        for ref in refs {
            switch opRead(opBin, ref) {
            case .success(let v): values[ref] = v
            case .failure(let e):
                writeAudit(["kind": "secret", "host": host, "refs": [ref], "decision": "op-error", "detail": e.message])
                return ["ok": false, "error": "op read failed for \(ref): \(e.message)"]
            }
        }
        return ["ok": true, "values": values]
    }

    private func handleSSHRequest(_ req: [String: Any], policy: SecretsBrokerPolicy, clientFD: Int32) -> [String: Any] {
        let host = policy.hostLabel
        if let err = policy.error, policy.sshKeys.isEmpty { return ["ok": false, "error": "broker policy error (failing closed): \(err)"] }
        let longest = policy.sshApprovalMaxMinutes
        guard longest > 0 else { return ["ok": false, "error": "timed SSH approvals are turned off in the broker policy"] }
        guard let minutes = Self.strictNonNegInt(req["minutes"]), (1...longest).contains(minutes) else {
            return ["ok": false, "error": "minutes must be a whole number from 1 to \(longest)"]
        }
        let rawWhy = (req["why"] as? String) ?? ""
        let noQuotes = Self.quoteRegex.stringByReplacingMatches(in: rawWhy, range: NSRange(rawWhy.startIndex..., in: rawWhy), withTemplate: "'")
        let why = Self.clean(noQuotes, limit: 1000)
        guard !why.isEmpty, why.count <= Self.maxWhy else {
            return ["ok": false, "error": "give the reason in one short sentence, at most \(Self.maxWhy) characters"]
        }
        guard let wanted = Self.strictStringList(req["hosts"]), !wanted.isEmpty, wanted.allSatisfy({ $0.count <= 160 }) else {
            return ["ok": false, "error": "list the user@host targets you need"]
        }
        let defaultUser = req["user"] as? String
        if req["user"] != nil, (defaultUser == nil || !Self.matches(Self.userRegex, defaultUser!)) {
            return ["ok": false, "error": "invalid SSH username"]
        }
        var parsed: [(user: String, host: String)] = []
        for entry in wanted {
            let u: String, h: String
            if let idx = entry.lastIndex(of: "@") { u = String(entry[..<idx]); h = String(entry[entry.index(after: idx)...]) }
            else if let du = defaultUser { u = du; h = entry }
            else { return ["ok": false, "error": "specify user@host (e.g. alice@web01) or pass --user"] }
            guard Self.matches(Self.userRegex, u), !h.isEmpty else {
                return ["ok": false, "error": "invalid target '\(Self.clean(entry, limit: 80))'; expected user@host"]
            }
            parsed.append((u, h))
        }
        let listed = listKnownHosts()
        let unknown = parsed.map(\.host).filter { h in !listed.contains { $0.allNames.contains(h) } }
        if !unknown.isEmpty {
            let avail = listed.map(\.alias).reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
            let suffix = avail.isEmpty ? " (broker known_hosts is empty)" : " (listed: \(avail.joined(separator: ", ")))"
            return ["ok": false, "error": "not in the Mac's host list: \(Self.clean(unknown.joined(separator: ", "), limit: 200))\(suffix)"]
        }
        var seenTargets = Set<String>()
        var targets: [(fp: String, canonical: String, user: String)] = []
        for (u, h) in parsed {
            for entry in listed where entry.allNames.contains(h) {
                let k = "\(entry.fingerprint)\u{0}\(u)"
                if seenTargets.insert(k).inserted { targets.append((entry.fingerprint, entry.alias, u)) }
            }
        }
        let displayTargets = targets.map { "\($0.user)@\($0.canonical)" }
        let shown = Self.formatList(displayTargets)
        guard shown.count <= Self.maxHostsText else {
            return ["ok": false, "error": "too many hosts to show in one prompt: ask for fewer at a time"]
        }
        let loginKeys = policy.sshKeys.filter { !(policy.keySettings[$0]?.gitSigningOnly ?? false) }
        guard !loginKeys.isEmpty else { return ["ok": false, "error": "no login SSH keys are configured in policy.json"] }
        let selectedKeys: [String]
        if let rawKeys = req["keys"] {
            guard let reqKeys = Self.strictStringList(rawKeys) else { return ["ok": false, "error": "keys must be a list of SSH key names"] }
            let bad = reqKeys.filter { !loginKeys.contains($0) }
            if !bad.isEmpty {
                return ["ok": false, "error": "SSH key not allowed for login: \(Self.clean(bad.joined(separator: ", "), limit: 120)) (allowed: \(loginKeys.joined(separator: ", ")))"]
            }
            selectedKeys = reqKeys.reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        } else { selectedKeys = loginKeys }

        let keyDesc: String
        if selectedKeys.count == 1 { keyDesc = "SSH key \"\(Self.clean(selectedKeys[0], limit: 60))\"" }
        else {
            let joined = Self.formatList(selectedKeys.map { "\"\(Self.clean($0, limit: 60))\"" })
            guard joined.count <= Self.maxKeysText else { return ["ok": false, "error": "too many SSH keys to show in one prompt: specify --key"] }
            keyDesc = "SSH keys \(joined)"
        }
        let promptText = "let \(host) log into \(shown) with \(keyDesc) for \(minutes) min without asking again. Reason: \u{201c}\(why)\u{201d} (\(Self.describe(who: req["who"], why: nil)))"
        let scopes = Set(selectedKeys.flatMap { key in targets.map { ApprovalScope.login(key: key, hostFP: $0.fp, user: $0.user) } })

        promptLock.lock()
        let (ok, detail) = ask(text: Self.clean(promptText, limit: Self.maxPromptLen), policy: policy, clientFD: clientFD)
        let approval: ActiveApproval? = ok ? keep(scopes: scopes, seconds: Double(minutes * 60), hosts: displayTargets, keys: selectedKeys, why: why) : nil
        promptLock.unlock()

        writeAudit(["kind": "ssh-approval", "host": host, "hosts": displayTargets, "keys": selectedKeys, "minutes": minutes, "decision": ok ? "approved" : "denied", "detail": detail, "approval": approval?.id as Any, "who": Self.sanitizeWho(req["who"]) as Any, "why": why])
        guard let approval else { return ["ok": false, "error": "not approved on the Mac (\(detail))"] }
        return ["ok": true, "id": approval.id, "hosts": displayTargets, "keys": selectedKeys, "minutes": minutes]
    }

    private func handleSSHDone(_ req: [String: Any], policy: SecretsBrokerPolicy) -> [String: Any] {
        guard let id = req["id"] as? String, revokeApproval(id: id) else {
            return ["ok": false, "error": "no running approval with that ID (it may have ended)"]
        }
        return ["ok": true]
    }

    // MARK: - SSH Agent Protocol Parsing (public for tests)

    public static func sshsigNamespace(_ signRequest: Data) -> String? {
        guard let (_, off1) = getSSHString(signRequest, at: 1),
              let (data, _) = getSSHString(signRequest, at: off1),
              data.count >= 10, data.prefix(6) == Data("SSHSIG".utf8),
              let (ns, _) = getSSHString(data, at: 6) else { return nil }
        return String(decoding: ns, as: UTF8.self)
    }

    public static func loginTarget(_ signRequest: Data) -> (hostFingerprint: String, user: String)? {
        guard let (key, off1) = getSSHString(signRequest, at: 1),
              let (data, _) = getSSHString(signRequest, at: off1),
              let (sessionID, o1) = getSSHString(data, at: 0), !sessionID.isEmpty,
              o1 < data.count, data[o1] == ssh2MsgUserauthRequest,
              let (user, o2) = getSSHString(data, at: o1 + 1), !user.isEmpty,
              let (service, o3) = getSSHString(data, at: o2), service == Data("ssh-connection".utf8),
              let (method, o4) = getSSHString(data, at: o3), method == Data("publickey-hostbound-v00@openssh.com".utf8),
              o4 < data.count, data[o4] == 1,
              let (_, o5) = getSSHString(data, at: o4 + 1), // sig alg
              let (signedKey, o6) = getSSHString(data, at: o5), signedKey == key,
              let (hostKey, o7) = getSSHString(data, at: o6), !hostKey.isEmpty,
              o7 == data.count else { return nil }
        return (fingerprint(hostKey), String(decoding: user, as: UTF8.self))
    }

    // MARK: - Approvals Internals

    private func keep(scopes: Set<ApprovalScope>, seconds: TimeInterval, hosts: [String]? = nil, keys: [String]? = nil, why: String? = nil) -> ActiveApproval {
        var bytes = [UInt8](repeating: 0, count: 3)
        _ = SecRandomCopyBytes(kSecRandomDefault, 3, &bytes)
        let id = bytes.map { String(format: "%02x", $0) }.joined()
        let nowW = wallClock(), nowM = monoClock()
        let a = ActiveApproval(id: id, scopes: scopes, hosts: hosts, keys: keys, why: why, startWall: nowW, endWall: nowW + seconds, endMono: nowM + seconds)
        approvalsLock.lock(); approvals[id] = a; approvalsLock.unlock()
        if hosts != nil { onStateChange?() }
        return a
    }

    private func runningApprovals(wall: TimeInterval, mono: TimeInterval) -> [ActiveApproval] {
        approvalsLock.lock(); defer { approvalsLock.unlock() }
        var expired: [String] = []
        for (id, a) in approvals where a.secondsLeft(wall: wall, mono: mono) <= 0 { expired.append(id) }
        for id in expired { approvals.removeValue(forKey: id) }
        return Array(approvals.values)
    }

    private func covering(_ scope: ApprovalScope?, policy: SecretsBrokerPolicy, seconds: TimeInterval) -> ActiveApproval? {
        guard let scope else { return nil }
        let nowW = wallClock(), nowM = monoClock()
        for a in runningApprovals(wall: nowW, mono: nowM) {
            let allowed = (a.hosts != nil) ? (policy.sshApprovalMaxMinutes > 0) : (seconds > 0)
            if allowed && a.scopes.contains(scope) { return a }
        }
        return nil
    }

    private func ask(text: String, policy: SecretsBrokerPolicy, clientFD: Int32) -> (Bool, String) {
        if Self.hungUp(clientFD) { return (false, "requester gone") }
        let res = approver(text, policy.approvalTimeoutSeconds)
        if !res.approved { return res }
        if Self.hungUp(clientFD) { return (false, "requester gone") }
        return (true, "approved")
    }

    private func approve(scope: ApprovalScope?, text: String, policy: SecretsBrokerPolicy, seconds: TimeInterval, clientFD: Int32) -> (Bool, String) {
        if let kept = covering(scope, policy: policy, seconds: seconds) { return (true, "covered by approval \(kept.id)") }
        promptLock.lock(); defer { promptLock.unlock() }
        if let kept = covering(scope, policy: policy, seconds: seconds) { return (true, "covered by approval \(kept.id)") }
        let (ok, detail) = ask(text: Self.clean(text, limit: Self.maxPromptLen), policy: policy, clientFD: clientFD)
        if ok, let scope, seconds > 0 { _ = keep(scopes: [scope], seconds: seconds) }
        return (ok, detail)
    }

    // MARK: - Socket Accept & Connection Handlers

    private func acceptLoop(listenFD: Int32, isAgent: Bool) {
        while isRunning {
            var pfd = pollfd(fd: listenFD, events: Int16(POLLIN), revents: 0)
            let pr = Darwin.poll(&pfd, 1, 150)
            if pr <= 0 { continue }
            let clientFD = Darwin.accept(listenFD, nil, nil)
            if clientFD < 0 { continue }
            var one: Int32 = 1
            setsockopt(clientFD, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                defer { Darwin.close(clientFD) }
                guard let self else { return }
                if isAgent { self.handleAgentConnection(clientFD) } else { self.handleSecretsConnection(clientFD) }
            }
        }
    }

    private func handleSecretsConnection(_ fd: Int32) {
        var tv = timeval(tv_sec: 30, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        var buf = Data()
        var chunk = [UInt8](repeating: 0, count: 4096)
        var tooLarge = false
        while buf.count < 65_536 {
            let n = Darwin.recv(fd, &chunk, min(chunk.count, 65_536 - buf.count), 0)
            if n <= 0 { break }
            buf.append(contentsOf: chunk[0..<n])
            if buf.contains(0x0a) { break }
        }
        if buf.count >= 65_536 && !buf.contains(0x0a) { tooLarge = true }
        tv = timeval(tv_sec: 0, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))

        let resp: [String: Any]
        if tooLarge { resp = ["ok": false, "error": "request too large"] }
        else if let nl = buf.firstIndex(of: 0x0a),
                let obj = (try? JSONSerialization.jsonObject(with: buf.prefix(upTo: nl))) as? [String: Any] {
            resp = processSecretsRequest(obj, clientFD: fd)
        } else if let obj = (try? JSONSerialization.jsonObject(with: buf)) as? [String: Any] {
            resp = processSecretsRequest(obj, clientFD: fd)
        } else {
            resp = ["ok": false, "error": "bad request: invalid JSON"]
        }
        if var out = try? JSONSerialization.data(withJSONObject: resp, options: [.withoutEscapingSlashes]) {
            out.append(0x0a)
            _ = Self.sendAll(fd, out)
        }
    }

    private func handleAgentConnection(_ clientFD: Int32) {
        var upstreamFD: Int32 = -1
        defer { if upstreamFD >= 0 { Darwin.close(upstreamFD) } }
        var allowed: [Data: String] = [:]
        var boundHost: String?
        var forwarded: String?

        func upstreamCall(_ body: Data) -> Data? {
            if upstreamFD < 0 {
                guard let u = Self.connectUnixSocket(at: upstreamAgentPath) else { return nil }
                upstreamFD = u
            }
            guard Self.sendAgentMsg(upstreamFD, body) else { return nil }
            return Self.recvAgentMsg(upstreamFD)
        }

        func filteredIdentities() -> Data? {
            guard let resp = upstreamCall(Data([Self.sshAgentReqIdentities])),
                  resp.count >= 5, resp[0] == Self.sshAgentIdentitiesAnswer else { return nil }
            let wanted = Set(loadPolicy().sshKeys)
            let count = Self.readUInt32BE(resp, at: 1)
            var off = 5
            var kept: [Data] = []
            allowed.removeAll()
            for _ in 0..<count {
                guard let (blob, o1) = Self.getSSHString(resp, at: off),
                      let (comment, o2) = Self.getSSHString(resp, at: o1) else { break }
                off = o2
                let name = String(decoding: comment, as: UTF8.self)
                if wanted.contains(name) {
                    kept.append(Self.putSSHString(blob) + Self.putSSHString(comment))
                    allowed[blob] = name
                }
            }
            var out = Data([Self.sshAgentIdentitiesAnswer])
            out.append(Self.uint32BE(UInt32(kept.count)))
            for k in kept { out.append(k) }
            return out
        }

        while let msg = Self.recvAgentMsg(clientFD), !msg.isEmpty {
            let kind = msg[0]
            if kind == Self.sshAgentReqIdentities {
                _ = Self.sendAgentMsg(clientFD, filteredIdentities() ?? Self.failureMsg)
            } else if kind == Self.sshAgentSignRequest {
                guard let (blob, _) = Self.getSSHString(msg, at: 1) else { _ = Self.sendAgentMsg(clientFD, Self.failureMsg); continue }
                if allowed[blob] == nil { _ = filteredIdentities() }
                let policy = loadPolicy()
                let host = policy.hostLabel
                let wanted = Set(policy.sshKeys)
                guard let name = allowed[blob], wanted.contains(name) else {
                    writeAudit(["kind": "ssh", "host": host, "key": Self.fingerprint(blob), "decision": "blocked-key"])
                    _ = Self.sendAgentMsg(clientFD, Self.failureMsg); continue
                }
                let ks = policy.keySettings[name]
                let ns = Self.sshsigNamespace(msg)
                if ks?.gitSigningOnly == true && ns != "git" {
                    writeAudit(["kind": "ssh", "host": host, "key": name, "dest": boundHost as Any, "namespace": ns as Any, "decision": "blocked-not-git-signing"])
                    _ = Self.sendAgentMsg(clientFD, Self.failureMsg); continue
                }
                let target = Self.loginTarget(msg)
                var dest = boundHost, user: String?
                var scope: ApprovalScope?
                let what: String; var note = ""
                if let ns {
                    scope = .sign(key: name, namespace: ns)
                    what = "sign with SSH key \"\(Self.clean(name, limit: 60))\" (namespace \(Self.clean(ns, limit: 40)))"
                } else if let target {
                    user = target.user; dest = hostName(for: target.hostFingerprint)
                    scope = .login(key: name, hostFP: target.hostFingerprint, user: target.user)
                    what = "use SSH key \"\(Self.clean(name, limit: 60))\" to log into \(Self.clean(target.user, limit: 40))@\(dest!)"
                    note = " (no reason given)"
                } else {
                    scope = nil
                    what = "use SSH key \"\(Self.clean(name, limit: 60))\" on " + (dest.map { "a host it says is \($0)" } ?? "an unknown host")
                    note = " (no reason given)"
                }
                if let fwd = forwarded { scope = nil; note += ", asked from \(fwd)" }
                let seconds = ks?.cacheSeconds ?? policy.approvalCacheSeconds
                let span = (scope != nil && seconds > 0) ? "for \(Self.formatMin(seconds)) min" : "once"
                let (ok, detail) = approve(scope: scope, text: "let \(host) \(what) \(span)\(note)", policy: policy, seconds: seconds, clientFD: clientFD)
                writeAudit(["kind": "ssh", "host": host, "key": name, "dest": dest as Any, "user": user as Any, "confirmed": (ns == nil ? (target != nil) : nil) as Any, "forwarded": forwarded as Any, "namespace": ns as Any, "decision": ok ? "approved" : "denied", "detail": detail])
                let reply = ok ? (upstreamCall(msg) ?? Self.failureMsg) : Self.failureMsg
                _ = Self.sendAgentMsg(clientFD, reply)
            } else if kind == Self.sshAgentExtension {
                if let (ext, o1) = Self.getSSHString(msg, at: 1), ext == Data("session-bind@openssh.com".utf8),
                   let (hostKey, o2) = Self.getSSHString(msg, at: o1),
                   let (_, o3) = Self.getSSHString(msg, at: o2),
                   let (_, o4) = Self.getSSHString(msg, at: o3) {
                    boundHost = hostName(for: Self.fingerprint(hostKey))
                    if o4 < msg.count && msg[o4] != 0 { forwarded = boundHost }
                }
                _ = Self.sendAgentMsg(clientFD, Self.failureMsg)
            } else {
                _ = Self.sendAgentMsg(clientFD, Self.failureMsg)
            }
        }
    }

    // MARK: - Known Hosts, Audit, Low-level POSIX Helpers

    private func hostName(for fp: String) -> String {
        var aliases: [String: String] = [:]
        if let cfg = try? String(contentsOfFile: userSSHConfigPath, encoding: .utf8) {
            var current: [String] = []
            for raw in cfg.split(separator: "\n") {
                let parts = raw.trimmingCharacters(in: .whitespaces).split(maxSplits: 1, whereSeparator: \.isWhitespace)
                guard parts.count == 2 else { continue }
                let k = parts[0].lowercased(), v = String(parts[1]).trimmingCharacters(in: .whitespaces)
                if k == "host" { current = v.split(whereSeparator: \.isWhitespace).map(String.init).filter { !$0.contains("*") } }
                else if k == "hostname", let first = current.first {
                    let cleanVal = v.trimmingCharacters(in: CharacterSet(charactersIn: "\""))
                    if aliases[cleanVal] == nil { aliases[cleanVal] = first }
                }
            }
        }
        var names: [String: String] = [:]
        for e in Self.parseKnownHosts(at: knownHostsURL.path) { if names[e.fingerprint] == nil { names[e.fingerprint] = e.alias } }
        for e in Self.parseKnownHosts(at: userSSHKnownHostsPath) {
            let cleaned = e.allNames.map { h in h.hasPrefix("[") ? String(h.dropFirst().prefix { $0 != "]" }) : h }
            if names[e.fingerprint] == nil { names[e.fingerprint] = cleaned.compactMap { aliases[$0] }.first ?? cleaned.first ?? e.alias }
        }
        return names[fp] ?? (String(fp.prefix(22)) + "...")
    }

    public static func parseKnownHosts(at path: String) -> [SecretsBrokerKnownHost] {
        guard let text = try? String(contentsOfFile: path, encoding: .utf8) else { return [] }
        return text.split(separator: "\n").compactMap { rawLine in
            let parts = rawLine.split(whereSeparator: \.isWhitespace)
            guard parts.count >= 3, let first = parts.first,
                  !first.hasPrefix("|"), !first.hasPrefix("@"), !first.hasPrefix("#"),
                  let blob = Data(base64Encoded: String(parts[2])) else { return nil }
            let names = first.split(separator: ",").map(String.init)
            guard let alias = names.first else { return nil }
            return SecretsBrokerKnownHost(alias: alias, allNames: names, keyType: String(parts[1]), fingerprint: fingerprint(blob), rawLine: String(rawLine))
        }
    }

    private func writeAudit(_ fields: [String: Any]) {
        var entry: [String: Any] = ["ts": ISO8601DateFormatter().string(from: Date())]
        for (k, v) in fields where !(v is NSNull) {
            if case Optional<Any>.none = v { continue }
            if k == "detail", let s = v as? String { entry[k] = Self.clean(s, limit: 200) }
            else if k == "refs", let arr = v as? [String] { entry[k] = arr.prefix(Self.maxRefs).map { Self.clean($0, limit: Self.maxRefLen) } }
            else { entry[k] = v }
        }
        guard var data = try? JSONSerialization.data(withJSONObject: entry, options: [.withoutEscapingSlashes]) else { return }
        data.append(0x0a)
        auditLock.lock(); defer { auditLock.unlock() }
        if maxAuditBytes > 0, let attrs = try? FileManager.default.attributesOfItem(atPath: auditURL.path),
           let sz = attrs[.size] as? Int, sz + data.count > maxAuditBytes {
            _ = rename(auditURL.path, auditURL.path + ".1")
        }
        let fd = Darwin.open(auditURL.path, O_WRONLY | O_CREAT | O_APPEND, 0o600)
        if fd >= 0 {
            _ = data.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
            Darwin.close(fd)
        }
        onStateChange?()
    }

    private static func sanitizeWho(_ raw: Any?) -> [String: Any]? {
        guard let d = raw as? [String: Any] else { return nil }
        var out: [String: Any] = [:]
        if let a = d["agent"] as? String, !a.isEmpty { out["agent"] = clean(a, limit: 60) }
        if let c = d["cmd"] as? String, !c.isEmpty { out["cmd"] = clean(c, limit: 120) }
        if let w = d["cwd"] as? String, !w.isEmpty { out["cwd"] = clean(w, limit: 120) }
        if let p = strictNonNegInt(d["pid"]) { out["pid"] = p }
        return out.isEmpty ? nil : out
    }

    private static func describe(who: Any?, why: String?) -> String {
        let d = (who as? [String: Any]) ?? [:]
        var parts: [String] = []
        if let a = d["agent"] as? String, !a.isEmpty { parts.append(clean(a, limit: 40)) }
        else if let c = d["cmd"] as? String, !c.isEmpty { parts.append(clean(c, limit: 60)) }
        if let w = d["cwd"] as? String, !w.isEmpty { parts.append("in " + clean(w, limit: 60)) }
        var text = parts.isEmpty ? "unknown process" : parts.joined(separator: " ")
        if let why, !why.isEmpty { text += "; reason: " + clean(why, limit: 80) }
        return text
    }

    private static func formatList(_ items: [String]) -> String {
        guard items.count > 1 else { return items.first ?? "" }
        return items.dropLast().joined(separator: ", ") + " and " + items.last!
    }

    private static func formatMin(_ seconds: TimeInterval) -> String {
        let m = seconds / 60.0
        return m.truncatingRemainder(dividingBy: 1) == 0 ? "\(Int(m))" : String(format: "%.1f", m)
    }

    private static func matches(_ regex: NSRegularExpression, _ s: String) -> Bool {
        regex.firstMatch(in: s, range: NSRange(s.startIndex..., in: s)) != nil
    }

    private static func strictBool(_ v: Any?) -> Bool? {
        guard let n = v as? NSNumber, CFGetTypeID(n) == CFBooleanGetTypeID() else { return nil }
        return n.boolValue
    }

    private static func strictNonNegInt(_ v: Any?) -> Int? {
        guard let n = v as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID() else { return nil }
        let d = n.doubleValue
        guard d >= 0, d.rounded() == d, d <= Double(Int.max) else { return nil }
        return Int(d)
    }

    private static func strictNonNegDouble(_ v: Any?) -> Double? {
        guard let n = v as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID() else { return nil }
        let d = n.doubleValue
        return (d.isFinite && d >= 0) ? d : nil
    }

    private static func strictStringList(_ v: Any?) -> [String]? {
        guard let arr = v as? [Any] else { return nil }
        var out: [String] = []
        for item in arr { guard let s = item as? String, !s.isEmpty else { return nil }; out.append(s) }
        return out
    }

    private static func hungUp(_ fd: Int32) -> Bool {
        guard fd >= 0 else { return false }
        var b: UInt8 = 0
        let n = Darwin.recv(fd, &b, 1, MSG_PEEK | MSG_DONTWAIT)
        if n == 0 { return true }
        if n < 0 { return errno != EAGAIN && errno != EWOULDBLOCK }
        return false
    }

    private static func bindUnixSocket(at path: String) throws -> Int32 {
        var addr = sockaddr_un()
        let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
        let bytes = Array(path.utf8)
        guard bytes.count < maxLen else { throw SecretsBrokerError("Socket path too long: \(path)") }
        unlink(path)
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw SecretsBrokerError("socket() failed: \(errno)") }
        addr.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &addr.sun_path) { ptr in
            ptr.copyBytes(from: bytes); ptr[bytes.count] = 0
        }
        let ok = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard ok == 0 else { let e = errno; Darwin.close(fd); throw SecretsBrokerError("bind(\(path)) failed: \(e)") }
        _ = chmod(path, 0o600)
        guard Darwin.listen(fd, 16) == 0 else { let e = errno; Darwin.close(fd); unlink(path); throw SecretsBrokerError("listen() failed: \(e)") }
        return fd
    }

    private static func connectUnixSocket(at path: String) -> Int32? {
        var addr = sockaddr_un()
        let bytes = Array(path.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: addr.sun_path) else { return nil }
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        var one: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        addr.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &addr.sun_path) { ptr in
            ptr.copyBytes(from: bytes); ptr[bytes.count] = 0
        }
        let ok = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        if ok != 0 { Darwin.close(fd); return nil }
        return fd
    }

    private static func recvExact(_ fd: Int32, count: Int) -> Data? {
        var buf = Data(); buf.reserveCapacity(count)
        var tmp = [UInt8](repeating: 0, count: min(count, 8192))
        while buf.count < count {
            let n = Darwin.recv(fd, &tmp, min(tmp.count, count - buf.count), 0)
            if n <= 0 { return nil }
            buf.append(contentsOf: tmp[0..<n])
        }
        return buf
    }

    private static func sendAll(_ fd: Int32, _ data: Data) -> Bool {
        data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return true }
            var sent = 0
            while sent < data.count {
                let n = Darwin.send(fd, base.advanced(by: sent), data.count - sent, 0)
                if n <= 0 { return false }
                sent += n
            }
            return true
        }
    }

    private static func recvAgentMsg(_ fd: Int32) -> Data? {
        guard let hdr = recvExact(fd, count: 4) else { return nil }
        let len = Int(readUInt32BE(hdr, at: 0))
        guard len > 0 && len <= 256 * 1024 else { return nil }
        return recvExact(fd, count: len)
    }

    private static func sendAgentMsg(_ fd: Int32, _ body: Data) -> Bool {
        var framed = uint32BE(UInt32(body.count))
        framed.append(body)
        return sendAll(fd, framed)
    }

    private static func readUInt32BE(_ d: Data, at off: Int) -> UInt32 {
        (UInt32(d[off]) << 24) | (UInt32(d[off + 1]) << 16) | (UInt32(d[off + 2]) << 8) | UInt32(d[off + 3])
    }

    private static func uint32BE(_ v: UInt32) -> Data {
        Data([UInt8((v >> 24) & 0xff), UInt8((v >> 16) & 0xff), UInt8((v >> 8) & 0xff), UInt8(v & 0xff)])
    }

    public static func getSSHString(_ d: Data, at off: Int) -> (Data, Int)? {
        guard off + 4 <= d.count else { return nil }
        let n = Int(readUInt32BE(d, at: off))
        guard off + 4 + n <= d.count else { return nil }
        return (d.subdata(in: (off + 4)..<(off + 4 + n)), off + 4 + n)
    }

    public static func putSSHString(_ b: Data) -> Data {
        var out = uint32BE(UInt32(b.count)); out.append(b); return out
    }
}
