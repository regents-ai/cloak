import ArgumentParser
import CloakControl
import CryptoKit
import Foundation

/// `cloak`: the terminal interface to the same supervisor the menu-bar app
/// runs, over its control channel. It takes no task text (INS03), and prints
/// no prompt text, keys or secrets.
@main
struct Cloak: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "cloak",
        abstract: "Control Cloak.",
        subcommands: [
            StatusCommand.self,
            Start.self,
            Pause.self,
            Resume.self,
            Stop.self,
            Verify.self,
            Doctor.self,
            VerifyRelease.self,
            CryptoStatus.self,
            ScrubCommand.self,
            MCPProxyCommand.self,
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

    @Option(name: .long, help: "Path to checksums.json downloaded from GitHub Releases.")
    var checksums: String

    @Option(name: .long, help: "Path to checksums.json.mldsa65.sig.")
    var signature: String

    @Option(name: .long, help: "Base64 ML-DSA-65 public key (defaults to the key embedded in Cloak.app Info.plist).")
    var publicKey: String?

    @Option(name: .long, help: "Optional path to a downloaded Regents-Cloak.dmg to hash and check.")
    var dmg: String?

    @Option(name: .long, help: "Optional path to an installed RegentsCloak Mach-O binary to hash and check.")
    var appBinary: String?

    @OptionGroup var output: Output

    func run() throws {
        if dmg != nil && appBinary != nil {
            fputs("error: pass either --dmg or --app-binary, not both\n", stderr)
            throw ExitCode.failure
        }
        guard let key = resolvePublicKey() else {
            fputs("error: no ML-DSA-65 public key provided (pass --public-key or install a build with RegentsPQReleasePublicKey)\n", stderr)
            throw ExitCode.failure
        }
        do {
            let checksumsData = try Data(contentsOf: URL(fileURLWithPath: checksums))
            let signatureBase64 = try String(contentsOf: URL(fileURLWithPath: signature), encoding: .utf8)
            let artifactURL: URL? = (dmg ?? appBinary).map { URL(fileURLWithPath: $0) }
            let artifactKind: PostQuantumReleaseSignature.ArtifactKind = appBinary != nil ? .appBinary : .dmg
            let outcome = try PostQuantumReleaseSignature.verifyRelease(
                checksumsData: checksumsData,
                signatureBase64: signatureBase64,
                publicKeyBase64: key,
                artifactURL: artifactURL,
                artifactKind: artifactKind
            )
            if output.json {
                let enc = JSONEncoder()
                enc.outputFormatting = [.prettyPrinted, .sortedKeys]
                let data = try enc.encode(outcome)
                print(String(decoding: data, as: UTF8.self))
            } else {
                print("Verified \(outcome.algorithm) signature for Cloak \(outcome.tag) (Team \(outcome.teamID)).")
                print("Key fingerprint (SHA-256): \(outcome.keyFingerprintSHA256)")
                if let sha = outcome.artifactSHA256, let kind = outcome.artifactKind {
                    print("Artifact (\(kind.rawValue)) SHA-256 matches checksums.json: \(sha)")
                }
            }
        } catch {
            if output.json {
                let body: [String: String] = ["verified": "false", "error": error.localizedDescription]
                if let data = try? JSONEncoder().encode(body) {
                    print(String(decoding: data, as: UTF8.self))
                }
            } else {
                fputs("verification failed: \(error.localizedDescription)\n", stderr)
            }
            throw ExitCode.failure
        }
    }

    private func resolvePublicKey() -> String? {
        if let explicit = publicKey?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
            return explicit
        }
        // When run from Cloak.app/Contents/MacOS/cloak, look beside MacOS at ../Info.plist.
        let exe = URL(fileURLWithPath: CommandLine.arguments[0]).resolvingSymlinksInPath()
        let plistURL = exe.deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Info.plist")
        guard let data = try? Data(contentsOf: plistURL),
              let dict = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              let embedded = dict["RegentsPQReleasePublicKey"] as? String
        else { return nil }
        let trimmed = embedded.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

struct CryptoStatus: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "crypto-status",
        abstract: "Report Cloak's local Post-Math cryptographic readiness (hybrid PQ TLS and ML-DSA-65 release verification).")

    @OptionGroup var output: Output

    struct Document: Encodable {
        let postMathPosture: String
        let macOSCryptoKitMLDSA65Supported: Bool
        let releaseSignatureAlgorithm: String
        let releasePublicKeyPinned: Bool
        let releaseKeyFingerprintSHA256: String?
        let nearTlsProvider: String
        let nearPreferredKeyExchange: String
        let nearStrictRequirePQAvailable: Bool
        let telemetry: String
    }

    func run() throws {
        let mldsaSupported = Self.checkCryptoKitMLDSA65()
        let embeddedKey = Self.readEmbeddedReleasePublicKey()
        let fingerprint: String?
        if let key = embeddedKey {
            fingerprint = try? PostQuantumReleaseSignature.publicKeyFingerprint(publicKeyBase64: key)
        } else {
            fingerprint = nil
        }

        let doc = Document(
            postMathPosture: mldsaSupported ? "ready" : "degraded",
            macOSCryptoKitMLDSA65Supported: mldsaSupported,
            releaseSignatureAlgorithm: "ML-DSA-65 (FIPS 204)",
            releasePublicKeyPinned: fingerprint != nil,
            releaseKeyFingerprintSHA256: fingerprint,
            nearTlsProvider: "rustls + aws-lc-rs",
            nearPreferredKeyExchange: "X25519MLKEM768",
            nearStrictRequirePQAvailable: true,
            telemetry: "none (local session logs only)"
        )

        if output.json {
            let enc = JSONEncoder()
            enc.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try enc.encode(doc)
            print(String(decoding: data, as: UTF8.self))
        } else {
            print("Post-Math posture: \(doc.postMathPosture)")
            print("macOS CryptoKit ML-DSA-65 (FIPS 204): \(doc.macOSCryptoKitMLDSA65Supported ? "available" : "unavailable")")
            if let fp = doc.releaseKeyFingerprintSHA256 {
                print("Pinned release key (SHA-256): \(fp)")
            } else {
                print("Pinned release key: not embedded (development build; pass --public-key to verify-release)")
            }
            print("NEAR TLS provider: \(doc.nearTlsProvider) (preferred KEX: \(doc.nearPreferredKeyExchange), strict require_pq opt-in available)")
            print("Telemetry: \(doc.telemetry)")
        }
    }

    private static func checkCryptoKitMLDSA65() -> Bool {
        do {
            let priv = try MLDSA65.PrivateKey()
            let sample = Data("cloak-crypto-status-self-check".utf8)
            let sig = try priv.signature(for: sample)
            return priv.publicKey.isValidSignature(sig, for: sample)
        } catch {
            return false
        }
    }

    private static func readEmbeddedReleasePublicKey() -> String? {
        let exe = URL(fileURLWithPath: CommandLine.arguments[0]).resolvingSymlinksInPath()
        let plistURL = exe.deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Info.plist")
        guard let data = try? Data(contentsOf: plistURL),
              let dict = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              let embedded = dict["RegentsPQReleasePublicKey"] as? String
        else { return nil }
        let trimmed = embedded.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

/// Sends `command` and prints the answer. Exits 1 when the command was
/// refused, the app cannot be reached, or the supervisor needs attention.
func perform(_ command: Command, _ output: Output) throws {
    let response: Response
    do throws(ControlError) {
        do throws(ControlError) {
            response = try ControlClient.send(Request(command))
        } catch .notRunning where command == .start {
            try AppLauncher.open()
            response = try ControlClient.send(Request(command))
        }
    } catch {
        print(output.json ? Rendering.json(ErrorDocument(error)) : Rendering.human(error))
        throw ExitCode.failure
    }
    print(output.json ? Rendering.json(response) : Rendering.human(response))
    if response.refusal != nil || response.status.state == .needsAttention {
        throw ExitCode.failure
    }
}

/// What `--json` prints when there is no answer from the app.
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
    static func json(_ value: some Encodable) -> String {
        // Responses and error documents hold strings, integers, enums and dates alone, which always encode.
        String(decoding: try! ControlCoding.encoder().encode(value), as: UTF8.self)
    }

    static func human(_ response: Response) -> String {
        let status = response.status
        var lines = [String]()
        if let refusal = response.refusal { lines.append(refusal.title) }
        lines.append(status.state.title)
        if let reason = status.reason {
            lines.append(reason.title)
            lines.append(reason.remedy)
        }
        lines.append("Model: \(status.model.name) (\(status.model.label))")
        lines.append("Release: \(status.release) (\(status.build))")
        if let check = status.check {
            lines.append("Last check: \(check.passed ? "passed" : "failed") at \(check.at.formatted(date: .omitted, time: .standard))")
        }
        for finding in response.findings ?? [] {
            lines.append("\(finding.passed ? "ok    " : "failed") \(finding.name): \(finding.detail)")
        }
        return lines.joined(separator: "\n")
    }

    static func human(_ error: ControlError) -> String {
        error == .notRunning ? "\(error.description)\nRun cloak start to open it." : error.description
    }
}

