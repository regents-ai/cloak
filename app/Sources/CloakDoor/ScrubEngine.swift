import CloakFFI
import Foundation

/// A single redacted secret hit discovered by `ScrubEngine`. Never retains raw secret values.
public struct ScrubSecretHit: Codable, Equatable, Sendable {
    public let file: String
    public let line: Int
    public let kinds: [String]
    public init(file: String, line: Int, kinds: [String]) { self.file = file; self.line = line; self.kinds = kinds }
}

/// Result of installing or checking the reversible `cloak scrub --staged` Git pre-commit hook.
public struct GitHookInstallResult: Codable, Equatable, Sendable {
    public let hookPath: String
    public let alreadyInstalled: Bool
    public let appendedToExisting: Bool
    public init(hookPath: String, alreadyInstalled: Bool, appendedToExisting: Bool) {
        self.hookPath = hookPath; self.alreadyInstalled = alreadyInstalled; self.appendedToExisting = appendedToExisting
    }
}

/// Zero-network secret/PII scanner, staged diff scanner, and Git pre-commit hook helper backed by `cloak-core`.
public enum ScrubEngine {
    public static let hookManagedStart = "# >>> cloak-scrub-hook >>>"
    public static let hookManagedEnd = "# <<< cloak-scrub-hook <<<"

    private struct ScrubTextOut: Decodable { let scrubbed: String; let secretCount: Int; let entityCount: Int }

    public static func scanLines(in text: String, filename: String) -> [ScrubSecretHit] {
        (try? CloakFFI.invoke("scrub_engine.scan_lines", params: ["text": text, "filename": filename])) ?? []
    }

    public static func scanUnifiedDiff(_ diff: String) -> [ScrubSecretHit] {
        (try? CloakFFI.invoke("scrub_engine.scan_unified_diff", params: ["diff": diff])) ?? []
    }

    public static func scrubText(
        _ text: String,
        maskEntities: Bool = false,
        privateTerms: [String] = []
    ) -> (scrubbed: String, secretCount: Int, entityCount: Int) {
        struct Params: Encodable { let text: String; let maskEntities: Bool; let privateTerms: [String] }
        guard let out: ScrubTextOut = try? CloakFFI.invoke(
            "scrub_engine.scrub_text",
            params: Params(text: text, maskEntities: maskEntities, privateTerms: privateTerms)
        ) else {
            return (text, 0, 0)
        }
        return (out.scrubbed, out.secretCount, out.entityCount)
    }

    public static func installGitPreCommitHook(in repoRoot: URL, cloakExecutable: String = "cloak") throws -> GitHookInstallResult {
        do {
            return try CloakFFI.invoke(
                "scrub_engine.install_git_hook",
                params: ["repoRoot": repoRoot.path, "cloakBin": cloakExecutable]
            )
        } catch {
            throw NSError(domain: "CloakScrub", code: 1, userInfo: [NSLocalizedDescriptionKey: error.localizedDescription])
        }
    }
}
