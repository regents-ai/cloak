import ArgumentParser
import CloakControl
import CloakFFI
import CryptoKit
import Foundation

/// `cloak`: terminal control CLI for Cloak's supervisor, release verification, scrubbing, MCP proxy, Taskmarket, and job records.
@main
struct Cloak: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "cloak",
        abstract: "Control Cloak.",
        subcommands: [
            StatusCommand.self, Start.self, Pause.self, Resume.self, Stop.self, Verify.self, Doctor.self,
            VerifyRelease.self, CryptoStatus.self, ScrubCommand.self, MCPProxyCommand.self, TaskmarketCLI.self,
            RecordCommand.self,
        ])
}

struct Output: ParsableArguments {
    @Flag(help: "Print versioned JSON.")
    var json = false
}

struct StatusCommand: ParsableCommand {
    static let configuration = CommandConfiguration(commandName: "status", abstract: "Show the state and what to do next.")
    @OptionGroup var output: Output
    func run() throws { try perform(.status, output) }
}
struct Start: ParsableCommand {
    static let configuration = CommandConfiguration(abstract: "Start, opening Cloak if it isn't open, and wait until it runs.")
    @OptionGroup var output: Output
    func run() throws { try perform(.start, output) }
}
struct Pause: ParsableCommand {
    static let configuration = CommandConfiguration(abstract: "Stop everything and stay paused until started again.")
    @OptionGroup var output: Output
    func run() throws { try perform(.pause, output) }
}
struct Resume: ParsableCommand {
    static let configuration = CommandConfiguration(abstract: "Start again from paused, checking everything first.")
    @OptionGroup var output: Output
    func run() throws { try perform(.resume, output) }
}
struct Stop: ParsableCommand {
    static let configuration = CommandConfiguration(abstract: "Stop everything and be ready to start again.")
    @OptionGroup var output: Output
    func run() throws { try perform(.stop, output) }
}
struct Verify: ParsableCommand {
    static let configuration = CommandConfiguration(abstract: "Run the startup check, then stop again.")
    @OptionGroup var output: Output
    func run() throws { try perform(.verify, output) }
}
struct Doctor: ParsableCommand {
    static let configuration = CommandConfiguration(abstract: "Check this Mac and every installed part.")
    @OptionGroup var output: Output
    func run() throws { try perform(.doctor, output) }
}

struct VerifyRelease: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "verify-release",
        abstract: "Verify a Cloak release checksums.json and artifact against an ML-DSA-65 signature.")
    @Option(name: .long, help: "Path to checksums.json downloaded from GitHub Releases.") var checksums: String
    @Option(name: .long, help: "Path to checksums.json.mldsa65.sig.") var signature: String
    @Option(name: .long, help: "Base64 ML-DSA-65 public key (defaults to the key embedded in Cloak.app Info.plist).") var publicKey: String?
    @Option(name: .long, help: "Optional path to a downloaded Regents-Cloak.dmg to hash and check.") var dmg: String?
    @Option(name: .long, help: "Optional path to an installed RegentsCloak Mach-O binary to hash and check.") var appBinary: String?
    @OptionGroup var output: Output

    func run() throws {
        if dmg != nil && appBinary != nil {
            fputs("error: pass either --dmg or --app-binary, not both\n", stderr); throw ExitCode.failure
        }
        let explicit = publicKey?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let key = (explicit?.isEmpty == false ? explicit : nil) ?? embeddedReleasePublicKey() else {
            fputs("error: no ML-DSA-65 public key provided (pass --public-key or install a build with RegentsPQReleasePublicKey)\n", stderr)
            throw ExitCode.failure
        }
        do {
            let outcome = try PostQuantumReleaseSignature.verifyRelease(
                checksumsData: try Data(contentsOf: URL(fileURLWithPath: checksums)),
                signatureBase64: try String(contentsOf: URL(fileURLWithPath: signature), encoding: .utf8),
                publicKeyBase64: key,
                artifactURL: (dmg ?? appBinary).map { URL(fileURLWithPath: $0) },
                artifactKind: appBinary != nil ? .appBinary : .dmg
            )
            if output.json {
                print(try Rendering.prettyJSON(outcome))
            } else {
                print("Verified \(outcome.algorithm) signature for Cloak \(outcome.tag) (Team \(outcome.teamID)).")
                print("Key fingerprint (SHA-256): \(outcome.keyFingerprintSHA256)")
                if let sha = outcome.artifactSHA256, let kind = outcome.artifactKind {
                    print("Artifact (\(kind.rawValue)) SHA-256 matches checksums.json: \(sha)")
                }
            }
        } catch {
            if output.json {
                if let json = try? Rendering.compactJSON(["verified": "false", "error": error.localizedDescription]) { print(json) }
            } else {
                fputs("verification failed: \(error.localizedDescription)\n", stderr)
            }
            throw ExitCode.failure
        }
    }
}

