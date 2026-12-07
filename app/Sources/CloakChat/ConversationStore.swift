import CloakControl
import CryptoKit
import Foundation

public struct ConversationStore: Sendable {
    public let folder: URL
    private let key: SymmetricKey
    static let suffix = ".conversation"

    public enum Entry: Sendable, Equatable { case conversation(Conversation), unreadable(UUID) }

    public init(folder: URL, key: SymmetricKey) { self.folder = folder; self.key = key }

    public static func ids(in folder: URL) throws -> [UUID] {
        guard FileManager.default.fileExists(atPath: folder.path) else { return [] }
        return try FileManager.default.contentsOfDirectory(atPath: folder.path).compactMap { name in
            name.hasSuffix(suffix) ? UUID(uuidString: String(name.dropLast(suffix.count))) : nil
        }
    }

    public func load() throws -> [Entry] {
        try Self.ids(in: folder).map { id in
            guard let sealed = try? Data(contentsOf: file(id)), let conv = unseal(sealed, id) else { return .unreadable(id) }
            return .conversation(conv)
        }
    }

    public func save(_ conversation: Conversation) throws {
        try Places.makeOwnerOnly(folder)
        let sealed = try ChaChaPoly.seal(
            try JSONEncoder().encode(conversation), using: key, authenticating: Self.tag(conversation.id)
        ).combined
        try Self.replace(file(conversation.id), with: sealed)
    }

    package static func replace(_ file: URL, with data: Data) throws {
        let partial = file.deletingLastPathComponent().appending(path: ".\(UUID().uuidString).partial")
        let fd = open(partial.path, O_WRONLY | O_CREAT | O_EXCL, 0o600)
        guard fd >= 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        do {
            try handle.write(contentsOf: data); try handle.synchronize(); try handle.close()
            guard rename(partial.path, file.path) == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        } catch {
            try? FileManager.default.removeItem(at: partial); throw error
        }
    }

    public func delete(_ id: UUID) throws {
        do { try FileManager.default.removeItem(at: file(id)) } catch CocoaError.fileNoSuchFile {}
    }

    func file(_ id: UUID) -> URL { folder.appending(path: id.uuidString + Self.suffix) }

    private func unseal(_ sealed: Data, _ id: UUID) -> Conversation? {
        guard let box = try? ChaChaPoly.SealedBox(combined: sealed),
              let plain = try? ChaChaPoly.open(box, using: key, authenticating: Self.tag(id)),
              let conv = try? JSONDecoder().decode(Conversation.self, from: plain), conv.id == id else { return nil }
        return conv
    }

    private static func tag(_ id: UUID) -> Data { Data(id.uuidString.utf8) }

    public static func key(
        for folder: URL, alsoSealed: [URL] = [],
        find: () async throws -> SymmetricKey?, make: () async throws -> SymmetricKey
    ) async throws -> SymmetricKey? {
        if let key = try await find() { return key }
        guard try ids(in: folder).isEmpty,
              !alsoSealed.contains(where: { FileManager.default.fileExists(atPath: $0.path) }) else { return nil }
        return try await make()
    }
}