/// Opens the app this `cloak` is part of, and waits until it answers.
enum AppLauncher {
    static let limit = 30

    static func open() throws(ControlError) {
        let bundle = Bundle.main.bundleURL
        guard bundle.pathExtension == "app" else { throw .notRunning }
        let before = socketIdentity()
        do {
            try Places.makeOwnerOnly(Places.control)
        } catch {
            throw .failed("cannot make \(Places.control.path): \(error)")
        }
        // The app publishes its socket by renaming it into the control
        // folder, which changes the folder; any socket left from an earlier
        // run is replaced, so a new one is a socket file that was not there.
        let folder = Darwin.open(Places.control.path, O_EVTONLY)
        guard folder >= 0 else { throw .failed("cannot watch \(Places.control.path): \(String(cString: strerror(errno)))") }
        let published = DispatchSemaphore(value: 0)
        let watch = DispatchSource.makeFileSystemObjectSource(fileDescriptor: folder, eventMask: .write, queue: .global())
        watch.setEventHandler {
            if let now = socketIdentity(), now != before { published.signal() }
        }
        watch.setCancelHandler { close(folder) }
        watch.resume()
        defer { watch.cancel() }
        let opener = Process()
        opener.executableURL = URL(filePath: "/usr/bin/open")
        opener.arguments = ["-g", bundle.path]
        do {
            try opener.run()
        } catch {
            throw .failed("cannot open \(bundle.path): \(error)")
        }
        opener.waitUntilExit()
        guard published.wait(timeout: .now() + .seconds(limit)) == .success else {
            throw .failed("Cloak did not open within \(limit) seconds")
        }
    }

    /// The socket file's inode, or nil when there is none.
    private static func socketIdentity() -> ino_t? {
        var info = stat()
        guard stat(Places.socket.path, &info) == 0, info.st_mode & S_IFMT == S_IFSOCK else { return nil }
        return info.st_ino
    }
}
