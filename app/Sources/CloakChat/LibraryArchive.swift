import CommonCrypto
import CryptoKit
import Foundation

/// Portable encrypted archive (`.cloaklibrary`) for Library collections (v1) and full
/// local intelligence backups including Portable AI Profile, Memory, Projects, and Recipes (v2).
public enum LibraryArchive {
    public struct Invalid: LocalizedError {
        public let errorDescription: String?
        init(_ message: String) { errorDescription = message }
    }

    public struct File: Codable, Equatable, Sendable {
        public let path: String
        public let data: Data

        public init(path: String, data: Data) {
            self.path = path
            self.data = data
        }
    }

    /// Full portable personal intelligence payload sealed inside v2 `.cloaklibrary` archives.
    public struct IntelligenceBundle: Codable, Equatable, Sendable {
        public let profile: PortableAIProfile
        public let userMemory: String
        public let notesMemory: String
        public let projects: [ProjectProfile]
        public let recipes: [RenewalRecipe]
        public let inboxItems: [PrivateInboxItem]?
        public let exportedAt: Date

        public init(
            profile: PortableAIProfile,
            userMemory: String,
            notesMemory: String,
            projects: [ProjectProfile],
            recipes: [RenewalRecipe],
            inboxItems: [PrivateInboxItem]? = nil,
            exportedAt: Date = .now
        ) {
            self.profile = profile
            self.userMemory = userMemory
            self.notesMemory = notesMemory
            self.projects = projects
            self.recipes = recipes
            self.inboxItems = inboxItems
            self.exportedAt = exportedAt
        }

        public var isEmpty: Bool {
            profile.items.isEmpty
                && userMemory.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && notesMemory.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && projects.isEmpty
                && recipes.isEmpty
                && (inboxItems?.isEmpty ?? true)
        }
    }

    public struct RestoreOutcome: Sendable {
        public let version: Int
        public let restoredFolder: URL?
        public let intelligence: IntelligenceBundle?
    }

    private struct Payload: Codable { let files: [File] }
    private struct IntelligencePayload: Codable {
        let files: [File]
        let intelligence: IntelligenceBundle
    }
    private struct Envelope: Codable {
        let format: String
        let version: Int
        let salt: Data
        let nonce: Data
        let ciphertext: Data
    }

    private static let format = "sh.regents.cloak.library"
    private static let aadV1 = Data("sh.regents.cloak.library/1".utf8)
    private static let aadV2 = Data("sh.regents.cloak.library/2".utf8)
    public static let byteLimit = 64 * 1024 * 1024
    public static let archiveLimit = 128 * 1024 * 1024

