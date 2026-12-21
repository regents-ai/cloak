import CloakControl
import Darwin
import Foundation

public enum NearTraceExporter {
    public static let maxTraceReadBytes = 64 * 1024 * 1024
    public enum Failure: Error, Equatable, Sendable { case notNearChat, noAnsweredTurns, privacyBlocked(String), io(String) }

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
            try Places.rejectSymlinkPath(folder)
            try fm.createDirectory(at: folder, withIntermediateDirectories: true)
            try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
            var values = URLResourceValues(); values.isExcludedFromBackup = true
            var mutableFolder = folder; try mutableFolder.setResourceValues(values)
            let noIndex = folder.appending(path: ".metadata_never_index")
            try Places.rejectSymlinkPath(noIndex)
            if !fm.fileExists(atPath: noIndex.path) {
                try Places.writeOwnerOnlyAtomically(Data(), to: noIndex)
            }
        } catch { throw .io(error.localizedDescription) }
    }

    public static func fileURL(for conversationID: UUID, in folder: URL) -> URL {
        folder.appending(path: "\(conversationID.uuidString.lowercased()).json")
    }

    @discardableResult
    public static func export(
        _ conversation: Conversation,
        to folder: URL,
        model: String? = nil,
        protect: ((Data) throws(Failure) -> Data)? = nil
    ) throws(Failure) -> ExportedFile {
        let raw = try encode(conversation, model: model)
        let data = try protect?(raw) ?? raw
        guard data.count <= maxTraceReadBytes else { throw .io("This trace exceeds 64 MB. Choose a shorter chat.") }
        try prepareFolder(folder)
        let target = fileURL(for: conversation.id, in: folder)
        do {
            try Places.rejectSymlinkPath(target)
            try Places.writeOwnerOnlyAtomically(data, to: target)
            let modified = (try FileManager.default.attributesOfItem(atPath: target.path)[.modificationDate] as? Date) ?? .now
            return ExportedFile(
                conversationID: conversation.id,
                url: target,
                bytes: data.count,
                modifiedAt: modified,
                turnCount: eligibleTurns(in: conversation).count
            )
        } catch { throw .io(error.localizedDescription) }
    }

    public static func remove(conversationID: UUID, from folder: URL) throws(Failure) {
        let target = fileURL(for: conversationID, in: folder)
        do {
            try Places.rejectSymlinkPath(folder)
            try Places.rejectSymlinkPath(target)
            var st = stat()
            guard Darwin.lstat(target.path, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else { return }
            try FileManager.default.removeItem(at: target)
        } catch { throw .io(error.localizedDescription) }
    }

    public static func removeAll(in folder: URL) throws(Failure) {
        let fm = FileManager.default
        guard fm.fileExists(atPath: folder.path) else { return }
        do {
            try Places.rejectSymlinkPath(folder)
            for item in try fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
            where item.pathExtension.lowercased() == "json" {
                var st = stat()
                guard Darwin.lstat(item.path, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else { continue }
                try fm.removeItem(at: item)
            }
        } catch { throw .io(error.localizedDescription) }
    }

    public static func scan(in folder: URL) -> [UUID: ExportedFile] {
        guard (try? Places.rejectSymlinkPath(folder)) != nil else { return [:] }
        guard let items = try? FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles]
        ) else { return [:] }
        var found: [UUID: ExportedFile] = [:]
        for item in items where item.pathExtension.lowercased() == "json" {
            guard let id = UUID(uuidString: item.deletingPathExtension().lastPathComponent) else { continue }
            guard let loaded = readBoundedRegularTrace(at: item) else { continue }
            found[id] = ExportedFile(
                conversationID: id,
                url: item,
                bytes: loaded.bytes,
                modifiedAt: loaded.modifiedAt,
                turnCount: loaded.turnCount
            )
        }
        return found
    }

    public static func estimatedBytes(for conversation: Conversation) -> Int { (try? encode(conversation).count) ?? 0 }

    private static func readBoundedRegularTrace(at url: URL) -> (bytes: Int, modifiedAt: Date, turnCount: Int)? {
        let fd = Darwin.open(url.path, O_RDONLY | O_NOFOLLOW)
        guard fd >= 0 else { return nil }
        defer { Darwin.close(fd) }
        var st = stat()
        guard fstat(fd, &st) == 0,
              (st.st_mode & S_IFMT) == S_IFREG,
              st.st_size >= 0,
              st.st_size <= Int64(maxTraceReadBytes) else {
            return nil
        }
        let expectedBytes = Int(st.st_size)
        var data = Data()
        data.reserveCapacity(expectedBytes)
        var chunk = [UInt8](repeating: 0, count: 65_536)
        while true {
            let n = chunk.withUnsafeMutableBytes { buf in
                Darwin.read(fd, buf.baseAddress, buf.count)
            }
            if n < 0 {
                if errno == EINTR { continue }
                return nil
            }
            if n == 0 { break }
            if data.count + n > maxTraceReadBytes { return nil }
            data.append(chunk, count: n)
        }
        let modifiedAt = Date(
            timeIntervalSince1970: Double(st.st_mtimespec.tv_sec) + Double(st.st_mtimespec.tv_nsec) / 1_000_000_000.0
        )
        let turnCount = (try? JSONSerialization.jsonObject(with: data) as? [[String: Any]])?
            .count { ($0["role"] as? String) == "assistant" } ?? 0
        return (bytes: data.count, modifiedAt: modifiedAt, turnCount: turnCount)
    }
}
