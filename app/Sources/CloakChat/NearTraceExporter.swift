import CloakControl
import Foundation

public enum NearTraceExporter {
    public enum Failure: Error, Equatable, Sendable { case notNearChat, noAnsweredTurns, io(String) }

    public struct ExportedFile: Sendable, Equatable {
        public let conversationID: UUID
        public let url: URL
        public let bytes: Int
        public let modifiedAt: Date
        public let turnCount: Int
    }

    public static func eligibleTurns(in conversation: Conversation) -> [Turn] {
        guard conversation.isNear, !conversation.isAgent else { return [] }
        return conversation.turns.filter { turn in
            guard let answer = turn.answer else { return false }
            return !turn.sent.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && !answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
    }

    public static func encode(_ conversation: Conversation, model: String? = nil) throws(Failure) -> Data {
        guard conversation.isNear, !conversation.isAgent else { throw .notNearChat }
        let answered = eligibleTurns(in: conversation)
        guard !answered.isEmpty else { throw .noAnsweredTurns }
        var records: [[String: String]] = [["role": "meta", "source": "cloak", "model": model ?? conversation.nearModel ?? Near.model]]
        records.reserveCapacity(1 + answered.count * 2)
        let rfc3339 = Date.ISO8601FormatStyle(timeZone: .gmt)
        var step = 0
        for turn in answered {
            guard let answer = turn.answer else { continue }
            records.append(["role": "user", "timestamp": rfc3339.format(conversation.created.addingTimeInterval(Double(step))), "content": turn.sent])
            step += 1
            records.append(["role": "assistant", "timestamp": rfc3339.format(conversation.created.addingTimeInterval(Double(step))), "content": answer])
            step += 1
        }
        do { return try JSONSerialization.data(withJSONObject: records, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]) }
        catch { throw .io("Couldn't serialize trace: \(error.localizedDescription)") }
    }

    public static func prepareFolder(_ folder: URL) throws(Failure) {
        let fm = FileManager.default
        do {
            try fm.createDirectory(at: folder, withIntermediateDirectories: true)
            try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
            var values = URLResourceValues(); values.isExcludedFromBackup = true
            var mutableFolder = folder; try mutableFolder.setResourceValues(values)
            let noIndex = folder.appending(path: ".metadata_never_index")
            if !fm.fileExists(atPath: noIndex.path) {
                try Data().write(to: noIndex, options: .atomic)
                try? fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: noIndex.path)
            }
        } catch { throw .io(error.localizedDescription) }
    }

    public static func fileURL(for conversationID: UUID, in folder: URL) -> URL {
        folder.appending(path: "\(conversationID.uuidString.lowercased()).json")
    }

    @discardableResult
    public static func export(_ conversation: Conversation, to folder: URL, model: String? = nil) throws(Failure) -> ExportedFile {
        let data = try encode(conversation, model: model)
        try prepareFolder(folder)
        let target = fileURL(for: conversation.id, in: folder)
        do {
            try Places.writeOwnerOnlyAtomically(data, to: target)
            let modified = (try FileManager.default.attributesOfItem(atPath: target.path)[.modificationDate] as? Date) ?? .now
            return ExportedFile(conversationID: conversation.id, url: target, bytes: data.count, modifiedAt: modified, turnCount: eligibleTurns(in: conversation).count)
        } catch { throw .io(error.localizedDescription) }
    }

    public static func remove(conversationID: UUID, from folder: URL) throws(Failure) {
        let target = fileURL(for: conversationID, in: folder)
        guard FileManager.default.fileExists(atPath: target.path) else { return }
        do { try FileManager.default.removeItem(at: target) } catch { throw .io(error.localizedDescription) }
    }

    public static func removeAll(in folder: URL) throws(Failure) {
        let fm = FileManager.default
        guard fm.fileExists(atPath: folder.path) else { return }
        do {
            for item in try fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) where item.pathExtension.lowercased() == "json" {
                try fm.removeItem(at: item)
            }
        } catch { throw .io(error.localizedDescription) }
    }

    public static func scan(in folder: URL) -> [UUID: ExportedFile] {
        guard let items = try? FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.fileSizeKey, .contentModificationDateKey], options: [.skipsHiddenFiles]
        ) else { return [:] }
        var found: [UUID: ExportedFile] = [:]
        for item in items where item.pathExtension.lowercased() == "json" {
            guard let id = UUID(uuidString: item.deletingPathExtension().lastPathComponent) else { continue }
            let vals = try? item.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
            found[id] = ExportedFile(
                conversationID: id, url: item, bytes: vals?.fileSize ?? 0,
                modifiedAt: vals?.contentModificationDate ?? .distantPast, turnCount: exportedTurnCount(at: item))
        }
        return found
    }

    public static func estimatedBytes(for conversation: Conversation) -> Int { (try? encode(conversation).count) ?? 0 }

    private static func exportedTurnCount(at url: URL) -> Int {
        guard let data = try? Data(contentsOf: url), let records = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return 0 }
        return records.count { ($0["role"] as? String) == "assistant" }
    }
}
