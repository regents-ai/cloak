import CloakChat
import Darwin
import Foundation
import Synchronization
import Testing

@Suite("SecretsBroker (nearai/op-broker native port)")
struct SecretsBrokerTests {
    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-sb-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private func buildHostboundSignRequest(keyBlob: Data, hostKey: Data, user: String) -> Data {
        var data = Data()
        data.append(SecretsBroker.putSSHString(Data("sess123".utf8)))
        data.append(50) // SSH2_MSG_USERAUTH_REQUEST
        data.append(SecretsBroker.putSSHString(Data(user.utf8)))
        data.append(SecretsBroker.putSSHString(Data("ssh-connection".utf8)))
        data.append(SecretsBroker.putSSHString(Data("publickey-hostbound-v00@openssh.com".utf8)))
        data.append(1)
        data.append(SecretsBroker.putSSHString(Data("ssh-ed25519".utf8)))
        data.append(SecretsBroker.putSSHString(keyBlob))
        data.append(SecretsBroker.putSSHString(hostKey))
        var msg = Data([13]) // SSH_AGENTC_SIGN_REQUEST
        msg.append(SecretsBroker.putSSHString(keyBlob))
        msg.append(SecretsBroker.putSSHString(data))
        msg.append(Data([0, 0, 0, 0]))
        return msg
    }

    private func buildSSHSigSignRequest(keyBlob: Data, namespace: String) -> Data {
        var data = Data("SSHSIG".utf8)
        data.append(SecretsBroker.putSSHString(Data(namespace.utf8)))
        data.append(SecretsBroker.putSSHString(Data()))
        data.append(SecretsBroker.putSSHString(Data("sha512".utf8)))
        data.append(SecretsBroker.putSSHString(Data(repeating: 0xab, count: 64)))
        var msg = Data([13])
        msg.append(SecretsBroker.putSSHString(keyBlob))
        msg.append(SecretsBroker.putSSHString(data))
        msg.append(Data([0, 0, 0, 0]))
        return msg
    }

