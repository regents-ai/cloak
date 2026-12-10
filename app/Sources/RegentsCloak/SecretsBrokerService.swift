// Cloak Secrets & SSH Broker service — native macOS host controller for `SecretsBroker`.
// Built on the design, security model, and wire protocol of nearai/op-broker (MIT License).
// Credit: https://github.com/nearai/op-broker (Copyright (c) 2026 op-broker contributors).

import AppKit
import CloakChat
import CloakControl
import Foundation
import LocalAuthentication
import Observation

@MainActor
@Observable
final class SecretsBrokerService {
    static let shared = SecretsBrokerService()

    enum TunnelState: Equatable {
        case stopped
        case connecting(String)
        case running(host: String, id: String)
        case retrying(host: String, detail: String)
        case error(String)

        var isActive: Bool {
            switch self {
            case .connecting, .running, .retrying: true
            case .stopped, .error: false
            }
        }
        var badgeTitle: String {
            switch self {
            case .stopped: "Stopped"
            case .connecting: "Connecting…"
            case .running: "Connected"
            case .retrying: "Reconnecting…"
            case .error: "Error"
            }
        }
        var badgeTone: Tone {
            switch self {
            case .stopped: .off
            case .connecting, .retrying: .working
            case .running: .ready
            case .error: .attention
            }
        }
    }

    private static let remoteHostKey = "sh.regents.cloak.secretsBroker.remoteHost"
    private nonisolated static let sshSafeOpts = [
        "-T", "-a", "-x",
        "-o", "BatchMode=yes",
        "-o", "ForwardAgent=no",
        "-o", "ForwardX11=no",
        "-o", "ControlMaster=no",
        "-o", "ControlPath=none",
        "-o", "ControlPersist=no",
        "-o", "PermitLocalCommand=no",
        "-o", "ConnectTimeout=15",
    ]

    let broker: SecretsBroker

    var isRunning = false
    var policy: SecretsBrokerPolicy = .failClosedDefault
    var knownHosts: [SecretsBrokerKnownHost] = []
    var activeApprovals: [SecretsBrokerApprovalSnapshot] = []
    var recentAudit: [SecretsBrokerAuditEntry] = []
    var opCLIPath: String?
    var onePasswordAgentAvailable = false
    var biometricsLabel = "Touch ID / Password"
    var localCLIInstalled = false
    var remoteHost: String { didSet { UserDefaults.standard.set(remoteHost, forKey: Self.remoteHostKey) } }
    var tunnelState: TunnelState = .stopped
    var busyMessage: String?
    var statusMessage: String?
    var errorMessage: String?

    private var tunnelTask: Task<Void, Never>?
    private var tunnelProcess: Process?
    private var profileWatcherTask: Task<Void, Never>?