struct CryptoStatus: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "crypto-status",
        abstract: "Report Cloak's local Post-Math cryptographic readiness (hybrid PQ TLS and ML-DSA-65 release verification).")
    @OptionGroup var output: Output

    struct Document: Encodable {
        let postMathPosture: String; let macOSCryptoKitMLDSA65Supported: Bool; let releaseSignatureAlgorithm: String
        let releasePublicKeyPinned: Bool; let releaseKeyFingerprintSHA256: String?; let nearTlsProvider: String
        let nearPreferredKeyExchange: String; let nearStrictRequirePQAvailable: Bool; let telemetry: String
    }

    func run() throws {
        let mldsaSupported: Bool = {
            guard let priv = try? MLDSA65.PrivateKey(),
                  let sig = try? priv.signature(for: Data("cloak-crypto-status-self-check".utf8)) else { return false }
            return priv.publicKey.isValidSignature(sig, for: Data("cloak-crypto-status-self-check".utf8))
        }()
        let fingerprint = embeddedReleasePublicKey().flatMap { try? PostQuantumReleaseSignature.publicKeyFingerprint(publicKeyBase64: $0) }
        let doc = Document(
            postMathPosture: mldsaSupported ? "ready" : "degraded", macOSCryptoKitMLDSA65Supported: mldsaSupported,
            releaseSignatureAlgorithm: "ML-DSA-65 (FIPS 204)", releasePublicKeyPinned: fingerprint != nil,
            releaseKeyFingerprintSHA256: fingerprint, nearTlsProvider: "rustls + aws-lc-rs",
            nearPreferredKeyExchange: "X25519MLKEM768", nearStrictRequirePQAvailable: true,
            telemetry: "none (local session logs only)"
        )
        if output.json {
            print(try Rendering.prettyJSON(doc))
        } else {
            print("Post-Math posture: \(doc.postMathPosture)")
            print("macOS CryptoKit ML-DSA-65 (FIPS 204): \(doc.macOSCryptoKitMLDSA65Supported ? "available" : "unavailable")")
            print(doc.releaseKeyFingerprintSHA256.map { "Pinned release key (SHA-256): \($0)" }
                  ?? "Pinned release key: not embedded (development build; pass --public-key to verify-release)")
            print("NEAR TLS provider: \(doc.nearTlsProvider) (preferred KEX: \(doc.nearPreferredKeyExchange), strict require_pq opt-in available)")
            print("Telemetry: \(doc.telemetry)")
        }
    }
}

