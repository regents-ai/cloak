import ArgumentParser
import CloakDoor
import Foundation

/// `cloak scrub`: Deterministic local secret & PII scanner/scrubber and Git pre-commit
/// tripwire powered by Cloak's `PrivacyShield`. Never echoes raw secret values on `--check`
/// or `--staged`.
struct ScrubCommand: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "scrub",
        abstract: "Scrub secrets/PII from stdin or check files and staged Git diffs for leaked credentials."
    )

    @Flag(name: .long, help: "Check mode: report file, line, and secret class without printing raw secrets. Exits 2 on any hit.")
    var check = false

    @Flag(name: .long, help: "Scan staged Git diff additions (`git diff --cached -U0`). Exits 2 if any secret is staged.")
    var staged = false

    @Flag(name: .long, help: "Install a reversible `cloak scrub --staged` pre-commit hook in the current Git repository.")
    var installHook = false

    @Flag(name: .long, help: "Also mask private entities (emails, ETH addresses, ENS names, home paths, IPs, private terms) when scrubbing stdin/files.")
    var maskEntities = false

    @Option(name: .long, parsing: .upToNextOption, help: "Custom private terms to mask with --mask-entities.")
    var privateTerm: [String] = []

    @OptionGroup var output: Output

    @Argument(help: "Optional file paths to inspect (reads stdin when omitted).")
    var files: [String] = []

    struct CheckReport: Encodable {
        let clean: Bool
        let hitCount: Int
        let hits: [ScrubSecretHit]
    }

    func run() throws {
        if installHook {
            let cwd = URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
            let repoRoot = findGitRoot(from: cwd) ?? cwd
            let result = try ScrubEngine.installGitPreCommitHook(in: repoRoot)
            if output.json {
                let doc: [String: String] = [
                    "hookPath": result.hookPath,
                    "status": result.alreadyInstalled ? "already_installed" : (result.appendedToExisting ? "appended" : "created"),
                ]
                let enc = JSONEncoder()
                enc.outputFormatting = [.prettyPrinted, .sortedKeys]
                if let data = try? enc.encode(doc) {
                    print(String(decoding: data, as: UTF8.self))
                }
            } else if result.alreadyInstalled {
                print("Cloak pre-commit secret check is already installed at \(result.hookPath).")
            } else {
                let action = result.appendedToExisting ? "Appended Cloak secret check to" : "Installed Cloak pre-commit hook at"
                print("\(action) \(result.hookPath).")
            }
            return
        }

        if staged {
            let diff = try runGitDiffCached()
            let hits = ScrubEngine.scanUnifiedDiff(diff)
            try emitCheckHits(hits)
            return
        }

        if check {
            var allHits: [ScrubSecretHit] = []
            if files.isEmpty {
                let inputData = FileHandle.standardInput.readDataToEndOfFile()
                let text = String(decoding: inputData, as: UTF8.self)
                allHits.append(contentsOf: ScrubEngine.scanLines(in: text, filename: "<stdin>"))
            } else {
                for path in files {
                    let url = URL(fileURLWithPath: path)
                    guard let data = try? Data(contentsOf: url) else {
                        fputs("cloak scrub: cannot read \(path)\n", stderr)
                        throw ExitCode.failure
                    }
                    // Skip binary files containing NUL bytes.
                    if data.prefix(8192).contains(0x00) { continue }
                    let text = String(decoding: data, as: UTF8.self)
                    allHits.append(contentsOf: ScrubEngine.scanLines(in: text, filename: path))
                }
            }
            try emitCheckHits(allHits)
            return
        }

        // Default pipe/filter mode: read stdin (or concatenated files) and emit scrubbed output.
        let terms = privateTerm.flatMap { PrivacyShieldPolicy.parsePrivateTerms($0) }
        let inputText: String
        if files.isEmpty {
            let data = FileHandle.standardInput.readDataToEndOfFile()
            inputText = String(decoding: data, as: UTF8.self)
        } else {
            var parts: [String] = []
            for path in files {
                let data = try Data(contentsOf: URL(fileURLWithPath: path))
                parts.append(String(decoding: data, as: UTF8.self))
            }
            inputText = parts.joined(separator: "\n")
        }
        let result = ScrubEngine.scrubText(inputText, maskEntities: maskEntities, privateTerms: terms)
        if output.json {
            struct PipeSummary: Encodable {
                let scrubbed: String
                let secretCount: Int
                let entityCount: Int
            }
            let enc = JSONEncoder()
            enc.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try enc.encode(PipeSummary(
                scrubbed: result.scrubbed,
                secretCount: result.secretCount,
                entityCount: result.entityCount
            ))
            print(String(decoding: data, as: UTF8.self))
        } else {
            FileHandle.standardOutput.write(Data(result.scrubbed.utf8))
        }
    }

    private func emitCheckHits(_ hits: [ScrubSecretHit]) throws {
        if output.json {
            let report = CheckReport(clean: hits.isEmpty, hitCount: hits.count, hits: hits)
            let enc = JSONEncoder()
            enc.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try enc.encode(report)
            print(String(decoding: data, as: UTF8.self))
        } else if hits.isEmpty {
            print("Clean: no secrets detected.")
        } else {
            fputs("Cloak Privacy Shield blocked \(hits.count) secret hit(s) (raw values omitted):\n", stderr)
            for hit in hits {
                fputs("  \(hit.file):\(hit.line) — \(hit.kinds.joined(separator: ", "))\n", stderr)
            }
        }
        if !hits.isEmpty {
            throw ExitCode(2)
        }
    }

    private func runGitDiffCached() throws -> String {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        proc.arguments = ["git", "diff", "--cached", "-U0", "--no-color"]
        let pipe = Pipe()
        proc.standardOutput = pipe
        proc.standardError = FileHandle.standardError
        try proc.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        proc.waitUntilExit()
        if proc.terminationStatus != 0 {
            fputs("cloak scrub --staged: git diff failed (exit \(proc.terminationStatus)). Run inside a Git repository.\n", stderr)
            throw ExitCode.failure
        }
        return String(decoding: data, as: UTF8.self)
    }

    private func findGitRoot(from start: URL) -> URL? {
        var dir = start.standardizedFileURL
        let fm = FileManager.default
        while true {
            if fm.fileExists(atPath: dir.appending(path: ".git").path) {
                return dir
            }
            let parent = dir.deletingLastPathComponent()
            if parent.path == dir.path { return nil }
            dir = parent
        }
    }
}
