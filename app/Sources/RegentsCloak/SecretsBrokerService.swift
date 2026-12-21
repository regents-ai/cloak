// Cloak Secrets & SSH Broker service — native macOS host controller for `SecretsBroker`.
// Built on the design, security model, and wire protocol of nearai/op-broker (MIT License).
// Credit: https://github.com/nearai/op-broker (Copyright (c) 2026 op-broker contributors).

import AppKit
import CloakChat
import CloakControl
import Foundation
import LocalAuthentication
import Observation

@MainActor @Observable
final class SecretsBrokerService {
    private static var _shared: SecretsBrokerService?
    static var ifInitialized: SecretsBrokerService? { _shared }
    static var shared: SecretsBrokerService {
        if let existing = _shared { return existing }
        let created = SecretsBrokerService()
        _shared = created
        return created
    }

    enum TunnelState: Equatable {
        case stopped, connecting(String), running(host: String, id: String), retrying(host: String, detail: String), error(String)
        var isActive: Bool { switch self { case .connecting, .running, .retrying: true; case .stopped, .error: false } }
        var badgeTitle: String { switch self { case .stopped: "Stopped"; case .connecting: "Connecting…"; case .running: "SSH running"; case .retrying: "Reconnecting…"; case .error: "Error" } }
        var badgeTone: Tone { switch self { case .stopped: .off; case .connecting, .retrying, .running: .working; case .error: .attention } }
    }

    private static let remoteHostKey = "sh.regents.cloak.secretsBroker.remoteHost"
    private nonisolated static let sshSafeOpts = ["-T", "-a", "-x", "-o", "BatchMode=yes", "-o", "ForwardAgent=no", "-o", "ForwardX11=no", "-o", "ControlMaster=no", "-o", "ControlPath=none", "-o", "ControlPersist=no", "-o", "PermitLocalCommand=no", "-o", "ConnectTimeout=15"]

    let broker: SecretsBroker
    var isRunning = false; var policy: SecretsBrokerPolicy = .failClosedDefault; var knownHosts: [SecretsBrokerKnownHost] = []
    var activeApprovals: [SecretsBrokerApprovalSnapshot] = []; var recentAudit: [SecretsBrokerAuditEntry] = []
    var opCLIPath: String?; var onePasswordAgentAvailable = false; var biometricsLabel = "Touch ID / Password"; var localCLIInstalled = false
    var remoteHost: String { didSet { UserDefaults.standard.set(remoteHost, forKey: Self.remoteHostKey) } }
    var tunnelState: TunnelState = .stopped; var busyMessage: String?; var statusMessage: String?; var errorMessage: String?
    private var tunnelTask: Task<Void, Never>?
    private var tunnelProcess: Process?
    private var profileWatcherTask: Task<Void, Never>?
    @ObservationIgnored private var refreshTask: Task<Void, Never>?
    @ObservationIgnored private var refreshGeneration: UInt64 = 0
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @ObservationIgnored private var breakUIFrozen = false
    #endif

    private var remoteAllowed: Bool { AppSettings.standard.effectiveSecurityProfile.allowsCloudIntegrations }

    private func remoteRefusalMessage(for action: String) -> String {
        AppSettings.standard.offlineSessionEnforced
            ? "\(action) is disabled while Offline Session is enabled."
            : "\(action) requires \(SecurityProfile.privateCloud.title) in Settings → General."
    }