func embeddedReleasePublicKey() -> String? {
    let plistURL = URL(fileURLWithPath: CommandLine.arguments[0]).resolvingSymlinksInPath()
        .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Info.plist")
    guard let data = try? Data(contentsOf: plistURL),
          let dict = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
          let embedded = (dict["RegentsPQReleasePublicKey"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
          !embedded.isEmpty else { return nil }
    return embedded
}

func perform(_ command: Command, _ output: Output) throws {
    let response: Response
    do throws(ControlError) {
        do throws(ControlError) { response = try ControlClient.send(Request(command)) }
        catch .notRunning where command == .start {
            try AppLauncher.open()
            response = try ControlClient.send(Request(command))
        }
    } catch {
        print(output.json ? Rendering.json(ErrorDocument(error)) : Rendering.human(error))
        throw ExitCode.failure
    }
    print(output.json ? Rendering.json(response) : Rendering.human(response))
    if response.refusal != nil || response.status.state == .needsAttention { throw ExitCode.failure }
}

struct ErrorDocument: Encodable {
    var version = StatusDocument.currentVersion
    var error: String
    var nextAction: NextAction
    init(_ error: ControlError) {
        switch error {
        case .notRunning: (self.error, nextAction) = ("not_running", .start)
        case .refused: (self.error, nextAction) = ("refused", .none)
        case .failed: (self.error, nextAction) = ("failed", .none)
        }
    }
}

enum Rendering {
    static func json(_ value: some Encodable) -> String { String(decoding: try! ControlCoding.encoder().encode(value), as: UTF8.self) }
    static func prettyJSON(_ value: some Encodable) throws -> String {
        let enc = JSONEncoder(); enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        return String(decoding: try enc.encode(value), as: UTF8.self)
    }
    static func compactJSON(_ value: some Encodable) throws -> String { String(decoding: try JSONEncoder().encode(value), as: UTF8.self) }

    static func human(_ response: Response) -> String {
        let status = response.status
        var lines = [String]()
        if let refusal = response.refusal { lines.append(refusal.title) }
        lines.append(status.state.title)
        if let reason = status.reason { lines.append(reason.title); lines.append(reason.remedy) }
        lines.append("Model: \(status.model.name) (\(status.model.label))")
        lines.append("Release: \(status.release) (\(status.build))")
        if let check = status.check {
            lines.append("Last check: \(check.passed ? "passed" : "failed") at \(check.at.formatted(date: .omitted, time: .standard))")
        }
        for f in response.findings ?? [] { lines.append("\(f.passed ? "ok    " : "failed") \(f.name): \(f.detail)") }
        return lines.joined(separator: "\n")
    }

    static func human(_ error: ControlError) -> String {
        error == .notRunning ? "\(error.description)\nRun cloak start to open it." : error.description
    }
}

enum AppLauncher {
    static let limit = 30
    static func open() throws(ControlError) {
        let bundle = Bundle.main.bundleURL
        guard bundle.pathExtension == "app" else { throw .notRunning }
        let before = socketIdentity()
        do { try Places.makeOwnerOnly(Places.control) } catch { throw .failed("cannot make \(Places.control.path): \(error)") }
        let folder = Darwin.open(Places.control.path, O_EVTONLY)
        guard folder >= 0 else { throw .failed("cannot watch \(Places.control.path): \(String(cString: strerror(errno)))") }
        let published = DispatchSemaphore(value: 0)
        let watch = DispatchSource.makeFileSystemObjectSource(fileDescriptor: folder, eventMask: .write, queue: .global())
        watch.setEventHandler { if let now = socketIdentity(), now != before { published.signal() } }
        watch.setCancelHandler { close(folder) }
        watch.resume(); defer { watch.cancel() }
        let opener = Process(); opener.executableURL = URL(filePath: "/usr/bin/open"); opener.arguments = ["-g", bundle.path]
        do { try opener.run() } catch { throw .failed("cannot open \(bundle.path): \(error)") }
        opener.waitUntilExit()
        guard published.wait(timeout: .now() + .seconds(limit)) == .success else { throw .failed("Cloak did not open within \(limit) seconds") }
    }
    private static func socketIdentity() -> ino_t? {
        var info = stat()
        return (stat(Places.socket.path, &info) == 0 && info.st_mode & S_IFMT == S_IFSOCK) ? info.st_ino : nil
    }
}

struct TaskmarketCLI: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "taskmarket",
        abstract: "Interact with Cloak's supervised Taskmarket engine (JSON-first for local agents & power users).")
    @Argument(help: "Action: status, snapshot, browse, inspect, workspace, stage, propose, ops, op-status, reconcile, action-queue, events, legal-status, agent-config.")
    var action: String
    @Option(name: .long, help: "Custom Cloak support data dir.") var dataDir: String?
    @Option(name: .long, help: "Task ID (for inspect/workspace/stage/propose/ops).") var taskId: String?
    @Option(name: .long, help: "Operation UUID (for op-status/reconcile).") var opId: String?
    @Option(name: .long, help: "Source file path (for stage).") var file: String?
    @Option(name: .long, help: "Action kind for propose (e.g. claimTask, submitWork, createTask).") var kind: String?
    @Option(name: .long, help: "Artifact ID (for propose submitWork).") var artifactId: String?
    @Option(name: .long, help: "JSON object of extra arguments passed to the Taskmarket engine.") var argsJson: String = "{}"
    @Option(name: .long, help: "Cloak Incognito port for agent-config snippet.") var port: UInt16 = 8742

    func run() throws {
        var args = ((try? JSONSerialization.jsonObject(with: Data(argsJson.utf8))) as? [String: Any]) ?? [:]
        if let taskId { args["taskId"] = taskId }
        if let opId { args["opId"] = opId }
        if let file { args["sourcePath"] = file }
        if let kind { args["kind"] = kind }
        if let artifactId { args["artifactId"] = artifactId }
        let dir = dataDir ?? Places.support.path
        let out: Data
        do {
            switch action.lowercased() {
            case "snapshot":
                out = try invokeObj("taskmarket.snapshot", ["dataDir": dir])
            case "legal-status":
                out = try invokeObj("taskmarket.legal_status", ["dataDir": dir])
            case "agent-config":
                out = try invokeObj("taskmarket.agent_config", ["doorPort": Int(port)])
            default:
                let map: [String: String] = [
                    "status": "cloak_tm_status", "browse": "cloak_tm_list_tasks", "inspect": "cloak_tm_get_task",
                    "workspace": "cloak_tm_get_task", "stage": "cloak_tm_stage_and_check", "propose": "cloak_tm_propose_action",
                    "ops": "cloak_tm_list_ops", "op-status": "cloak_tm_get_op", "reconcile": "cloak_tm_reconcile_op",
                    "action-queue": "cloak_tm_action_queue", "events": "cloak_tm_poll_events", "submissions": "cloak_tm_list_submissions",
                ]
                guard let tool = map[action.lowercased()] else {
                    fputs("Unknown taskmarket action '\(action)'. Try: status, snapshot, browse, inspect, workspace, stage, propose, ops, op-status, reconcile, action-queue, events, legal-status, agent-config.\n", stderr)
                    throw ExitCode.failure
                }
                if action.lowercased() == "workspace" { args["createWorkspace"] = true }
                out = try invokeObj("taskmarket.mcp_call", ["dataDir": dir, "name": tool, "arguments": args, "callerLabel": "cloak-cli"])
            }
            if let obj = try? JSONSerialization.jsonObject(with: out),
               let pretty = try? JSONSerialization.data(withJSONObject: obj, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]),
               let text = String(data: pretty, encoding: .utf8) { print(text) } else { print(String(decoding: out, as: UTF8.self)) }
        } catch let err as ExitCode { throw err } catch {
            fputs("taskmarket \(action) failed: \(error.localizedDescription)\n", stderr); throw ExitCode.failure
        }
    }
    private func invokeObj(_ op: String, _ obj: [String: Any]) throws -> Data {
        let data = try JSONSerialization.data(withJSONObject: obj)
        return try CloakFFI.invokeRawJSONData(op, rawParamsJSON: String(decoding: data, as: UTF8.self))
    }
}
