import CommonCrypto
import CryptoKit
import Foundation

public enum LibraryArchive {
    public struct Invalid: LocalizedError {
        public let errorDescription: String?
        init(_ message: String) { errorDescription = message }
    }

    public struct File: Codable, Equatable, Sendable {
        public let path: String
        public let data: Data
        public init(path: String, data: Data) { self.path = path; self.data = data }
    }

    public struct IntelligenceBundle: Codable, Equatable, Sendable {
        public let profile: PortableAIProfile
        public let userMemory, notesMemory: String
        public let projects: [ProjectProfile]
        public let recipes: [RenewalRecipe]
        public let inboxItems: [PrivateInboxItem]?
        public let exportedAt: Date

        public init(
            profile: PortableAIProfile, userMemory: String, notesMemory: String,
            projects: [ProjectProfile], recipes: [RenewalRecipe],
            inboxItems: [PrivateInboxItem]? = nil, exportedAt: Date = .now
        ) {
            self.profile = profile; self.userMemory = userMemory; self.notesMemory = notesMemory
            self.projects = projects; self.recipes = recipes; self.inboxItems = inboxItems; self.exportedAt = exportedAt
        }

        public var isEmpty: Bool {
            profile.items.isEmpty && userMemory.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && notesMemory.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && projects.isEmpty && recipes.isEmpty && (inboxItems?.isEmpty ?? true)
        }
    }

    public struct RestoreOutcome: Sendable {
        public let version: Int
        public let restoredFolder: URL?
        public let intelligence: IntelligenceBundle?
    }

