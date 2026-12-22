import CryptoKit
import Foundation

/// One model entry of `reference/models.json`, which is built into the worker:
/// the files the worker may load, the chat template settings frozen with
/// them, and what the model does: rewords, under its grammar, or answers
/// Local Llama chats, or both.
public struct ModelPin: Sendable {
    public struct File: Decodable, Sendable {
        public let path: String
        let size: Int
        let sha256: String
    }

    /// The reply grammar a model decodes under (decision 9 in docs/plan.md):
    /// a file in reference/, pinned by its sha256.
    public struct Grammar: Decodable, Sendable {
        public let file: String
        public let sha256: String
    }

    /// What the worker needs of a model that answers Local Llama chats
    /// (decision 21): the most tokens a conversation and its answer take
    /// together.
    public struct Answers: Decodable, Sendable {
        public let contextTokens: UInt32

        enum CodingKeys: String, CodingKey {
            case contextTokens = "context_tokens"
        }
    }

    /// A chat template setting's value as JSON text, as llama.cpp takes
    /// `chat_template_kwargs`: a boolean, a number or a string.
    public struct Setting: Decodable, Sendable {
        public let json: String

        public init(from decoder: any Decoder) throws {
            let value = try decoder.singleValueContainer()
            let encoded =
                if let bool = try? value.decode(Bool.self) {
                    try JSONEncoder().encode(bool)
                } else if let whole = try? value.decode(Int.self) {
                    try JSONEncoder().encode(whole)
                } else if let number = try? value.decode(Double.self) {
                    try JSONEncoder().encode(number)
                } else {
                    try JSONEncoder().encode(value.decode(String.self))
                }
            json = String(decoding: encoded, as: UTF8.self)
        }
    }

    /// Which local inference worker runs this model.
    public enum EngineKind: String, Decodable, Sendable, Equatable {
        case llama
        case vmlx
        case nano
        case external

        public init(from decoder: any Decoder) throws {
            let raw = try decoder.singleValueContainer().decode(String.self)
            switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "llama", "llama.cpp": self = .llama
            case "vmlx": self = .vmlx
            case "nano": self = .nano
            default: self = .external
            }
        }
    }

    public let name: String
    public let engine: EngineKind
    public let files: [File]
    public let chatTemplateContext: [String: Setting]
    /// Nil for a model that never rewords.
    public let grammar: Grammar?
    /// Nil for a model that never answers Local Llama chats.
    public let answers: Answers?
    /// Optional pinned uncensored LoRA adapter file for this model; nil when none is defined.
    public let unfilteredLora: File?
    /// Recommended LoRA scaling factor (defaults to 1.0 when unspecified in `models.json`).
    public let unfilteredLoraScale: Float

    /// Only models the worker runs carry frozen chat template settings
    /// (`chat_template_context`), and a reply grammar, what it needs to
    /// answer Local Llama chats, or both; the reference model and the
    /// checkpoints the models take files from are pinned for provenance only.
    public static func load(name: String) throws -> ModelPin {
        struct Entry: Decodable {
            let name: String
            let engine: EngineKind?
            let files: [File]
            let chat_template_context: [String: Setting]?
            let grammar: Grammar?
            let answers: Answers?
            let unfiltered_lora: String?
            let scale: Float?
        }
        struct Manifest: Decodable { let models: [Entry] }
        let models = try JSONDecoder().decode(Manifest.self, from: Data(PackageResources.models_json)).models
        guard let entry = models.first(where: { $0.name == name }) else {
            throw WorkerError("no pinned model named \(name)")
        }
        guard let context = entry.chat_template_context, entry.grammar != nil || entry.answers != nil else {
            throw WorkerError("\(name) is not a model the worker runs")
        }
        let loraFile: File?
        let loraScale: Float
        if let loraName = entry.unfiltered_lora {
            guard let loraEntry = models.first(where: { $0.name == loraName }), let file = loraEntry.files.first else {
                throw WorkerError("\(name) names an unknown unfiltered LoRA \(loraName)")
            }
            loraFile = file
            loraScale = (loraEntry.scale.flatMap { $0.isFinite && $0 > 0 ? $0 : nil }) ?? 1.0
        } else {
            loraFile = nil
            loraScale = 1.0
        }
        return ModelPin(
            name: entry.name, engine: entry.engine ?? .llama, files: entry.files, chatTemplateContext: context,
            grammar: entry.grammar, answers: entry.answers, unfilteredLora: loraFile, unfilteredLoraScale: loraScale)
    }

    /// Verifies an optional LoRA adapter file against this model's pinned
    /// `unfilteredLora` size and sha256.
    public func verifyLora(file url: URL) throws {
        guard let pinned = unfilteredLora else {
            throw WorkerError("\(name) does not pin a LoRA adapter")
        }
        let values = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard values.isRegularFile == true, values.fileSize == pinned.size, try digest(url) == pinned.sha256 else {
            throw WorkerError("\(url.lastPathComponent) does not match the pinned LoRA")
        }
    }

    /// The directory must hold exactly the pinned files, as regular files with
    /// the pinned size and sha256. Anything else stops the worker.
    public func verify(directory: URL) throws {
        var found = Set<String>()
        let keys: [URLResourceKey] = [.isRegularFileKey, .isDirectoryKey]
        // The sandbox hides folders outside the models folder; an unreadable
        // folder must fail as unreadable, not look empty.
        var unreadable: URL?
        guard let entries = FileManager.default.enumerator(
            at: directory, includingPropertiesForKeys: keys, options: [],
            errorHandler: { url, _ in unreadable = url; return false })
        else {
            throw WorkerError("cannot read \(directory.path)")
        }
        let root = directory.standardizedFileURL.path + "/"
        for case let url as URL in entries {
            let values = try url.resourceValues(forKeys: Set(keys))
            if values.isDirectory == true { continue }
            // Opening a model folder in Finder creates .DS_Store; ignore it so
            // inspecting the folder never bricks the pinned worker check.
            if url.lastPathComponent == ".DS_Store" { continue }
            let path = String(url.standardizedFileURL.path.dropFirst(root.count))
            guard values.isRegularFile == true else { throw WorkerError("\(path) is not a regular file") }
            found.insert(path)
        }
        if let unreadable { throw WorkerError("cannot read \(unreadable.path)") }
        let pinned = Set(files.map(\.path))
        guard found == pinned else {
            let extra = found.subtracting(pinned).sorted(), missing = pinned.subtracting(found).sorted()
            throw WorkerError("files differ from the pin: extra \(extra), missing \(missing)")
        }
        for file in files {
            let url = directory.appending(path: file.path)
            let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize
            guard size == file.size, try digest(url) == file.sha256 else {
                throw WorkerError("\(file.path) does not match the pin")
            }
        }
    }

    /// The file's sha256, read 8 MiB at a time. FileHandle's reads are
    /// autoreleased, so each block is read inside a pool of its own and is
    /// gone before the next is read. Without one every block stayed until the
    /// thread next drained its pool: the whole file, which the worker then
    /// held beside the model as it loaded.
    private func digest(_ url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var hash = SHA256()
        while try autoreleasepool(invoking: {
            guard let block = try handle.read(upToCount: 8 << 20), !block.isEmpty else { return false }
            hash.update(data: block)
            return true
        }) {}
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

public struct WorkerError: Error, CustomStringConvertible {
    public let description: String
    public init(_ description: String) { self.description = description }
}
