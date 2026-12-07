import ArgumentParser
import CloakDoor
import Foundation

/// `cloak scrub`: Deterministic local secret/PII scanner, scrubber, and Git pre-commit tripwire.
struct ScrubCommand: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "scrub",
        abstract: "Scrub secrets/PII from stdin or check files and staged Git diffs for leaked credentials."
    )

    @Flag(name: .long, help: "Check mode: report file, line, and secret class without printing raw secrets. Exits 2 on any hit.") var check = false
    @Flag(name: .long, help: "Scan staged Git diff additions (`git diff --cached -U0`). Exits 2 if any secret is staged.") var staged = false
    @Flag(name: .long, help: "Install a reversible `cloak scrub --staged` pre-commit hook in the current Git repository.") var installHook = false
    @Flag(name: .long, help: "Also mask private entities (emails, ETH addresses, ENS names, home paths, IPs, private terms) when scrubbing stdin/files.") var maskEntities = false
    @Option(name: .long, parsing: .upToNextOption, help: "Custom private terms to mask with --mask-entities.") var privateTerm: [String] = []
    @OptionGroup var output: Output
    @Argument(help: "Optional file paths to inspect (reads stdin when omitted).") var files: [String] = []

    struct CheckReport: Encodable { let clean: Bool; let hitCount: Int; let hits: [ScrubSecretHit] }
    struct PipeSummary: Encodable { let scrubbed: String; let secretCount: Int; let entityCount: Int }

    func run() throws {
        if installHook {
            let cwd = URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
            let result = try ScrubEngine.installGitPreCommitHook(in: findGitRoot(from: cwd) ?? cwd)
            if output.json {
                let status = result.alreadyInstalled ? "already_installed" : (result.appendedToExisting ? "appended" : "created")
                print(try Rendering.prettyJSON(["hookPath": result.hookPath, "status": status]))
            } else if result.alreadyInstalled {
                print("Cloak pre-commit secret check is already installed at \(result.hookPath).")
            } else {
                print("\(result.appendedToExisting ? "Appended Cloak secret check to" : "Installed Cloak pre-commit hook at") \(result.hookPath).")
            }
            return
        }
        if staged { try emitCheckHits(ScrubEngine.scanUnifiedDiff(try runGitDiffCached())); return }
        if check {
            var hits: [ScrubSecretHit] = []
            if files.isEmpty {
                hits += ScrubEngine.scanLines(in: String(decoding: FileHandle.standardInput.readDataToEndOfFile(), as: UTF8.self), filename: "<stdin>")
            } else {
                for path in files {
                    guard let data = try? Data(contentsOf: URL(fileURLWithPath: path)) else {
                        fputs("cloak scrub: cannot read \(path)\n", stderr); throw ExitCode.failure
                    }
                    if data.prefix(8192).contains(0x00) { continue }
                    hits += ScrubEngine.scanLines(in: String(decoding: data, as: UTF8.self), filename: path)
                }
            }
            try emitCheckHits(hits)
            return
        }
        let terms = privateTerm.flatMap { PrivacyShieldPolicy.parsePrivateTerms($0) }
        let inputText = files.isEmpty
            ? String(decoding: FileHandle.standardInput.readDataToEndOfFile(), as: UTF8.self)
            : try files.map { String(decoding: try Data(contentsOf: URL(fileURLWithPath: $0)), as: UTF8.self) }.joined(separator: "\n")
        let r = ScrubEngine.scrubText(inputText, maskEntities: maskEntities, privateTerms: terms)
        if output.json { print(try Rendering.prettyJSON(PipeSummary(scrubbed: r.scrubbed, secretCount: r.secretCount, entityCount: r.entityCount))) }
        else { FileHandle.standardOutput.write(Data(r.scrubbed.utf8)) }
    }

    private func emitCheckHits(_ hits: [ScrubSecretHit]) throws {
        if output.json {
            print(try Rendering.prettyJSON(CheckReport(clean: hits.isEmpty, hitCount: hits.count, hits: hits)))
        } else if hits.isEmpty {
            print("Clean: no secrets detected.")
        } else {
            fputs("Cloak's Firewall blocked \(hits.count) secret hit(s) (raw values omitted):\n", stderr)
            for hit in hits { fputs("  \(hit.file):\(hit.line) — \(hit.kinds.joined(separator: ", "))\n", stderr) }
        }
        if !hits.isEmpty { throw ExitCode(2) }
    }

    private func runGitDiffCached() throws -> String {
        let proc = Process(), pipe = Pipe()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/env"); proc.arguments = ["git", "diff", "--cached", "-U0", "--no-color"]
        proc.standardOutput = pipe; proc.standardError = FileHandle.standardError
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
        while true {
            if FileManager.default.fileExists(atPath: dir.appending(path: ".git").path) { return dir }
            let parent = dir.deletingLastPathComponent()
            if parent.path == dir.path { return nil }
            dir = parent
        }
    }
}