    private func startMockUpstreamAgent(at path: String, identities: [(Data, String)]) -> (listenFD: Int32, stop: @Sendable () -> Void) {
        unlink(path)
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        withUnsafeMutableBytes(of: &addr.sun_path) { ptr in ptr.copyBytes(from: bytes); ptr[bytes.count] = 0 }
        _ = withUnsafePointer(to: &addr) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }
        _ = Darwin.listen(fd, 8)
        let running = Mutex(true)
        DispatchQueue.global(qos: .utility).async {
            while running.withLock({ $0 }) {
                var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                if Darwin.poll(&pfd, 1, 50) <= 0 { continue }
                let c = Darwin.accept(fd, nil, nil)
                guard c >= 0 else { continue }
                DispatchQueue.global().async {
                    defer { Darwin.close(c) }
                    while true {
                        var hdr = [UInt8](repeating: 0, count: 4)
                        if Darwin.recv(c, &hdr, 4, MSG_WAITALL) != 4 { break }
                        let len = Int((UInt32(hdr[0]) << 24) | (UInt32(hdr[1]) << 16) | (UInt32(hdr[2]) << 8) | UInt32(hdr[3]))
                        var body = [UInt8](repeating: 0, count: len)
                        if Darwin.recv(c, &body, len, MSG_WAITALL) != len { break }
                        var reply: Data
                        if body[0] == 11 {
                            reply = Data([12])
                            var cnt = UInt32(identities.count).bigEndian
                            withUnsafeBytes(of: &cnt) { reply.append(contentsOf: $0) }
                            for (blob, name) in identities {
                                reply.append(SecretsBroker.putSSHString(blob))
                                reply.append(SecretsBroker.putSSHString(Data(name.utf8)))
                            }
                        } else if body[0] == 13 {
                            reply = Data([14]) + SecretsBroker.putSSHString(Data("MOCK_SIG".utf8))
                        } else { reply = Data([5]) }
                        var rlen = UInt32(reply.count).bigEndian
                        var framed = Data(); withUnsafeBytes(of: &rlen) { framed.append(contentsOf: $0) }; framed.append(reply)
                        _ = framed.withUnsafeBytes { Darwin.send(c, $0.baseAddress, $0.count, 0) }
                    }
                }
            }
        }
        return (fd, { running.withLock { $0 = false }; Darwin.close(fd); unlink(path) })
    }

    private func sendAgent(_ sockPath: String, _ msgs: [Data]) -> [Data] {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        defer { Darwin.close(fd) }
        var addr = sockaddr_un(); addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(sockPath.utf8)
        withUnsafeMutableBytes(of: &addr.sun_path) { ptr in ptr.copyBytes(from: bytes); ptr[bytes.count] = 0 }
        guard withUnsafePointer(to: &addr, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }) == 0 else { return [] }
        var replies: [Data] = []
        for m in msgs {
            var n = UInt32(m.count).bigEndian
            var framed = Data(); withUnsafeBytes(of: &n) { framed.append(contentsOf: $0) }; framed.append(m)
            _ = framed.withUnsafeBytes { Darwin.send(fd, $0.baseAddress, $0.count, 0) }
            var hdr = [UInt8](repeating: 0, count: 4)
            guard Darwin.recv(fd, &hdr, 4, MSG_WAITALL) == 4 else { break }
            let rl = Int((UInt32(hdr[0]) << 24) | (UInt32(hdr[1]) << 16) | (UInt32(hdr[2]) << 8) | UInt32(hdr[3]))
            var rbody = [UInt8](repeating: 0, count: rl)
            guard Darwin.recv(fd, &rbody, rl, MSG_WAITALL) == rl else { break }
            replies.append(Data(rbody))
        }
        return replies
    }

    @Test("Fail-closed policy validation, vault allowlist, prompt full visibility, and secret-free audit log")
    func secretsPolicyAndAuditEnforcement() throws {
        let dir = try makeTempDir(); defer { try? FileManager.default.removeItem(at: dir) }
        let prompts = Mutex<[String]>([])
        let broker = SecretsBroker(
            baseDir: dir,
            approver: { reason, _ in prompts.withLock { $0.append(reason) }; return (true, "approved") },
            opRead: { _, ref in .success("SUPER_SECRET_VALUE_\(ref)") }
        )

        // 1. Missing policy fails closed.
        #expect(broker.loadPolicy().allowedVaults.isEmpty)
        let rMissing = broker.processSecretsRequest(["action": "read", "refs": ["op://Agents/API/token"]])
        #expect(rMissing["ok"] as? Bool == false)

        // 2. Mistyped allowed_vaults (string instead of array) fails closed.
        try Data(#"{"allowed_vaults":"Agents","ssh_approval_max_minutes":true}"#.utf8).write(to: broker.policyURL)
        let badPol = broker.loadPolicy()
        #expect(badPol.allowedVaults.isEmpty); #expect(badPol.sshApprovalMaxMinutes == 0); #expect(badPol.error != nil)

        // 3. Valid policy allows Agents, blocks Personal, rejects >320 char batch, and strips bidi/control chars.
        try broker.savePolicy(.starter(hostLabel: "devbox"))
        let blocked = broker.processSecretsRequest(["action": "read", "refs": ["op://Personal/Bank/pin"]])
        #expect(blocked["ok"] as? Bool == false); #expect((blocked["error"] as? String)?.contains("not allowed") == true)

        let hugeRefs = (1...12).map { "op://Agents/VeryLongServiceItemNameNumber\($0)/production_token_field" }
        let tooLong = broker.processSecretsRequest(["action": "read", "refs": hugeRefs])
        #expect(tooLong["ok"] as? Bool == false); #expect((tooLong["error"] as? String)?.contains("split into smaller requests") == true)

        // 4. Clean strips bidi overrides + control chars + combining marks.
        let dirty = "deploy\u{202E}evil\nline\u{0301}test"
        let cleaned = SecretsBroker.clean(dirty, limit: 100)
        #expect(!cleaned.contains("\u{202E}") && !cleaned.contains("\n"))

        // 5. Approved read returns secret ONLY in response, never in audit.log.
        let ok = broker.processSecretsRequest(["action": "read", "refs": ["op://Agents/Staging/token"], "why": "run tests"])
        #expect(ok["ok"] as? Bool == true)
        #expect((ok["values"] as? [String: String])?["op://Agents/Staging/token"] == "SUPER_SECRET_VALUE_op://Agents/Staging/token")
        #expect(prompts.withLock { $0.last?.contains("op://Agents/Staging/token") == true })
        let auditText = try String(contentsOf: broker.auditURL, encoding: .utf8)
        #expect(auditText.contains("op://Agents/Staging/token"))
        #expect(!auditText.contains("SUPER_SECRET_VALUE_"))
    }

    @Test("SSH agent proxy enforces ssh_keys, git_signing_only, hostbound timed approvals, ssh -A rejection, and dual-clock expiry")
    func sshAgentProxyAndHostboundApprovals() throws {
        let dir = try makeTempDir(); defer { try? FileManager.default.removeItem(at: dir) }
        let upstreamPath = dir.appending(path: "up.sock").path
        let loginKey = Data("ssh-ed25519-login-key-blob".utf8)
        let gitKey = Data("ssh-ed25519-git-key-blob".utf8)
        let hiddenKey = Data("ssh-ed25519-secret-key-blob".utf8)
        let hostKey = Data("ssh-ed25519-web01-host-key".utf8)
        let mock = startMockUpstreamAgent(at: upstreamPath, identities: [(loginKey, "devbox-ssh"), (gitKey, "devbox-git"), (hiddenKey, "personal-root")])
        defer { mock.stop() }

        let wall = Mutex<TimeInterval>(1_800_000_000)
        let mono = Mutex<TimeInterval>(1000)
        let promptCount = Mutex<Int>(0)
        let broker = SecretsBroker(
            baseDir: dir, upstreamAgentPath: upstreamPath,
            approver: { _, _ in promptCount.withLock { $0 += 1 }; return (true, "approved") },
            wallClock: { wall.withLock { $0 } }, monoClock: { mono.withLock { $0 } }
        )
        var pol = SecretsBrokerPolicy.starter(hostLabel: "devbox")
        pol.sshKeys = ["devbox-ssh", "devbox-git"]
        pol.keySettings = ["devbox-git": .init(cacheSeconds: 900, gitSigningOnly: true)]
        try broker.savePolicy(pol)
        try "web01 ssh-ed25519 \(hostKey.base64EncodedString())\n".write(to: broker.knownHostsURL, atomically: true, encoding: .utf8)
        try broker.start(); defer { broker.stop() }

        // 1. REQUEST_IDENTITIES returns only allowlisted keys (2 of 3).
        let idReply = try #require(sendAgent(broker.agentSocketURL.path, [Data([11])]).first)
        #expect(idReply[0] == 12)
        let count = (UInt32(idReply[1]) << 24) | (UInt32(idReply[2]) << 16) | (UInt32(idReply[3]) << 8) | UInt32(idReply[4])
        #expect(count == 2)

        // 2. git_signing_only blocks SSH logins without prompting, allows SSHSIG namespace "git".
        let blockedGitLogin = try #require(sendAgent(broker.agentSocketURL.path, [buildHostboundSignRequest(keyBlob: gitKey, hostKey: hostKey, user: "deploy")]).first)
        #expect(blockedGitLogin == Data([5]))
        #expect(promptCount.withLock { $0 } == 0)

        let allowedGitSig = try #require(sendAgent(broker.agentSocketURL.path, [buildSSHSigSignRequest(keyBlob: gitKey, namespace: "git")]).first)
        #expect(allowedGitSig[0] == 14)
        #expect(promptCount.withLock { $0 } == 1)

        // 3. Timed hostbound SSH approval covers deploy@web01 without re-prompting, but root@web01 still prompts!
        let reqResp = broker.processSecretsRequest(["action": "ssh-request", "hosts": ["deploy@web01"], "minutes": 10, "why": "Deploy v2"])
        #expect(reqResp["ok"] as? Bool == true)
        let approvalID = try #require(reqResp["id"] as? String)
        let promptsAfterReq = promptCount.withLock { $0 }
        let coveredLogin = try #require(sendAgent(broker.agentSocketURL.path, [buildHostboundSignRequest(keyBlob: loginKey, hostKey: hostKey, user: "deploy")]).first)
        #expect(coveredLogin[0] == 14)
        #expect(promptCount.withLock { $0 } == promptsAfterReq) // Zero new prompts!

        let wrongUser = try #require(sendAgent(broker.agentSocketURL.path, [buildHostboundSignRequest(keyBlob: loginKey, hostKey: hostKey, user: "root")]).first)
        #expect(wrongUser[0] == 14)
        #expect(promptCount.withLock { $0 } == promptsAfterReq + 1) // Different user forced a prompt!

        // 4. Forwarded session-bind (ssh -A) never uses timed approval!
        var sessionBind = Data([27])
        sessionBind.append(SecretsBroker.putSSHString(Data("session-bind@openssh.com".utf8)))
        sessionBind.append(SecretsBroker.putSSHString(hostKey))
        sessionBind.append(SecretsBroker.putSSHString(Data("sid".utf8)))
        sessionBind.append(SecretsBroker.putSSHString(Data("sig".utf8)))
        sessionBind.append(1) // is_forwarding = true
        let fwdReplies = sendAgent(broker.agentSocketURL.path, [sessionBind, buildHostboundSignRequest(keyBlob: loginKey, hostKey: hostKey, user: "deploy")])
        #expect(fwdReplies.count == 2 && fwdReplies[0] == Data([5]) && fwdReplies[1][0] == 14)
        #expect(promptCount.withLock { $0 } == promptsAfterReq + 2) // Forwarded agent forced prompt!

        // 5. Wall clock jump across Mac sleep expires approval even though monotonic clock paused!
        wall.withLock { $0 += 601 }
        #expect(broker.activeTimedApprovals().isEmpty)
        let revResp = broker.processSecretsRequest(["action": "ssh-done", "id": approvalID])
        #expect(revResp["ok"] as? Bool == false)
    }
}