    private init() {
        self.remoteHost = UserDefaults.standard.string(forKey: Self.remoteHostKey) ?? ""
        self.broker = SecretsBroker(approver: Self.nativeBiometricApprove, onStateChange: { Task { @MainActor in SecretsBrokerService.ifInitialized?.refresh() } })
        Task { @MainActor [weak self] in self?.refresh() }
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { _ in MainActor.assumeIsolated { SecretsBrokerService.ifInitialized?.shutdownAll() } }
        profileWatcherTask = Task { [weak self] in
            for await (allowsIntegrations, offline) in Observations({
                (AppSettings.standard.securityProfile.allowsCloudIntegrations, AppSettings.standard.offlineSessionEnforced)
            }) {
                if (!allowsIntegrations || offline), let self {
                    self.broker.revokeAllApprovals()
                    if self.tunnelState.isActive {
                        self.stopTunnel()
                        self.statusMessage = offline
                            ? "Remote SSH tunnel stopped because Offline Session was enabled."
                            : "Remote SSH tunnel stopped because Security Profile restricts cloud integrations."
                    }
                }
            }
        }
    }

    private struct RefreshSnapshot: Sendable {
        let isRunning: Bool
        let policy: SecretsBrokerPolicy
        let knownHosts: [SecretsBrokerKnownHost]
        let activeApprovals: [SecretsBrokerApprovalSnapshot]
        let recentAudit: [SecretsBrokerAuditEntry]
        let opCLIPath: String?
        let onePasswordAgentAvailable: Bool
        let localCLIInstalled: Bool
        let biometricsLabel: String
    }