    private init() {
        self.remoteHost = UserDefaults.standard.string(forKey: Self.remoteHostKey) ?? ""
        var brokerRef: SecretsBroker!
        brokerRef = SecretsBroker(
            approver: Self.nativeBiometricApprove,
            onStateChange: { Task { @MainActor in SecretsBrokerService.shared.refresh() } }
        )
        self.broker = brokerRef
        refresh()
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { SecretsBrokerService.shared.shutdownAll() }
        }
        profileWatcherTask = Task { [weak self] in
            for await allowsCloud in Observations({ AppSettings.standard.securityProfile.allowsAnyCloud }) {
                if !allowsCloud, let self, self.tunnelState.isActive {
                    self.stopTunnel()
                    self.statusMessage = "Remote SSH tunnel stopped because Security Profile switched to Local-only."
                }
            }
        }
    }

    func refresh() {
        isRunning = broker.isRunning
        policy = FileManager.default.fileExists(atPath: broker.policyURL.path) ? broker.loadPolicy() : .starter(hostLabel: remoteHost.isEmpty ? "devbox" : remoteHost)
        knownHosts = broker.listKnownHosts()
        activeApprovals = broker.activeTimedApprovals()
        recentAudit = broker.recentAuditEntries(limit: 16)
        opCLIPath = SecretsBroker.resolveOpPath(configured: policy.opPath)
        onePasswordAgentAvailable = FileManager.default.fileExists(atPath: broker.upstreamAgentPath)
        let home = FileManager.default.homeDirectoryForCurrentUser
        localCLIInstalled = FileManager.default.isExecutableFile(atPath: home.appending(path: ".local/bin/op-remote").path)
            && FileManager.default.isExecutableFile(atPath: home.appending(path: ".local/bin/git-ssh-sign").path)
        let ctx = LAContext()
        var err: NSError?
        if ctx.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &err) {
            biometricsLabel = ctx.biometryType == .touchID ? "Touch ID" : "Biometrics"
        } else if ctx.canEvaluatePolicy(.deviceOwnerAuthentication, error: &err) {
            biometricsLabel = "Login Password"
        } else {
            biometricsLabel = "Unavailable"
        }
    }

    func startBroker() {
        errorMessage = nil; statusMessage = nil
        do {
            try broker.start(starterHostLabel: remoteHost.isEmpty ? "devbox" : remoteHost)
            linkLocalCompatSockets()
            statusMessage = "Broker listening on \(broker.secretsSocketURL.lastPathComponent) & \(broker.agentSocketURL.lastPathComponent)."
            refresh()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func stopBroker() {
        stopTunnel()
        broker.stop()
        statusMessage = "Broker stopped and all in-memory approvals cleared."
        refresh()
    }

    func shutdownAll() {
        stopTunnel()
        broker.stop()
    }

    func savePolicy(_ next: SecretsBrokerPolicy) {
        errorMessage = nil
        do {
            try broker.savePolicy(next)
            refresh()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func revokeAllApprovals() {
        broker.revokeAllApprovals()
        statusMessage = "Revoked all active approvals."
        refresh()
    }

    func revokeApproval(id: String) {
        _ = broker.revokeApproval(id: id)
        refresh()
    }

    func openPolicyInEditor() {
        try? broker.ensureStateFiles(starterHostLabel: remoteHost.isEmpty ? "devbox" : remoteHost)
        NSWorkspace.shared.open(broker.policyURL)
    }

    func openAuditLog() {
        try? broker.ensureStateFiles(starterHostLabel: remoteHost.isEmpty ? "devbox" : remoteHost)
        NSWorkspace.shared.open(broker.auditURL)
    }

    // MARK: - Local & Remote Helper Installation

    private func linkLocalCompatSockets() {
        let fm = FileManager.default
        let opBrokerDir = fm.homeDirectoryForCurrentUser.appending(path: ".op-broker", directoryHint: .isDirectory)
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
            let fm = FileManager.default
            let binDir = fm.homeDirectoryForCurrentUser.appending(path: ".local/bin", directoryHint: .isDirectory)
            try fm.createDirectory(at: binDir, withIntermediateDirectories: true)
            try Self.writeExecutable(Self.opRemoteScript, to: binDir.appending(path: "op-remote"))
            try Self.writeExecutable(Self.gitSSHSignScript, to: binDir.appending(path: "git-ssh-sign"))
            linkLocalCompatSockets()
            statusMessage = "Installed op-remote & git-ssh-sign into ~/.local/bin and linked ~/.op-broker sockets for local agents."
            refresh()
        } catch {
            errorMessage = "Local install failed: \(error.localizedDescription)"
        }
    }

    func installOnRemoteHost(_ rawHost: String) {
        guard AppSettings.standard.securityProfile.allowsAnyCloud else {
            errorMessage = "Remote host install is disabled in Local-only mode."
            return
        }
        let host = rawHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty, !host.hasPrefix("-") else { errorMessage = "Enter a valid SSH host alias from ~/.ssh/config."; return }
        errorMessage = nil; statusMessage = nil; busyMessage = "Installing op-remote on \(host)…"
        let opRemoteB64 = Data(Self.opRemoteScript.utf8).base64EncodedString()
        let gitSignB64 = Data(Self.gitSSHSignScript.utf8).base64EncodedString()
        Task.detached(priority: .userInitiated) {
            let remoteScript = """
            set -eu
            mkdir -p "$HOME/.local/bin" "$HOME/.op-broker"
            chmod 700 "$HOME/.op-broker"
            printf '%s' '\(opRemoteB64)' | base64 -d > "$HOME/.local/bin/op-remote"
            printf '%s' '\(gitSignB64)' | base64 -d > "$HOME/.local/bin/git-ssh-sign"
            chmod 755 "$HOME/.local/bin/op-remote" "$HOME/.local/bin/git-ssh-sign"
            if [ ! -e "$HOME/.local/bin/op" ] || [ -L "$HOME/.local/bin/op" ]; then
              ln -sfn op-remote "$HOME/.local/bin/op"
            fi
            echo "Installed op-remote & git-ssh-sign in $HOME/.local/bin"
            """
            let res = Self.runCommand("/usr/bin/ssh", args: Self.sshSafeOpts + [host, remoteScript], env: Self.tunnelEnv())
            await MainActor.run {
                self.busyMessage = nil
                if res.code == 0 {
                    self.statusMessage = res.stdout.isEmpty ? "Installed op-remote & git-ssh-sign on \(host)." : res.stdout
                } else {
                    self.errorMessage = "Remote install on \(host) failed: \(res.stderr.isEmpty ? "ssh exit \(res.code)" : res.stderr)"
                }
            }
        }
    }

    // MARK: - Pinned Known Hosts (`ssh-keyscan`)

    func addKnownHost(alias rawAlias: String, address rawAddr: String, port rawPort: String, replace: Bool) {
        guard AppSettings.standard.securityProfile.allowsAnyCloud || rawAddr == "127.0.0.1" || rawAddr == "localhost" else {
            errorMessage = "Scanning remote SSH host keys is disabled in Local-only mode."
            return
        }
        let alias = rawAlias.trimmingCharacters(in: .whitespacesAndNewlines)
        let addr = rawAddr.trimmingCharacters(in: .whitespacesAndNewlines)
        let port = rawPort.trimmingCharacters(in: .whitespacesAndNewlines)
        let aliasOK = alias.range(of: #"^[A-Za-z0-9][A-Za-z0-9._-]*$"#, options: .regularExpression) != nil
        guard aliasOK, !addr.isEmpty, !addr.hasPrefix("-") else {
            errorMessage = "Enter a valid host alias (letters/digits/._-) and address."
            return
        }
        if !replace, knownHosts.contains(where: { $0.allNames.contains(alias) }) {
            errorMessage = "'\(alias)' is already pinned. Delete it first or enable Replace."
            return
        }
        errorMessage = nil; statusMessage = nil; busyMessage = "Scanning ED25519 host key for \(alias)…"
        let knownHostsURL = broker.knownHostsURL
        let baseDir = broker.baseDir
        Task.detached(priority: .userInitiated) {
            var args = ["-t", "ed25519"]
            if !port.isEmpty, let p = Int(port), (1...65535).contains(p) { args += ["-p", "\(p)"] }
            args.append(addr)
            let res = Self.runCommand("/usr/bin/ssh-keyscan", args: args, env: nil)
            let matchLine = res.stdout.split(separator: "\n").compactMap { raw -> String? in
                let parts = raw.split(whereSeparator: \.isWhitespace)
                guard parts.count >= 3, !parts[0].hasPrefix("#") else { return nil }
                return ([alias] + parts.dropFirst().map(String.init)).joined(separator: " ")
            }.first
            guard let line = matchLine, let keyBlob = Data(base64Encoded: String(line.split(whereSeparator: \.isWhitespace)[2])) else {
                await MainActor.run {
                    self.busyMessage = nil
                    self.errorMessage = "Could not fetch an ssh-ed25519 host key from \(addr)."
                }
                return
            }
            let fp = SecretsBroker.fingerprint(keyBlob)
            do {
                try FileManager.default.createDirectory(at: baseDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
                var lines = ((try? String(contentsOf: knownHostsURL, encoding: .utf8)) ?? "").split(separator: "\n").map(String.init)
                if replace {
                    lines.removeAll { l in
                        let parts = l.split(whereSeparator: \.isWhitespace)
                        return parts.count >= 3 && !parts[0].hasPrefix("#") && parts[0].split(separator: ",").contains { String($0) == alias }
                    }
                }
                lines.append(line)
                let tmp = baseDir.appending(path: "known_hosts.tmp.\(UUID().uuidString)")
                let fd = Darwin.open(tmp.path, O_WRONLY | O_CREAT | O_TRUNC, 0o600)
                guard fd >= 0 else { throw SecretsBroker.SecretsBrokerError("Could not write known_hosts") }
                let bytes = Data((lines.joined(separator: "\n") + "\n").utf8)
                _ = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
                Darwin.close(fd)
                _ = rename(tmp.path, knownHostsURL.path)
                await MainActor.run {
                    self.busyMessage = nil
                    self.statusMessage = "Pinned \(alias) (\(fp)). Verify this fingerprint against the host."
                    self.refresh()
                }
            } catch {
                await MainActor.run { self.busyMessage = nil; self.errorMessage = error.localizedDescription }
            }
        }
    }

    func removeKnownHost(alias: String) {
        errorMessage = nil
        do { try broker.removeKnownHost(alias: alias); refresh() } catch { errorMessage = error.localizedDescription }
    }

    // MARK: - Hardened Reverse SSH Tunnel (Cloud VMs / Remote Devboxes)

    func startTunnel() {
        guard AppSettings.standard.securityProfile.allowsAnyCloud else {
            errorMessage = "Remote SSH tunnels are disabled in Local-only mode."
            return
        }
        let host = remoteHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty, !host.hasPrefix("-") else {
            errorMessage = "Enter a remote SSH host alias from ~/.ssh/config first."
            return
        }
        if !broker.isRunning { startBroker() }
        guard broker.isRunning else { return }

        stopTunnel()
        errorMessage = nil; statusMessage = nil
        tunnelState = .connecting(host)
        let secretsSock = broker.secretsSocketURL.path
        let agentSock = broker.agentSocketURL.path

        tunnelTask = Task { [weak self] in
            var backoff: UInt64 = 5
            var resolvedRDir: String?
            while !Task.isCancelled {
                guard let self else { break }
                if resolvedRDir == nil {
                    let r = await Task.detached(priority: .utility) {
                        Self.runCommand("/usr/bin/ssh", args: Self.sshSafeOpts + [host, #"mkdir -p "$HOME/.op-broker" && chmod 700 "$HOME/.op-broker" && printf "%s/.op-broker\n" "$HOME""#], env: Self.tunnelEnv())
                    }.value
                    let dir = r.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
                    if r.code != 0 || dir.isEmpty || !dir.hasPrefix("/") {
                        self.tunnelState = .retrying(host: host, detail: "Cannot reach \(host); retrying in \(backoff)s")
                        try? await Task.sleep(for: .seconds(backoff))
                        backoff = min(backoff * 2, 300)
                        continue
                    }
                    resolvedRDir = dir
                }
                guard !Task.isCancelled, let rdir = resolvedRDir else { break }
                let id = "\(Int(Date().timeIntervalSince1970))-\(ProcessInfo.processInfo.processIdentifier)"
                let qRdir = Self.shellQuote(rdir)
                let remoteCmd = "cd -- \(qRdir) && ln -sfn 'secrets-\(id).sock' secrets.sock && ln -sfn 'agent-\(id).sock' ssh-agent.sock && find . -maxdepth 1 -type s ! -name '*-\(id).sock' -delete && { exec sleep infinity 2>/dev/null || while :; do sleep 3600; done; }"
                let args = Self.sshSafeOpts + [
                    "-o", "ExitOnForwardFailure=yes",
                    "-o", "ServerAliveInterval=15",
                    "-o", "ServerAliveCountMax=3",
                    "-R", "\(rdir)/secrets-\(id).sock:\(secretsSock)",
                    "-R", "\(rdir)/agent-\(id).sock:\(agentSock)",
                    host, remoteCmd,
                ]
                let startTime = Date()
                let proc = Process()
                proc.executableURL = URL(filePath: "/usr/bin/ssh")
                proc.arguments = args
                proc.environment = Self.tunnelEnv()
                let errPipe = Pipe()
                proc.standardOutput = FileHandle.nullDevice
                proc.standardError = errPipe
                do {
                    try proc.run()
                    self.tunnelProcess = proc
                    self.tunnelState = .running(host: host, id: id)
                    let exitCode: Int32 = await Task.detached(priority: .utility) { proc.waitUntilExit(); return proc.terminationStatus }.value
                    self.tunnelProcess = nil
                    if Task.isCancelled { break }
                    let ran = Date().timeIntervalSince(startTime)
                    backoff = ran > 120 ? 5 : min(backoff * 2, 300)
                    let errStr = String(decoding: errPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                    let shortErr = errStr.split(separator: "\n").last.map(String.init) ?? "exit \(exitCode)"
                    self.tunnelState = .retrying(host: host, detail: "\(shortErr) · retry in \(backoff)s")
                    try? await Task.sleep(for: .seconds(backoff))
                } catch {
                    self.tunnelProcess = nil
                    self.tunnelState = .error("Failed to launch ssh: \(error.localizedDescription)")
                    break
                }
            }
        }
    }

    func stopTunnel() {
        tunnelTask?.cancel(); tunnelTask = nil
        if let proc = tunnelProcess, proc.isRunning { proc.terminate() }
        tunnelProcess = nil
        tunnelState = .stopped
    }

    // MARK: - Native Touch ID / Login Password Approver (`LAContext`)

    private nonisolated static func nativeBiometricApprove(reason: String, timeoutSeconds: Int) -> (Bool, String) {
        let ctx = LAContext()
        ctx.localizedCancelTitle = "Deny"
        var canErr: NSError?
        guard ctx.canEvaluatePolicy(.deviceOwnerAuthentication, error: &canErr) else {
            return (false, "auth unavailable: \(canErr?.localizedDescription ?? "unknown")")
        }
        let sem = DispatchSemaphore(value: 0)
        final class Box: @unchecked Sendable {
            let lock = NSLock()
            var finished = false
            var ok = false
            var detail = "denied"
            func finish(ok: Bool, detail: String) -> Bool {
                lock.lock(); defer { lock.unlock() }
                guard !finished else { return false }
                finished = true; self.ok = ok; self.detail = detail; return true
            }
        }
        let box = Box()
        ctx.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) { ok, err in
            if box.finish(ok: ok, detail: ok ? "approved" : (err?.localizedDescription ?? "denied")) { sem.signal() }
        }
        let waitRes = sem.wait(timeout: .now() + .seconds(max(5, timeoutSeconds)))
        if waitRes == .timedOut {
            ctx.invalidate()
            _ = box.finish(ok: false, detail: "timeout")
        }
        box.lock.lock(); defer { box.lock.unlock() }
        return (box.ok, box.detail)
    }

    // MARK: - Process & Script Helpers

    private nonisolated static func tunnelEnv() -> [String: String] {
        var env = ProcessInfo.processInfo.environment
        let opAgent = SecretsBroker.defaultUpstreamAgentPath
        if FileManager.default.fileExists(atPath: opAgent) { env["SSH_AUTH_SOCK"] = opAgent }
        return env
    }

    private nonisolated static func shellQuote(_ s: String) -> String {
        "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    private nonisolated static func runCommand(_ path: String, args: [String], env: [String: String]?) -> (code: Int32, stdout: String, stderr: String) {
        let p = Process(); p.executableURL = URL(filePath: path); p.arguments = args
        if let env { p.environment = env }
        let out = Pipe(), err = Pipe(); p.standardOutput = out; p.standardError = err
        do { try p.run() } catch { return (-1, "", error.localizedDescription) }
        let od = out.fileHandleForReading.readDataToEndOfFile(), ed = err.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        return (p.terminationStatus, String(decoding: od, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines),
                String(decoding: ed, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private static func writeExecutable(_ content: String, to url: URL) throws {
        try Data(content.utf8).write(to: url, options: .atomic)
        _ = chmod(url.path, 0o755)
    }

    // MARK: - Embedded MIT-Credited Client Scripts (nearai/op-broker)

    static let agentInstructionsSnippet = """
    <!-- op-broker:begin -->
    ## Credentials and SSH via Cloak Secrets Broker (op-broker)

    This environment does not store 1Password sessions or private SSH keys on disk. Secrets and SSH
    operations are brokered through Cloak via `op-remote` (or `op` on remote hosts) and
    `~/.op-broker/ssh-agent.sock`, and require Touch ID approval on the Mac.

    - Use `op-remote read --reason "<short reason>" "op://Vault/Item/field"` (or `op read` remotely).
    - Prefer `op-remote run --env-file .env --reason "<short reason>" -- <command>` or `op-remote inject`.
    - For multi-command SSH/SCP/rsync, request one timed approval upfront:
      `op-remote ssh-request --reason "<short reason>" --minutes 15 [user@]<host>`
      and revoke early when done: `op-remote ssh-done <id>`.
    - Check connectivity without prompting: `op-remote status`.
    - If a prompt is denied, times out, or the broker is unreachable, stop and inform the user.
    <!-- op-broker:end -->
    """

    static let gitSSHSignScript = """
    #!/bin/sh
    # Wrapper for Git's gpg.ssh.program using Cloak Secrets Broker (inspired by nearai/op-broker, MIT).
    set -eu
    BROKER_DIR="${OP_BROKER_DIR:-$HOME/.op-broker}"
    export SSH_AUTH_SOCK="${OP_REMOTE_AGENT_SOCK:-$BROKER_DIR/ssh-agent.sock}"
    exec ssh-keygen "$@"
    """

    static let opRemoteScript = #"""
    #!/usr/bin/env python3
    """op-remote: 1Password secrets & SSH broker client (adapted from nearai/op-broker, MIT License)."""
    import getpass, json, os, re, socket, subprocess, sys

    BROKER_DIR = os.path.expanduser(os.environ.get("OP_BROKER_DIR", "~/.op-broker"))
    SOCK = os.environ.get("OP_REMOTE_SOCK", os.path.join(BROKER_DIR, "secrets.sock"))
    AGENT_SOCK = os.environ.get("OP_REMOTE_AGENT_SOCK", os.path.join(BROKER_DIR, "ssh-agent.sock"))
    PLACEHOLDER = re.compile(r"\{\{\s*(op://[^}]+?)\s*\}\}")

    def die(msg, code=1):
        sys.stderr.write(f"op-remote: {msg}\n"); sys.exit(code)

    def proc_cmdline(pid):
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as f: return f.read().replace(b"\0", b" ").decode(errors="replace").strip()
        except OSError: return ""

    def who():
        home, cwd = os.path.expanduser("~"), os.getcwd()
        if cwd == home or cwd.startswith(home + "/"): cwd = "~" + cwd[len(home):]
        info = {"pid": os.getpid(), "cwd": cwd, "cmd": proc_cmdline(os.getppid())[:120]}
        if os.environ.get("OP_REMOTE_AGENT"): info["agent"] = os.environ["OP_REMOTE_AGENT"]
        return info

    def req(payload, timeout=180):
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.settimeout(timeout)
        try: s.connect(SOCK)
        except OSError: die("can't reach Cloak broker (broker stopped, tunnel down, or Mac asleep)")
        buf = b""
        try:
            with s:
                s.sendall((json.dumps(payload) + "\n").encode())
                while not buf.endswith(b"\n"):
                    c = s.recv(65536)
                    if not c: break
                    buf += c
        except socket.timeout: die("timed out waiting for Touch ID approval on the Mac")
        if not buf: die("broker closed connection without answering")
        return json.loads(buf)

    def chunk_refs(refs):
        batches, cur, chars = [], [], 0
        for r in refs:
            add = len(r) + (2 if cur else 0)
            if cur and (len(cur) >= 20 or chars + add > 300): batches.append(cur); cur, chars = [r], len(r)
            else: cur.append(r); chars += add
        if cur: batches.append(cur)
        return batches

    def resolve(refs, reason):
        vals, caller = {}, who()
        for b in chunk_refs(refs):
            r = req({"v": 1, "action": "read", "refs": b, "who": caller, "why": reason})
            if not r.get("ok"): die(r.get("error", "request failed"))
            vals.update(r["values"])
        return vals

    def parse(args, valued, flags):
        opts, pos, rest, i = {}, [], None, 0
        while i < len(args):
            a = args[i]
            if a == "--": rest = args[i + 1:]; break
            k, eq, v = a.partition("=")
            if k in valued:
                if not eq:
                    if i + 1 >= len(args): die(f"{a} needs a value", 2)
                    i += 1; v = args[i]
                opts.setdefault(k, []).append(v)
            elif a in flags: opts[a] = True
            elif a.startswith("-") and a != "-": die(f"unknown option {a}", 2)
            else: pos.append(a)
            i += 1
        return opts, pos, rest

    def write_private(path, data):
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
        with os.fdopen(fd, "w") as f: f.write(data)

    def reason_of(opts): return (opts.get("--reason") or [None])[-1] or os.environ.get("OP_REMOTE_REASON")

    def ssh_user(host):
        try:
            r = subprocess.run(["ssh", "-G", "--", host], capture_output=True, text=True, timeout=5)
            for l in r.stdout.splitlines():
                if l.startswith("user "): return l.split(None, 1)[1].strip()
        except OSError: pass
        return getpass.getuser()

    def cmd_read(args):
        opts, pos, _ = parse(args, {"--reason", "-o", "--out-file"}, {"-n", "--no-newline"})
        if len(pos) != 1: die("usage: op read [-n] [-o FILE] [--reason TEXT] op://Vault/Item/field", 2)
        val = resolve([pos[0]], reason_of(opts))[pos[0]]
        out = (opts.get("-o") or opts.get("--out-file") or [None])[-1]
        if out: write_private(out, val)
        else: sys.stdout.write(val if ("-n" in opts or "--no-newline" in opts) else val + "\n")

    def cmd_run(args):
        opts, _, cmd = parse(args, {"--reason", "--env-file"}, {"--no-masking"})
        if not cmd: die("usage: op run [--env-file FILE]... [--reason TEXT] -- COMMAND [ARGS...]", 2)
        env = dict(os.environ)
        for p in opts.get("--env-file", []):
            with open(p) as f:
                for line in f:
                    s = line.strip()
                    if not s or s.startswith("#") or "=" not in s: continue
                    if s.startswith("export "): s = s[7:]
                    k, _, v = s.partition("="); v = v.strip()
                    if len(v) >= 2 and v[0] == v[-1] and v[0] in "'\"": v = v[1:-1]
                    env[k.strip()] = v
        refs = sorted({v for v in env.values() if v.startswith("op://")})
        if refs:
            vals = resolve(refs, reason_of(opts))
            env = {k: vals.get(v, v) for k, v in env.items()}
        os.execvpe(cmd[0], cmd, env)

    def cmd_inject(args):
        opts, _, _ = parse(args, {"--reason", "-i", "--in-file", "-o", "--out-file"}, set())
        src = (opts.get("-i") or opts.get("--in-file") or [None])[-1]
        tpl = open(src).read() if src else sys.stdin.read()
        refs = sorted(set(PLACEHOLDER.findall(tpl)))
        vals = resolve(refs, reason_of(opts)) if refs else {}
        res = PLACEHOLDER.sub(lambda m: vals[m.group(1)], tpl)
        out = (opts.get("-o") or opts.get("--out-file") or [None])[-1]
        if out: write_private(out, res)
        else: sys.stdout.write(res)

    def cmd_ssh_request(args):
        opts, hosts, _ = parse(args, {"--reason", "--minutes", "--user", "--key"}, set())
        reason, mins, duser = reason_of(opts), (opts.get("--minutes") or ["15"])[-1], (opts.get("--user") or [None])[-1]
        if not hosts or not reason or not re.fullmatch("[0-9]{1,4}", mins):
            die("usage: op ssh-request --reason TEXT [--minutes N] [--user USER] [--key KEY]... [USER@]HOST...", 2)
        targets = [h if "@" in h else f"{duser or ssh_user(h)}@{h}" for h in hosts]
        p = {"v": 1, "action": "ssh-request", "hosts": targets, "minutes": int(mins), "who": who(), "why": reason}
        if opts.get("--key"): p["keys"] = opts["--key"]
        r = req(p)
        if not r.get("ok"): die(r.get("error", "request failed"))
        print(f"Approved for {r['minutes']} min (key: {', '.join(r.get('keys', []))}): {', '.join(r['hosts'])}")
        print(f"Run ssh as usual. Revoke early: op ssh-done {r['id']}")

    def cmd_ssh_done(args):
        if len(args) != 1 or args[0].startswith("-"): die("usage: op ssh-done ID", 2)
        r = req({"v": 1, "action": "ssh-done", "id": args[0]}, timeout=10)
        if not r.get("ok"): die(r.get("error", "request failed"))
        print(f"Ended SSH approval {args[0]}")

    def cmd_status(_):
        r = req({"v": 1, "action": "ping"}, timeout=10)
        print(f"secrets: OK, Cloak broker reachable (host label: {r.get('host_label')})")
        if r.get("policy_error"): print(f"policy: WARNING ({r['policy_error']})")
        for a in r.get("approvals") or []:
            print(f"ssh approval {a['id']}: {', '.join(a['hosts'])}; up to {(a['seconds_left']+59)//60} min left; {a['why']}")
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try: s.connect(AGENT_SOCK); print(f"ssh agent: OK ({AGENT_SOCK})")
        except OSError as e: print(f"ssh agent: unreachable ({e})")
        finally: s.close()

    CMDS = {"read": cmd_read, "run": cmd_run, "inject": cmd_inject, "ssh-request": cmd_ssh_request, "ssh-done": cmd_ssh_done, "status": cmd_status}
    if len(sys.argv) < 2 or sys.argv[1] not in CMDS:
        die("supported commands: read, run, inject, ssh-request, ssh-done, status", 2)
    CMDS[sys.argv[1]](sys.argv[2:])
    """#
}