    private static func components(_ path: String) throws -> [String] {
        let parts = path.components(separatedBy: "/")
        let badNames = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"] + (1...9).flatMap { ["LPT\($0)", "COM\($0)"] }
        for part in parts {
            guard !part.isEmpty, !part.hasPrefix("."), !part.hasSuffix("."), !part.hasSuffix(" "),
                  !part.contains(where: { "\\:*?\"<>|".contains($0) || $0.isNewline }),
                  part.unicodeScalars.allSatisfy({ !CharacterSet.controlCharacters.contains($0) }),
                  !badNames.contains(part.components(separatedBy: ".")[0].uppercased()) else {
                throw Invalid("The collection contains a filename that cannot be restored safely.")
            }
        }
        guard LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/" + path)) else {
            throw Invalid("This file type is excluded from Library collections.")
        }
        return parts
    }

    public static func contents(
        folder: URL,
        index: LocalFolderRAGIndex = .shared,
        check: @Sendable () throws -> Void = {}
    ) throws -> [File] {
        try check()
        let root = try ApprovedCollectionDirectory(folder)
        let docs = try index.documents(folders: [root.url.path]) {
            try check()
            try root.check()
        }
        var files = [File](), total = 0
        for doc in docs {
            try check()
            let relative = try root.relativePath(of: doc.sourceURL)
            _ = try components(relative)
            let bytes = try root.read(doc.sourceURL, limit: byteLimit - total)
            total += bytes.count
            files.append(File(path: relative, data: bytes))
        }
        try check()
        try root.check()
        guard !files.isEmpty else { throw Invalid("This folder has no indexed documents to export.") }
        return files
    }

    private static func key(_ password: String, salt: Data) throws -> SymmetricKey {
        let pass = Array(password.utf8), saltBytes = Array(salt)
        var key = [UInt8](repeating: 0, count: 32)
        let status = pass.withUnsafeBytes { p in
            CCKeyDerivationPBKDF(
                CCPBKDFAlgorithm(kCCPBKDF2),
                p.bindMemory(to: Int8.self).baseAddress,
                p.count,
                saltBytes,
                saltBytes.count,
                CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256),
                600_000,
                &key,
                32
            )
        }
        guard status == kCCSuccess else { throw Invalid("The archive key could not be created.") }
        return SymmetricKey(data: key)
    }

    /// Seals an encrypted v1 `.cloaklibrary` archive of collection files.
    public static func seal(_ files: [File], password: String) throws -> Data {
        guard password.count >= 12 else { throw Invalid("Use a passphrase of at least 12 characters.") }
        try validate(files, allowEmpty: false)
        let salt = Data((0..<16).map { _ in UInt8.random(in: 0...255) })
        let box = try AES.GCM.seal(
            JSONEncoder().encode(Payload(files: files)),
            using: key(password, salt: salt),
            authenticating: aadV1
        )
        return try JSONEncoder().encode(
            Envelope(format: format, version: 1, salt: salt, nonce: Data(box.nonce), ciphertext: box.ciphertext + box.tag)
        )
    }

    /// Seals an encrypted v2 `.cloaklibrary` archive containing Portable AI Profile, Memory, Projects,
    /// saved Recipes, and optionally indexed collection files.
    public static func sealIntelligence(
        _ bundle: IntelligenceBundle,
        files: [File] = [],
        password: String
    ) throws -> Data {
        guard password.count >= 12 else { throw Invalid("Use a passphrase of at least 12 characters.") }
        guard !bundle.isEmpty || !files.isEmpty else {
            throw Invalid("There is no profile, memory, project, recipe, or collection data to export.")
        }
        if !files.isEmpty {
            try validate(files, allowEmpty: true)
        }
        let encoder = JSONEncoder()
        let plain = try encoder.encode(IntelligencePayload(files: files, intelligence: bundle))
        guard plain.count <= byteLimit + 16 * 1024 * 1024 else {
            throw Invalid("The backup exceeds the local archive size limit.")
        }
        let salt = Data((0..<16).map { _ in UInt8.random(in: 0...255) })
        let box = try AES.GCM.seal(plain, using: key(password, salt: salt), authenticating: aadV2)
        return try JSONEncoder().encode(
            Envelope(format: format, version: 2, salt: salt, nonce: Data(box.nonce), ciphertext: box.ciphertext + box.tag)
        )
    }

    private static func validate(_ files: [File], allowEmpty: Bool) throws {
        if allowEmpty && files.isEmpty { return }
        guard (1...4_000).contains(files.count) else {
            throw Invalid("The archive must contain between 1 and 4,000 source files.")
        }
        var seen = Set<String>(), directories = Set<String>(), total = 0
        for file in files {
            let parts = try components(file.path)
            let path = parts.map { $0.precomposedStringWithCanonicalMapping.lowercased() }
            let name = path.joined(separator: "/")
            guard !directories.contains(name), seen.insert(name).inserted else {
                throw Invalid("The archive contains conflicting paths.")
            }
            for end in 1..<path.count {
                let parent = path[..<end].joined(separator: "/")
                guard !seen.contains(parent) else { throw Invalid("The archive contains conflicting paths.") }
                directories.insert(parent)
            }
            guard file.data.count <= byteLimit - total else { throw Invalid("The collection exceeds 64 MiB.") }
            total += file.data.count
        }
    }

    /// Restores a v1 collection archive into `parent` and returns the newly created folder URL.
    public static func restore(_ archive: Data, password: String, into parent: URL) throws -> URL {
        let outcome = try open(archive, password: password, into: parent)
        guard let folder = outcome.restoredFolder else {
            throw Invalid("This backup contains intelligence data without a document folder. Use Restore Intelligence instead.")
        }
        return folder
    }

    /// Opens either a v1 collection archive or a v2 intelligence backup archive.
    /// If the archive contains files and `parent` is provided, writes the files into a fresh folder under `parent`.
    public static func open(
        _ archive: Data,
        password: String,
        into parent: URL? = nil
    ) throws -> RestoreOutcome {
        guard archive.count <= archiveLimit,
              let envelope = try? JSONDecoder().decode(Envelope.self, from: archive),
              envelope.format == format,
              (envelope.version == 1 || envelope.version == 2),
              envelope.salt.count == 16,
              envelope.nonce.count == 12,
              envelope.ciphertext.count >= 16
        else { throw Invalid("Unsupported or damaged Library archive.") }

        let bytes = envelope.ciphertext
        let box = try AES.GCM.SealedBox(
            nonce: AES.GCM.Nonce(data: envelope.nonce),
            ciphertext: bytes.dropLast(16),
            tag: bytes.suffix(16)
        )
        let aad = envelope.version == 2 ? aadV2 : aadV1
        guard let plain = try? AES.GCM.open(box, using: key(password, salt: envelope.salt), authenticating: aad) else {
            throw Invalid("The passphrase is incorrect or the archive was changed.")
        }

        if envelope.version == 1 {
            let files = try JSONDecoder().decode(Payload.self, from: plain).files
            try validate(files, allowEmpty: false)
            guard let parent else {
                throw Invalid("Choose a destination folder to restore this document collection.")
            }
            let restored = try writeRestoredFiles(files, into: parent)
            return RestoreOutcome(version: 1, restoredFolder: restored, intelligence: nil)
        }

        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { dec in
            let container = try dec.singleValueContainer()
            if let refSeconds = try? container.decode(Double.self) {
                return Date(timeIntervalSinceReferenceDate: refSeconds)
            }
            if let iso = try? container.decode(String.self) {
                let frac = ISO8601DateFormatter()
                frac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
                if let d = frac.date(from: iso) { return d }
                let plain = ISO8601DateFormatter()
                plain.formatOptions = [.withInternetDateTime]
                if let d = plain.date(from: iso) { return d }
            }
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Expected Apple reference-date number or ISO-8601 date string."
            )
        }
        let payload = try decoder.decode(IntelligencePayload.self, from: plain)
        try validate(payload.files, allowEmpty: true)
        let restoredFolder: URL?
        if !payload.files.isEmpty, let parent {
            restoredFolder = try writeRestoredFiles(payload.files, into: parent)
        } else {
            restoredFolder = nil
        }
        return RestoreOutcome(version: 2, restoredFolder: restoredFolder, intelligence: payload.intelligence)
    }

    private static func writeRestoredFiles(_ files: [File], into parent: URL) throws -> URL {
        let fm = FileManager.default, id = UUID().uuidString
        let temporary = parent.appendingPathComponent(".cloak-restore-" + id)
        let result = parent.appendingPathComponent("Cloak Library " + id.prefix(8))
        try fm.createDirectory(at: temporary, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        do {
            for file in files {
                let target = temporary.appendingPathComponent(file.path)
                try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
                try file.data.write(to: target, options: .withoutOverwriting)
            }
            try fm.moveItem(at: temporary, to: result)
        } catch {
            try? fm.removeItem(at: temporary)
            throw error
        }
        return result
    }
}