    func refresh() {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if breakUIFrozen { return }
        #endif
        refreshGeneration &+= 1
        let gen = refreshGeneration
        let broker = self.broker
        let fallbackHostLabel = remoteHost.isEmpty ? "devbox" : remoteHost
        refreshTask?.cancel()
        refreshTask = Task { [weak self] in
            let snap = await Task.detached(priority: .userInitiated) {
                let fm = FileManager.default
                let policy = fm.fileExists(atPath: broker.policyURL.path)
                    ? broker.loadPolicy()
                    : .starter(hostLabel: fallbackHostLabel)
                let home = fm.homeDirectoryForCurrentUser
                let ctx = LAContext()
                var err: NSError?
                let bio: String
                if ctx.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &err) {
                    bio = ctx.biometryType == .touchID ? "Touch ID" : "Biometrics"
                } else if ctx.canEvaluatePolicy(.deviceOwnerAuthentication, error: &err) {
                    bio = "Login Password"
                } else {
                    bio = "Unavailable"
                }
                return RefreshSnapshot(
                    isRunning: broker.isRunning,
                    policy: policy,
                    knownHosts: broker.listKnownHosts(),
                    activeApprovals: broker.activeTimedApprovals(),
                    recentAudit: broker.recentAuditEntries(limit: 16),
                    opCLIPath: SecretsBroker.resolveOpPath(configured: policy.opPath),
                    onePasswordAgentAvailable: fm.fileExists(atPath: broker.upstreamAgentPath),
                    localCLIInstalled: fm.isExecutableFile(atPath: home.appending(path: ".local/bin/op-remote").path)
                        && fm.isExecutableFile(atPath: home.appending(path: ".local/bin/git-ssh-sign").path),
                    biometricsLabel: bio
                )
            }.value
            guard !Task.isCancelled, let self, self.refreshGeneration == gen else { return }
            self.isRunning = snap.isRunning
            self.policy = snap.policy
            self.knownHosts = snap.knownHosts
            self.activeApprovals = snap.activeApprovals
            self.recentAudit = snap.recentAudit
            self.opCLIPath = snap.opCLIPath
            self.onePasswordAgentAvailable = snap.onePasswordAgentAvailable
            self.localCLIInstalled = snap.localCLIInstalled
            self.biometricsLabel = snap.biometricsLabel
        }
    }

    func startBroker() {
        errorMessage = nil; statusMessage = nil
        do {
            try broker.start(starterHostLabel: remoteHost.isEmpty ? "devbox" : remoteHost); linkLocalCompatSockets()
            statusMessage = "Broker listening on \(broker.secretsSocketURL.lastPathComponent) & \(broker.agentSocketURL.lastPathComponent)."; refresh()
        } catch { errorMessage = error.localizedDescription }
    }
    func stopBroker() { stopTunnel(); broker.stop(); statusMessage = "Broker stopped and all in-memory approvals cleared."; refresh() }
    func shutdownAll() { stopTunnel(); broker.stop() }
    func savePolicy(_ next: SecretsBrokerPolicy) { errorMessage = nil; do { try broker.savePolicy(next); refresh() } catch { errorMessage = error.localizedDescription } }
    func revokeAllApprovals() { broker.revokeAllApprovals(); statusMessage = "Revoked all active approvals."; refresh() }
    func revokeApproval(id: String) { _ = broker.revokeApproval(id: id); refresh() }
    func openPolicyInEditor() { openStateFile(broker.policyURL) }
    func openAuditLog() { openStateFile(broker.auditURL) }

    private func openStateFile(_ url: URL) {
        errorMessage = nil
        do {
            try broker.ensureStateFiles(starterHostLabel: remoteHost.isEmpty ? "devbox" : remoteHost)
            NSWorkspace.shared.open(url)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private static func isValidSSHArg(_ value: String) -> Bool {
        !value.isEmpty
            && !value.hasPrefix("-")
            && !value.contains(where: { $0.isWhitespace || $0.isNewline })
            && !value.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7f })
    }

    private func linkLocalCompatSockets() {
        let fm = FileManager.default, opBrokerDir = fm.homeDirectoryForCurrentUser.appending(path: ".op-broker", directoryHint: .isDirectory)
        guard (try? Places.rejectSymlinkPath(opBrokerDir)) != nil else { return }
        try? fm.createDirectory(at: opBrokerDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        _ = chmod(opBrokerDir.path, 0o700)
        for (linkName, target) in [("secrets.sock", broker.secretsSocketURL.path), ("ssh-agent.sock", broker.agentSocketURL.path)] {
            let linkURL = opBrokerDir.appending(path: linkName)
            try? fm.removeItem(at: linkURL)
            try? fm.createSymbolicLink(atPath: linkURL.path, withDestinationPath: target)
        }
    }

    func installLocalCLI() {
        errorMessage = nil; statusMessage = nil
        do {
            let fm = FileManager.default, binDir = fm.homeDirectoryForCurrentUser.appending(path: ".local/bin", directoryHint: .isDirectory)
            try Places.rejectSymlinkPath(binDir)
            try fm.createDirectory(at: binDir, withIntermediateDirectories: true)
            let scripts = try SecretsBroker.clientScripts()
            try Self.writeExecutable(scripts.opRemote, to: binDir.appending(path: "op-remote"))
            try Self.writeExecutable(scripts.gitSshSign, to: binDir.appending(path: "git-ssh-sign"))
            linkLocalCompatSockets()
            statusMessage = "Installed op-remote & git-ssh-sign into ~/.local/bin and linked ~/.op-broker sockets for local agents."
            refresh()
        } catch { errorMessage = "Local install failed: \(error.localizedDescription)" }
    }

    func installOnRemoteHost(_ rawHost: String) {
        guard busyMessage == nil else { return }
        guard remoteAllowed else { errorMessage = remoteRefusalMessage(for: "Remote host install"); return }
        let host = rawHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.isValidSSHArg(host) else {
            errorMessage = "Enter a valid SSH host alias from ~/.ssh/config."
            return
        }
        let scripts: SecretsBroker.ClientScripts
        do { scripts = try SecretsBroker.clientScripts() }
        catch { errorMessage = "Remote install aborted: \(error.localizedDescription)"; return }
        errorMessage = nil; statusMessage = nil; busyMessage = "Installing op-remote on \(host)…"
        let opRemoteB64 = Data(scripts.opRemote.utf8).base64EncodedString(), gitSignB64 = Data(scripts.gitSshSign.utf8).base64EncodedString()
        let upstreamAgent = broker.upstreamAgentPath
        Task.detached(priority: .userInitiated) {
            let remoteScript = """
            set -eu
            mkdir -p "$HOME/.local/bin" "$HOME/.op-broker"
            chmod 700 "$HOME/.op-broker"
            printf '%s' '\(opRemoteB64)' | base64 -d > "$HOME/.local/bin/op-remote"
            printf '%s' '\(gitSignB64)' | base64 -d > "$HOME/.local/bin/git-ssh-sign"
            chmod 755 "$HOME/.local/bin/op-remote" "$HOME/.local/bin/git-ssh-sign"
            if [ ! -e "$HOME/.local/bin/op" ] || [ -L "$HOME/.local/bin/op" ]; then ln -sfn op-remote "$HOME/.local/bin/op"; fi
            echo "Installed op-remote & git-ssh-sign in $HOME/.local/bin"
            """
            let res = Self.runCommand("/usr/bin/ssh", args: Self.sshSafeOpts + [host, remoteScript], env: Self.tunnelEnv(upstreamAgentPath: upstreamAgent))
            await MainActor.run {
                self.busyMessage = nil
                if res.code == 0 { self.statusMessage = res.stdout.isEmpty ? "Installed op-remote & git-ssh-sign on \(host)." : res.stdout }
                else { self.errorMessage = "Remote install on \(host) failed: \(res.stderr.isEmpty ? "ssh exit \(res.code)" : res.stderr)" }
            }
        }
    }

    func addKnownHost(alias rawAlias: String, address rawAddr: String, port rawPort: String, replace: Bool, onSuccess: (@MainActor @Sendable () -> Void)? = nil) {
        guard busyMessage == nil else { return }
        let alias = rawAlias.trimmingCharacters(in: .whitespacesAndNewlines)
        let addr = rawAddr.trimmingCharacters(in: .whitespacesAndNewlines)
        let port = rawPort.trimmingCharacters(in: .whitespacesAndNewlines)
        guard remoteAllowed || ["127.0.0.1", "localhost", "::1"].contains(addr.lowercased()) else {
            errorMessage = remoteRefusalMessage(for: "Scanning remote SSH host keys")
            return
        }
        guard alias.range(of: #"^[A-Za-z0-9][A-Za-z0-9._-]*$"#, options: .regularExpression) != nil,
              Self.isValidSSHArg(addr) else {
            errorMessage = "Enter a valid host alias (letters/digits/._-) and address."
            return
        }
        let parsedPort: Int?
        if port.isEmpty {
            parsedPort = nil
        } else if let p = Int(port), (1...65535).contains(p) {
            parsedPort = p
        } else {
            errorMessage = "Enter a valid TCP port between 1 and 65535."
            return
        }
        if !replace, knownHosts.contains(where: { $0.allNames.contains(alias) }) { errorMessage = "'\(alias)' is already pinned. Delete it first or enable Replace."; return }
        errorMessage = nil; statusMessage = nil; busyMessage = "Scanning ED25519 host key for \(alias)…"
        let broker = self.broker
        Task.detached(priority: .userInitiated) {
            var args = ["-T", "10", "-t", "ed25519"]
            if let parsedPort { args += ["-p", "\(parsedPort)"] }
            args.append(addr)
            let res = Self.runCommand("/usr/bin/ssh-keyscan", args: args, env: nil)
            let matchLine = res.stdout.split(separator: "\n").compactMap { raw -> String? in
                let parts = raw.split(whereSeparator: \.isWhitespace)
                guard parts.count >= 3, !parts[0].hasPrefix("#"), parts[1] == "ssh-ed25519" else { return nil }
                return ([alias] + parts.dropFirst().map(String.init)).joined(separator: " ")
            }.first
            guard let line = matchLine, let keyBlob = Data(base64Encoded: String(line.split(whereSeparator: \.isWhitespace)[2])) else {
                await MainActor.run { self.busyMessage = nil; self.errorMessage = "Could not fetch an ssh-ed25519 host key from \(addr)." }; return
            }
            let fp = SecretsBroker.fingerprint(keyBlob)
            do {
                try broker.addKnownHostLine(alias: alias, line: line, replace: replace)
                await MainActor.run { self.busyMessage = nil; self.statusMessage = "Pinned \(alias) (\(fp)). Verify this fingerprint against the host."; onSuccess?(); self.refresh() }
            } catch { await MainActor.run { self.busyMessage = nil; self.errorMessage = error.localizedDescription } }
        }
    }

    func removeKnownHost(alias: String) { errorMessage = nil; do { try broker.removeKnownHost(alias: alias); refresh() } catch { errorMessage = error.localizedDescription } }

    func startTunnel() {
        guard remoteAllowed else { errorMessage = remoteRefusalMessage(for: "Remote SSH tunnels"); return }
        let host = remoteHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.isValidSSHArg(host) else {
            errorMessage = "Enter a remote SSH host alias from ~/.ssh/config first."
            return
        }
        if !broker.isRunning { startBroker() }
        guard broker.isRunning else { return }
        stopTunnel(); errorMessage = nil; statusMessage = nil; tunnelState = .connecting(host)
        let secretsSock = broker.secretsSocketURL.path, agentSock = broker.agentSocketURL.path
        let upstreamAgent = broker.upstreamAgentPath
        tunnelTask = Task { [weak self] in
            var backoff: UInt64 = 5, resolvedRDir: String?
            while !Task.isCancelled {
                guard let self else { break }
                if resolvedRDir == nil {
                    let r = await Task.detached(priority: .utility) { Self.runCommand("/usr/bin/ssh", args: Self.sshSafeOpts + [host, #"mkdir -p "$HOME/.op-broker" && chmod 700 "$HOME/.op-broker" && printf "%s/.op-broker\n" "$HOME""#], env: Self.tunnelEnv(upstreamAgentPath: upstreamAgent)) }.value
                    if Task.isCancelled { break }
                    let dir = r.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
                    if r.code != 0 || dir.isEmpty || !dir.hasPrefix("/") || dir.contains(":") || dir.contains(where: { $0.isWhitespace || $0.isNewline }) {
                        self.tunnelState = .retrying(host: host, detail: "Cannot reach \(host); retrying in \(backoff)s")
                        try? await Task.sleep(for: .seconds(backoff)); backoff = min(backoff * 2, 300); continue
                    }
                    resolvedRDir = dir
                }
                guard let rdir = resolvedRDir else { break }
                let id = "\(Int(Date().timeIntervalSince1970))-\(ProcessInfo.processInfo.processIdentifier)", qRdir = Self.shellQuote(rdir)
                let remoteCmd = "cd -- \(qRdir) && ln -sfn 'secrets-\(id).sock' secrets.sock && ln -sfn 'agent-\(id).sock' ssh-agent.sock && find . -maxdepth 1 -type s ! -name '*-\(id).sock' -delete && { exec sleep infinity 2>/dev/null || while :; do sleep 3600; done; }"
                let args = Self.sshSafeOpts + ["-o", "ExitOnForwardFailure=yes", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3", "-R", "\(rdir)/secrets-\(id).sock:\(secretsSock)", "-R", "\(rdir)/agent-\(id).sock:\(agentSock)", host, remoteCmd]
                let startTime = Date(), proc = Process(), errPipe = Pipe(), errTail = BoundedStderrBuffer()
                proc.executableURL = URL(filePath: "/usr/bin/ssh"); proc.arguments = args; proc.environment = Self.tunnelEnv(upstreamAgentPath: upstreamAgent)
                proc.standardInput = FileHandle.nullDevice; proc.standardOutput = FileHandle.nullDevice; proc.standardError = errPipe
                do {
                    try proc.run(); self.tunnelProcess = proc; self.tunnelState = .running(host: host, id: id)
                    let readHandle = errPipe.fileHandleForReading
                    let exitCode: Int32 = await withTaskCancellationHandler {
                        await withCheckedContinuation { continuation in
                            DispatchQueue.global(qos: .utility).async {
                                continuation.resume(returning: Self.waitForTunnelExit(proc, stderr: readHandle, into: errTail))
                            }
                        }
                    } onCancel: {
                        if proc.isRunning { proc.terminate() }
                    }
                    if Task.isCancelled || self.tunnelProcess !== proc { break }
                    self.tunnelProcess = nil
                    backoff = Date().timeIntervalSince(startTime) > 120 ? 5 : min(backoff * 2, 300)
                    let errStr = errTail.string().trimmingCharacters(in: .whitespacesAndNewlines)
                    self.tunnelState = .retrying(host: host, detail: "\(errStr.split(separator: "\n").last.map(String.init) ?? "exit \(exitCode)") · retry in \(backoff)s")
                    try? await Task.sleep(for: .seconds(backoff))
                } catch {
                    try? errPipe.fileHandleForReading.close()
                    guard !Task.isCancelled else { break }
                    self.tunnelProcess = nil; self.tunnelState = .error("Failed to launch ssh: \(error.localizedDescription)"); break
                }
            }
        }
    }

    func stopTunnel() { tunnelTask?.cancel(); tunnelTask = nil; if let proc = tunnelProcess, proc.isRunning { proc.terminate() }; tunnelProcess = nil; tunnelState = .stopped }

    private nonisolated static func biometricFailureDetail(_ error: Error?) -> String {
        guard let laError = error as? LAError else { return error?.localizedDescription ?? "denied" }
        switch laError.code {
        case .userCancel, .appCancel, .systemCancel: return "cancelled by user"
        case .biometryLockout: return "biometry locked; unlock this Mac to retry"
        case .passcodeNotSet: return "Mac login password not set"
        default: return laError.localizedDescription
        }
    }

    private nonisolated static func nativeBiometricApprove(reason: String, timeoutSeconds: Int) -> (Bool, String) {
        let ctx = LAContext(); ctx.localizedCancelTitle = "Deny"; var canErr: NSError?
        guard ctx.canEvaluatePolicy(.deviceOwnerAuthentication, error: &canErr) else { return (false, "auth unavailable: \(biometricFailureDetail(canErr))") }
        let sem = DispatchSemaphore(value: 0)
        final class Box: @unchecked Sendable {
            let lock = NSLock(); var finished = false, ok = false, detail = "denied"
            func finish(ok: Bool, detail: String) -> Bool { lock.lock(); defer { lock.unlock() }; guard !finished else { return false }; finished = true; self.ok = ok; self.detail = detail; return true }
        }
        let box = Box()
        ctx.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) { ok, err in if box.finish(ok: ok, detail: ok ? "approved" : biometricFailureDetail(err)) { sem.signal() } }
        if sem.wait(timeout: .now() + .seconds(max(5, timeoutSeconds))) == .timedOut { ctx.invalidate(); _ = box.finish(ok: false, detail: "timeout") }
        box.lock.lock(); defer { box.lock.unlock() }; return (box.ok, box.detail)
    }

    private nonisolated static func tunnelEnv(upstreamAgentPath: String = SecretsBroker.defaultUpstreamAgentPath) -> [String: String] {
        var env = ProcessInfo.processInfo.environment
        if !upstreamAgentPath.isEmpty, FileManager.default.fileExists(atPath: upstreamAgentPath) {
            env["SSH_AUTH_SOCK"] = upstreamAgentPath
        }
        return env
    }
    private nonisolated static func shellQuote(_ s: String) -> String { "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'" }
    private nonisolated static func drainStderr(_ readHandle: FileHandle, into buffer: BoundedStderrBuffer) -> DispatchGroup {
        let group = DispatchGroup()
        group.enter()
        DispatchQueue.global(qos: .utility).async {
            while let chunk = try? readHandle.read(upToCount: 4_096), !chunk.isEmpty {
                buffer.append(chunk)
            }
            group.leave()
        }
        return group
    }
    private nonisolated static func waitForTunnelExit(_ proc: Process, stderr readHandle: FileHandle, into errTail: BoundedStderrBuffer) -> Int32 {
        let drainGroup = drainStderr(readHandle, into: errTail)
        proc.waitUntilExit()
        _ = drainGroup.wait(timeout: .now() + .seconds(2))
        try? readHandle.close()
        return proc.terminationStatus
    }
    private nonisolated static func runCommand(_ path: String, args: [String], env: [String: String]?) -> (code: Int32, stdout: String, stderr: String) {
        let p = Process(); p.executableURL = URL(filePath: path); p.arguments = args; if let env { p.environment = env }
        let out = Pipe(), err = Pipe(); p.standardInput = FileHandle.nullDevice; p.standardOutput = out; p.standardError = err
        do { try p.run() } catch { return (-1, "", error.localizedDescription) }
        let errBox = BoundedStderrBuffer(), group = drainStderr(err.fileHandleForReading, into: errBox)
        let od = out.fileHandleForReading.readDataToEndOfFile()
        group.wait(); p.waitUntilExit()
        return (p.terminationStatus, String(decoding: od, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines), errBox.string().trimmingCharacters(in: .whitespacesAndNewlines))
    }
    private static func writeExecutable(_ content: String, to url: URL) throws {
        try Places.rejectSymlinkPath(url)
        try Places.writeOwnerOnlyAtomically(Data(content.utf8), to: url)
        _ = chmod(url.path, 0o755)
    }

    // MARK: - Single-Source Client Scripts (loaded from `cloak-core` via FFI)

    nonisolated static var agentInstructionsSnippet: String { (try? SecretsBroker.clientScripts())?.agentInstructions ?? "" }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    static func breakUIInstance(
        isRunning: Bool, policy: SecretsBrokerPolicy, knownHosts: [SecretsBrokerKnownHost],
        activeApprovals: [SecretsBrokerApprovalSnapshot], recentAudit: [SecretsBrokerAuditEntry],
        opCLIPath: String?, onePasswordAgentAvailable: Bool, localCLIInstalled: Bool,
        remoteHost: String, tunnelState: TunnelState, statusMessage: String?, errorMessage: String?
    ) -> SecretsBrokerService {
        let s = SecretsBrokerService(breakUIFrozen: true, remoteHost: remoteHost)
        s.isRunning = isRunning; s.policy = policy; s.knownHosts = knownHosts; s.activeApprovals = activeApprovals
        s.recentAudit = recentAudit; s.opCLIPath = opCLIPath; s.onePasswordAgentAvailable = onePasswordAgentAvailable
        s.localCLIInstalled = localCLIInstalled; s.tunnelState = tunnelState; s.statusMessage = statusMessage; s.errorMessage = errorMessage
        return s
    }

    private init(breakUIFrozen: Bool, remoteHost: String) {
        self.breakUIFrozen = breakUIFrozen
        self.remoteHost = remoteHost
        self.broker = SecretsBroker(approver: { _, _ in (false, "break-ui") }, onStateChange: {})
    }
    #endif
}

private final class BoundedStderrBuffer: @unchecked Sendable {
    private let lock = NSLock(), maxBytes = 16_384
    private var data = Data()
    func append(_ chunk: Data) {
        guard !chunk.isEmpty else { return }
        lock.lock(); defer { lock.unlock() }
        data.append(chunk)
        if data.count > maxBytes { data.removeFirst(data.count - maxBytes) }
    }
    func string() -> String {
        lock.lock(); defer { lock.unlock() }
        return String(decoding: data, as: UTF8.self)
    }
}
