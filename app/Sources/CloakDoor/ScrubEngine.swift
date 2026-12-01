import Foundation

/// A single redacted secret hit discovered by `ScrubEngine`.
/// Structurally never retains or prints the raw secret value.
public struct ScrubSecretHit: Codable, Equatable, Sendable {
    public let file: String
    public let line: Int
    public let kinds: [String]

    public init(file: String, line: Int, kinds: [String]) {
        self.file = file
        self.line = line
        self.kinds = kinds
    }
}

/// Result of installing or checking the reversible `cloak scrub --staged` Git pre-commit hook.
public struct GitHookInstallResult: Equatable, Sendable {
    public let hookPath: String
    public let alreadyInstalled: Bool
    public let appendedToExisting: Bool

    public init(hookPath: String, alreadyInstalled: Bool, appendedToExisting: Bool) {
        self.hookPath = hookPath
        self.alreadyInstalled = alreadyInstalled
        self.appendedToExisting = appendedToExisting
    }
}

/// Pure, zero-network secret/PII scanner, staged Git diff scanner, and Git pre-commit
/// hook helper powered by Cloak's deterministic `PrivacyShield`.
public enum ScrubEngine {
    public static let hookManagedStart = "# >>> cloak-scrub-hook >>>"
    public static let hookManagedEnd = "# <<< cloak-scrub-hook <<<"

    /// Scans `text` line-by-line (plus multi-line PEM blocks) for secrets without ever
    /// retaining raw secret values.
    public static func scanLines(in text: String, filename: String) -> [ScrubSecretHit] {
        var hits: [ScrubSecretHit] = []
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
        var foundKinds: Set<String> = []

        for (index, rawLine) in lines.enumerated() {
            let lineText = String(rawLine)
            let findings = PrivacyShield.detectSecrets(in: lineText)
            if !findings.isEmpty {
                let kinds = findings.map(\.kind)
                foundKinds.formUnion(kinds)
                hits.append(ScrubSecretHit(file: filename, line: index + 1, kinds: kinds))
            }
        }

        // Catch multi-line secrets (such as PEM private keys split across lines) if missed per-line.
        let wholeFindings = PrivacyShield.detectSecrets(in: text)
        let missing = wholeFindings.map(\.kind).filter { !foundKinds.contains($0) }
        if !missing.isEmpty {
            let startLine = lines.firstIndex(where: { $0.contains("BEGIN") && $0.contains("PRIVATE KEY") }).map { $0 + 1 } ?? 1
            hits.append(ScrubSecretHit(file: filename, line: startLine, kinds: missing))
        }
        return hits
    }

    /// Scans added lines (`+...`) inside a `git diff --cached -U0` unified diff, reporting
    /// exact destination file paths and 1-based line numbers while ignoring removed lines.
    public static func scanUnifiedDiff(_ diff: String) -> [ScrubSecretHit] {
        var hits: [ScrubSecretHit] = []
        var currentFile = "<staged>"
        var currentLine = 0
        var addedBufferByFile: [String: (firstLine: Int, text: String)] = [:]
        var foundKindsByFile: [String: Set<String>] = [:]

        for rawLine in diff.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(rawLine)
            if line.hasPrefix("+++ b/") {
                currentFile = String(line.dropFirst("+++ b/".count))
                continue
            }
            if line.hasPrefix("+++ /dev/null") {
                currentFile = ""
                continue
            }
            if line.hasPrefix("@@ ") {
                currentLine = parseUnifiedHunkNewStart(line) ?? 1
                continue
            }
            guard !currentFile.isEmpty else { continue }
            if line.hasPrefix("+"), !line.hasPrefix("+++") {
                let content = String(line.dropFirst())
                let findings = PrivacyShield.detectSecrets(in: content)
                if !findings.isEmpty {
                    let kinds = findings.map(\.kind)
                    foundKindsByFile[currentFile, default: []].formUnion(kinds)
                    hits.append(ScrubSecretHit(file: currentFile, line: max(1, currentLine), kinds: kinds))
                }
                if var buf = addedBufferByFile[currentFile] {
                    buf.text.append("\n")
                    buf.text.append(content)
                    addedBufferByFile[currentFile] = buf
                } else {
                    addedBufferByFile[currentFile] = (max(1, currentLine), content)
                }
                currentLine += 1
            } else if line.hasPrefix(" ") {
                currentLine += 1
            }
        }