    private struct Payload: Codable { let files: [File] }
    private struct IntelligencePayload: Codable { let files: [File]; let intelligence: IntelligenceBundle }
    private struct Envelope: Codable { let format: String; let version: Int; let salt, nonce, ciphertext: Data }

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
                  !badNames.contains(part.components(separatedBy: ".")[0].uppercased())
            else { throw Invalid("The collection contains a filename that cannot be restored safely.") }
        }
        guard LocalFolderRAGIndex.isAllowedFile(URL(filePath: "/" + path)) else {
            throw Invalid("This file type is excluded from Library collections.")
        }
        return parts
    }

    public static func contents(folder: URL, index: LocalFolderRAGIndex = .shared, check: @Sendable () throws -> Void = {}) throws -> [File] {
        try check()
        let root = try ApprovedCollectionDirectory(folder)
        let docs = try index.documents(folders: [root.url.path]) { try check(); try root.check() }
        var files = [File](), total = 0
        for doc in docs {
            try check()
            let relative = try root.relativePath(of: doc.sourceURL)
            _ = try components(relative)
            let bytes = try root.read(doc.sourceURL, limit: byteLimit - total)
            total += bytes.count
            files.append(File(path: relative, data: bytes))
        }
        try check(); try root.check()
        guard !files.isEmpty else { throw Invalid("This folder has no indexed documents to export.") }
        return files
    }

    private static func key(_ password: String, salt: Data) throws -> SymmetricKey {
        let pass = Array(password.utf8), saltBytes = Array(salt)
        var derived = [UInt8](repeating: 0, count: 32)
        let status = pass.withUnsafeBytes { p in
            CCKeyDerivationPBKDF(
                CCPBKDFAlgorithm(kCCPBKDF2), p.bindMemory(to: Int8.self).baseAddress, p.count,
                saltBytes, saltBytes.count, CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256), 600_000, &derived, 32)
        }
        guard status == kCCSuccess else { throw Invalid("The archive key could not be created.") }
        return SymmetricKey(data: derived)
    }

    private static func sealEnvelope(plain: Data, version: Int, aad: Data, password: String) throws -> Data {
        let salt = Data((0..<16).map { _ in UInt8.random(in: 0...255) })
        let box = try AES.GCM.seal(plain, using: key(password, salt: salt), authenticating: aad)
        return try JSONEncoder().encode(Envelope(format: format, version: version, salt: salt, nonce: Data(box.nonce), ciphertext: box.ciphertext + box.tag))
    }

    public static func seal(_ files: [File], password: String) throws -> Data {
        guard password.count >= 12 else { throw Invalid("Use a passphrase of at least 12 characters.") }
        try validate(files, allowEmpty: false)
        return try sealEnvelope(plain: JSONEncoder().encode(Payload(files: files)), version: 1, aad: aadV1, password: password)
    }

    public static func sealIntelligence(_ bundle: IntelligenceBundle, files: [File] = [], password: String) throws -> Data {
        guard password.count >= 12 else { throw Invalid("Use a passphrase of at least 12 characters.") }
        guard !bundle.isEmpty || !files.isEmpty else {
            throw Invalid("There is no profile, memory, project, recipe, or collection data to export.")
        }
        if !files.isEmpty { try validate(files, allowEmpty: true) }
        let plain = try JSONEncoder().encode(IntelligencePayload(files: files, intelligence: bundle))
        guard plain.count <= byteLimit + 16 * 1024 * 1024 else { throw Invalid("The backup exceeds the local archive size limit.") }
        return try sealEnvelope(plain: plain, version: 2, aad: aadV2, password: password)
    }

    private static func validate(_ files: [File], allowEmpty: Bool) throws {
        if allowEmpty && files.isEmpty { return }
        guard (1...4_000).contains(files.count) else { throw Invalid("The archive must contain between 1 and 4,000 source files.") }
        var seen = Set<String>(), directories = Set<String>(), total = 0
        for file in files {
            let path = try components(file.path).map { $0.precomposedStringWithCanonicalMapping.lowercased() }
            let name = path.joined(separator: "/")
            guard !directories.contains(name), seen.insert(name).inserted else { throw Invalid("The archive contains conflicting paths.") }
            for end in 1..<path.count {
                let parent = path[..<end].joined(separator: "/")
                guard !seen.contains(parent) else { throw Invalid("The archive contains conflicting paths.") }
                directories.insert(parent)
            }
            guard file.data.count <= byteLimit - total else { throw Invalid("The collection exceeds 64 MiB.") }
            total += file.data.count
        }
    }

    public static func restore(_ archive: Data, password: String, into parent: URL) throws -> URL {
        let outcome = try open(archive, password: password, into: parent)
        guard let folder = outcome.restoredFolder else {
            throw Invalid("This backup contains intelligence data without a document folder. Use Restore Intelligence instead.")
        }
        return folder
    }

    public static func open(_ archive: Data, password: String, into parent: URL? = nil) throws -> RestoreOutcome {
        guard archive.count <= archiveLimit, let env = try? JSONDecoder().decode(Envelope.self, from: archive),
              env.format == format, (env.version == 1 || env.version == 2),
              env.salt.count == 16, env.nonce.count == 12, env.ciphertext.count >= 16
        else { throw Invalid("Unsupported or damaged Library archive.") }
        let box = try AES.GCM.SealedBox(nonce: AES.GCM.Nonce(data: env.nonce), ciphertext: env.ciphertext.dropLast(16), tag: env.ciphertext.suffix(16))
        guard let plain = try? AES.GCM.open(box, using: key(password, salt: env.salt), authenticating: env.version == 2 ? aadV2 : aadV1) else {
            throw Invalid("The passphrase is incorrect or the archive was changed.")
        }
        if env.version == 1 {
            let files = try JSONDecoder().decode(Payload.self, from: plain).files
            try validate(files, allowEmpty: false)
            guard let parent else { throw Invalid("Choose a destination folder to restore this document collection.") }
            return RestoreOutcome(version: 1, restoredFolder: try writeRestoredFiles(files, into: parent), intelligence: nil)
        }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { dec in
            let c = try dec.singleValueContainer()
            if let ref = try? c.decode(Double.self) { return Date(timeIntervalSinceReferenceDate: ref) }
            if let iso = try? c.decode(String.self), let d = Venice.parseISO8601(iso) { return d }
            throw DecodingError.dataCorruptedError(in: c, debugDescription: "Expected Apple reference-date number or ISO-8601 date string.")
        }
        let payload = try decoder.decode(IntelligencePayload.self, from: plain)
        try validate(payload.files, allowEmpty: true)
        let restoredFolder = (!payload.files.isEmpty && parent != nil) ? try writeRestoredFiles(payload.files, into: parent!) : nil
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
            try? fm.removeItem(at: temporary); throw error
        }
        return result
    }
}