        // Catch multi-line secrets added across consecutive staged `+` lines (e.g., PEM key blocks).
        for (file, buf) in addedBufferByFile.sorted(by: { $0.key < $1.key }) {
            let whole = PrivacyShield.detectSecrets(in: buf.text).map(\.kind)
            let already = foundKindsByFile[file] ?? []
            let missing = whole.filter { !already.contains($0) }
            if !missing.isEmpty {
                hits.append(ScrubSecretHit(file: file, line: buf.firstLine, kinds: missing))
            }
        }
        return hits
    }

    /// Scrubs secrets (always) and optionally reversible private entities (emails, ETH, ENS,
    /// home paths, IPs, custom private terms) from `text`.
    public static func scrubText(
        _ text: String,
        maskEntities: Bool = false,
        privateTerms: [String] = []
    ) -> (scrubbed: String, secretCount: Int, entityCount: Int) {
        let (noSecrets, secretCount) = PrivacyShield.scrubSecrets(in: text)
        guard maskEntities else {
            return (noSecrets, secretCount, 0)
        }
        var map = RedactionMap()
        let (masked, entityCount) = map.mask(noSecrets, privateTerms: privateTerms)
        return (masked, secretCount, entityCount)
    }

    /// Installs or safely appends a reversible `cloak scrub --staged` block inside
    /// `<repoRoot>/.git/hooks/pre-commit`, preserving any existing user hook content.
    public static func installGitPreCommitHook(
        in repoRoot: URL,
        cloakExecutable: String = "cloak"
    ) throws -> GitHookInstallResult {
        let fm = FileManager.default
        let gitDir = repoRoot.appending(path: ".git", directoryHint: .isDirectory)
        guard fm.fileExists(atPath: gitDir.path) else {
            throw NSError(
                domain: "CloakScrub",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "No .git directory found at \(repoRoot.path). Run inside a Git repository root."]
            )
        }
        let hooksDir = gitDir.appending(path: "hooks", directoryHint: .isDirectory)
        try fm.createDirectory(at: hooksDir, withIntermediateDirectories: true)
        let hookURL = hooksDir.appending(path: "pre-commit")

        let escapedBin = cloakExecutable.replacingOccurrences(of: "\"", with: "\\\"")
        let managedBlock = """
        \(hookManagedStart)
        if command -v "\(escapedBin)" >/dev/null 2>&1; then
          "\(escapedBin)" scrub --staged || exit 2
        elif [ -x "/Applications/Cloak.app/Contents/MacOS/cloak" ]; then
          "/Applications/Cloak.app/Contents/MacOS/cloak" scrub --staged || exit 2
        fi
        \(hookManagedEnd)
        """

        if fm.fileExists(atPath: hookURL.path) {
            let existing = try String(contentsOf: hookURL, encoding: .utf8)
            if existing.contains(hookManagedStart) {
                return GitHookInstallResult(hookPath: hookURL.path, alreadyInstalled: true, appendedToExisting: false)
            }
            let separator = existing.hasSuffix("\n") ? "\n" : "\n\n"
            let combined = existing + separator + managedBlock + "\n"
            try Data(combined.utf8).write(to: hookURL, options: .atomic)
            try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: hookURL.path)
            return GitHookInstallResult(hookPath: hookURL.path, alreadyInstalled: false, appendedToExisting: true)
        } else {
            let content = "#!/bin/sh\nset -e\n\n" + managedBlock + "\n"
            try Data(content.utf8).write(to: hookURL, options: .atomic)
            try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: hookURL.path)
            return GitHookInstallResult(hookPath: hookURL.path, alreadyInstalled: false, appendedToExisting: false)
        }
    }

    private static func parseUnifiedHunkNewStart(_ header: String) -> Int? {
        // Matches `@@ -10,2 +42,5 @@ ...` -> 42
        guard let plusIdx = header.firstIndex(of: "+") else { return nil }
        let afterPlus = header[header.index(after: plusIdx)...]
        let digits = afterPlus.prefix(while: { $0.isNumber })
        return Int(digits)
    }
}
