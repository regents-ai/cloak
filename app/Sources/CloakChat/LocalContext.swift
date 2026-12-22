import AppKit
import AVFoundation
import CloakControl
import CloakFFI
import Compression
import Contacts
import CoreMedia
import Darwin
import EventKit
import Foundation
import ImageIO
import PDFKit
import Speech
import UniformTypeIdentifiers
import Vision

/// Hermes-compatible local memory (`USER.md` and `MEMORY.md`), owner-only, Local Mode only.
public struct LocalMemoryStore: Sendable {
    public static let userLimit = 1_375, memoryLimit = 2_200
    public let folder: URL, hermesFolder: URL

    public init(folder: URL = Self.defaultFolder, hermesFolder: URL = Self.defaultHermesFolder) {
        self.folder = folder; self.hermesFolder = hermesFolder
    }

    public static var defaultFolder: URL { Places.support.appending(path: "memories", directoryHint: .isDirectory) }
    public static var defaultHermesFolder: URL { FileManager.default.homeDirectoryForCurrentUser.appending(path: ".hermes/memories", directoryHint: .isDirectory) }
    public var userFile: URL { folder.appending(path: "USER.md") }
    public var memoryFile: URL { folder.appending(path: "MEMORY.md") }
    public var hermesUserFile: URL { hermesFolder.appending(path: "USER.md") }
    public var hermesMemoryFile: URL { hermesFolder.appending(path: "MEMORY.md") }

    public struct Contents: Equatable, Sendable {
        public var user: String, memory: String
        public init(user: String = "", memory: String = "") { self.user = user; self.memory = memory }
        public var isEmpty: Bool { user.trimmed.isEmpty && memory.trimmed.isEmpty }
    }

    public static let hermesEntrySeparator = "\n§\n"
    public static func clamped(_ text: String, limit: Int) -> String {
        guard text.count > limit else { return text }
        guard text.contains(hermesEntrySeparator) else { return String(text.prefix(limit)) }
        var out = ""
        for entry in text.components(separatedBy: hermesEntrySeparator) {
            let sep = out.isEmpty ? "" : hermesEntrySeparator
            guard out.count + sep.count + entry.count <= limit else { break }
            out += sep + entry
        }
        return out.isEmpty ? String(text.prefix(limit)) : out
    }

    public func load(syncHermes: Bool = false) -> Contents {
        var user = readTrimmed(userFile, limit: Self.userLimit), memory = readTrimmed(memoryFile, limit: Self.memoryLimit)
        if syncHermes {
            if let u = preferHermesIfNewer(local: userFile, localText: user, hermes: hermesUserFile, limit: Self.userLimit) { user = u }
            if let m = preferHermesIfNewer(local: memoryFile, localText: memory, hermes: hermesMemoryFile, limit: Self.memoryLimit) { memory = m }
        }
        return Contents(user: user, memory: memory)
    }

    private static let hermesBlockStart = "<!-- cloak-memory:start -->"
    private static let hermesBlockEnd = "<!-- cloak-memory:end -->"
    private static let maxMemoryFileBytes = 64 * 1024

    public func save(_ contents: Contents, syncHermes: Bool = false) throws {
        let user = Self.clamped(contents.user, limit: Self.userLimit), memory = Self.clamped(contents.memory, limit: Self.memoryLimit)
        try Places.makeOwnerOnly(folder)
        var included = folder; var values = URLResourceValues(); values.isExcludedFromBackup = false; try? included.setResourceValues(values)
        let neverIndex = folder.appending(path: ".metadata_never_index")
        if !FileManager.default.fileExists(atPath: neverIndex.path) {
            FileManager.default.createFile(atPath: neverIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600])
        }
        try Places.writeOwnerOnlyAtomically(Data(user.utf8), to: userFile, excludeFromBackup: false)
        try Places.writeOwnerOnlyAtomically(Data(memory.utf8), to: memoryFile, excludeFromBackup: false)
        if syncHermes {
            try mergeIntoHermes(text: user, to: hermesUserFile)
            try mergeIntoHermes(text: memory, to: hermesMemoryFile)
        }
    }

    /// Non-destructively syncs Cloak memory to `~/.hermes/memories` without overwriting/truncating existing
    /// Hermes notes and without excluding `~/.hermes/memories` from Time Machine backups.
    private func mergeIntoHermes(text: String, to file: URL) throws {
        if (try? hermesFolder.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == true { return }
        if (try? file.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == true { return }
        let trimmedNew = text.trimmed
        let existing: String
        if FileManager.default.fileExists(atPath: file.path) {
            guard case .success(let content) = SafeLocalFileReader.readUTF8(url: file, maxBytes: Self.maxMemoryFileBytes) else { return }
            existing = content
        } else {
            existing = ""
        }
        if trimmedNew.isEmpty {
            // Never wipe an existing Hermes file when Cloak's buffer is empty.
            return
        }
        try Places.makeOwnerOnly(hermesFolder)
        let merged: String
        if existing.trimmed.isEmpty {
            merged = text
        } else {
            let base = Self.stripCloakBlock(from: existing).trimmingCharacters(in: .whitespacesAndNewlines)
            if base.isEmpty {
                merged = "\(Self.hermesBlockStart)\n\(text)\n\(Self.hermesBlockEnd)\n"
            } else if base == trimmedNew || base.contains(trimmedNew) {
                // Hermes already contains all of Cloak's text (possibly longer); never truncate Hermes.
                return
            } else {
                merged = "\(base)\n\n\(Self.hermesBlockStart)\n\(text)\n\(Self.hermesBlockEnd)\n"
            }
        }
        guard merged != existing else { return }
        try Places.writeOwnerOnlyAtomically(Data(merged.utf8), to: file, excludeFromBackup: false)
    }

    private static func stripCloakBlock(from text: String) -> String {
        guard let startRange = text.range(of: hermesBlockStart),
              let endRange = text.range(of: hermesBlockEnd, range: startRange.upperBound..<text.endIndex)
        else { return text }
        var out = text
        out.removeSubrange(startRange.lowerBound..<endRange.upperBound)
        return out
    }

    public func importFromHermes() throws -> Contents? {
        guard hasHermesMemories else { return nil }
        let imported = Contents(user: readTrimmed(hermesUserFile, limit: Self.userLimit), memory: readTrimmed(hermesMemoryFile, limit: Self.memoryLimit))
        try save(imported, syncHermes: false)
        return imported
    }

    public var hasHermesMemories: Bool { FileManager.default.fileExists(atPath: hermesUserFile.path) || FileManager.default.fileExists(atPath: hermesMemoryFile.path) }

    private func readTrimmed(_ url: URL, limit: Int) -> String {
        if (try? url.deletingLastPathComponent().resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == true { return "" }
        guard case .success(let raw) = SafeLocalFileReader.readUTF8(url: url, maxBytes: Self.maxMemoryFileBytes) else { return "" }
        return Self.clamped(raw, limit: limit)
    }

    private func preferHermesIfNewer(local: URL, localText: String, hermes: URL, limit: Int) -> String? {
        guard FileManager.default.fileExists(atPath: hermes.path) else { return nil }
        let hermesText = readTrimmed(hermes, limit: limit)
        guard !hermesText.trimmed.isEmpty else { return nil }
        if localText.trimmed.isEmpty { return hermesText }
        let localDate = (try? local.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate ?? .distantPast
        let hermesDate = (try? hermes.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate ?? .distantPast
        return hermesDate > localDate ? hermesText : nil
    }
}

public enum MacSnapshot {
    public static func current(now: Date = .now) -> String {
        let df = DateFormatter(); df.locale = Locale(identifier: "en_US_POSIX"); df.dateFormat = "EEEE, yyyy-MM-dd HH:mm"
        let tz = TimeZone.current, p = ProcessInfo.processInfo, ramGB = Int((Double(p.physicalMemory) / 1_073_741_824.0).rounded())
        var lines = [
            "Current local time: \(df.string(from: now)) \(tz.abbreviation(for: now) ?? tz.identifier) (\(tz.identifier))",
            "Mac model: \(sysctlString("hw.model") ?? "Mac")",
            "CPU: \(sysctlString("machdep.cpu.brand_string") ?? "Apple Silicon") (\(p.processorCount) cores)",
            "Memory: \(ramGB) GB unified RAM", "OS: macOS \(p.operatingSystemVersionString)",
        ]
        if let bytes = try? URL(filePath: "/").resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]).volumeAvailableCapacityForImportantUsage {
            lines.append("Available disk space: \(Int(bytes / 1_000_000_000)) GB")
        }
        return lines.joined(separator: "\n")
    }

    private static func sysctlString(_ name: String) -> String? {
        var size = 0; guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 1 else { return nil }
        var buf = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buf, &size, nil, 0) == 0 else { return nil }
        return String(decoding: buf.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self).trimmed
    }
}

/// Pre-validates PDF size, nesting depth, object/stream count, chained Flate filters, and bounded
/// stream decompression before passing untrusted bytes to PDFKit.
public enum PDFSafetyGuard: Sendable {
    public enum Rejection: Error, LocalizedError, Equatable, Sendable {
        case tooLarge
        case invalidHeader
        case nestingTooDeep
        case tooManyObjects
        case tooManyStreams
        case chainedFlateDecode
        case streamDecompressionLimit
        case malformedStream

        public var errorDescription: String? {
            switch self {
            case .tooLarge: "PDF exceeds the 25 MB safety limit."
            case .invalidHeader: "Unreadable PDF header."
            case .nestingTooDeep: "PDF nesting depth exceeds safety limit."
            case .tooManyObjects: "PDF object count exceeds safety limit."
            case .tooManyStreams: "PDF stream count exceeds safety limit."
            case .chainedFlateDecode: "PDF contains chained FlateDecode filters."
            case .streamDecompressionLimit: "PDF compressed stream exceeds decompression safety limit."
            case .malformedStream: "PDF contains an unterminated stream."
            }
        }
    }

    public static let maxBytes = 25 * 1024 * 1024
    public static let maxSingleStreamBytes = 8 * 1024 * 1024
    public static let maxTotalDecompressedBytes = 32 * 1024 * 1024
    public static let maxNestingDepth = 64
    public static let maxObjects = 20_000
    public static let maxStreams = 4_096
    public static let maxFilterLookback = 4_096

    private static let magicPDF: [UInt8] = Array("%PDF-".utf8)
    private static let kwStream: [UInt8] = Array("stream".utf8)
    private static let kwEndstream: [UInt8] = Array("endstream".utf8)
    private static let kwEndobj: [UInt8] = Array("endobj".utf8)
    private static let kwObj: [UInt8] = Array(" obj".utf8)
    private static let kwFlate: [UInt8] = Array("/FlateDecode".utf8)

    public static func validate(data: Data) throws {
        guard data.count <= maxBytes else { throw Rejection.tooLarge }
        guard !data.isEmpty else { throw Rejection.invalidHeader }
        try data.withUnsafeBytes { raw in
            guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { throw Rejection.invalidHeader }
            let n = raw.count
            guard findFirst(base, n, in: 0..<min(n, 1024), magicPDF) != nil else { throw Rejection.invalidHeader }
            var i = 0, depth = 0, objects = 0, streams = 0, inStr = 0, totalDecompressed = 0
            while i < n {
                let b = base[i]
                if inStr > 0 {
                    if b == 0x5C { i = min(i + 2, n) }
                    else if b == 0x28 {
                        inStr += 1
                        if inStr > maxNestingDepth { throw Rejection.nestingTooDeep }
                        i += 1
                    } else if b == 0x29 { inStr -= 1; i += 1 }
                    else { i += 1 }
                    continue
                }
                if b == 0x25 {
                    while i < n && base[i] != 0x0A && base[i] != 0x0D { i += 1 }
                    continue
                }
                if matches(base, n, at: i, kwStream),
                   (i == 0 || isAsciiWhitespace(base[i - 1]) || base[i - 1] == 0x3E),
                   i + 6 < n, (base[i + 6] == 0x0D || base[i + 6] == 0x0A) {
                    streams += 1
                    if streams > maxStreams { throw Rejection.tooManyStreams }
                    let lookStart = max(0, i - maxFilterLookback)
                    let endStreamPos = findLast(base, n, in: lookStart..<i, kwEndstream).map { $0 + kwEndstream.count }
                    let endObjPos = findLast(base, n, in: lookStart..<i, kwEndobj).map { $0 + kwEndobj.count }
                    let headStart = max(lookStart, max(endStreamPos ?? lookStart, endObjPos ?? lookStart))
                    let flateCount = countOccurrences(base, n, in: headStart..<i, kwFlate)
                    if flateCount > 1 { throw Rejection.chainedFlateDecode }
                    var s = i + 6 + (base[i + 6] == 0x0D ? 1 : 0)
                    if s < n && base[s] == 0x0A { s += 1 }
                    guard let endPos = findFirst(base, n, in: s..<n, kwEndstream) else { throw Rejection.malformedStream }
                    let bodyLen = endPos - s
                    let looksZlib = bodyLen >= 2 && base[s] == 0x78 && (base[s + 1] == 0x01 || base[s + 1] == 0x5E || base[s + 1] == 0x9C || base[s + 1] == 0xDA)
                    if looksZlib || flateCount > 0 {
                        try checkBoundedFlate(base.advanced(by: s), count: bodyLen, totalDecompressed: &totalDecompressed)
                    }
                    i = endPos + kwEndstream.count
                    continue
                }
                if matches(base, n, at: i, kwObj), i + 4 < n, isAsciiWhitespace(base[i + 4]) {
                    objects += 1
                    if objects > maxObjects { throw Rejection.tooManyObjects }
                }
                if b == 0x28 { inStr = 1; i += 1 }
                else if b == 0x5B {
                    depth += 1; if depth > maxNestingDepth { throw Rejection.nestingTooDeep }; i += 1
                } else if b == 0x5D { depth = max(0, depth - 1); i += 1 }
                else if b == 0x3C && i + 1 < n && base[i + 1] == 0x3C {
                    depth += 1; if depth > maxNestingDepth { throw Rejection.nestingTooDeep }; i += 2
                } else if b == 0x3E && i + 1 < n && base[i + 1] == 0x3E {
                    depth = max(0, depth - 1); i += 2
                } else { i += 1 }
            }
        }
    }

    private static func checkBoundedFlate(_ ptr: UnsafePointer<UInt8>, count: Int, totalDecompressed: inout Int) throws {
        guard count > 0 else { return }
        var srcPtr = ptr, srcCount = count
        if srcCount >= 2 {
            let cmf = srcPtr[0], flg = srcPtr[1]
            if (cmf & 0x0F) == 8 && ((UInt16(cmf) << 8) | UInt16(flg)) % 31 == 0 {
                let headerLen = (flg & 0x20) != 0 ? 6 : 2
                if srcCount >= headerLen { srcPtr = srcPtr.advanced(by: headerLen); srcCount -= headerLen }
            }
        }
        guard srcCount > 0 else { return }
        let chunkSize = 8_192
        let dstBuf = UnsafeMutablePointer<UInt8>.allocate(capacity: chunkSize)
        defer { dstBuf.deallocate() }
        var stream = compression_stream(dst_ptr: dstBuf, dst_size: chunkSize, src_ptr: srcPtr, src_size: srcCount, state: nil)
        guard compression_stream_init(&stream, COMPRESSION_STREAM_DECODE, COMPRESSION_ZLIB) == COMPRESSION_STATUS_OK else { return }
        defer { compression_stream_destroy(&stream) }
        stream.src_ptr = srcPtr
        stream.src_size = srcCount
        var streamBytes = 0
        while true {
            stream.dst_ptr = dstBuf
            stream.dst_size = chunkSize
            let status = compression_stream_process(&stream, Int32(COMPRESSION_STREAM_FINALIZE.rawValue))
            let produced = chunkSize - stream.dst_size
            if produced > 0 {
                streamBytes += produced
                totalDecompressed += produced
                if streamBytes > maxSingleStreamBytes || totalDecompressed > maxTotalDecompressedBytes {
                    throw Rejection.streamDecompressionLimit
                }
            }
            if status == COMPRESSION_STATUS_OK {
                if produced == 0 { return }
            } else {
                return
            }
        }
    }

    private static func isAsciiWhitespace(_ b: UInt8) -> Bool {
        b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D || b == 0x0C || b == 0x0B
    }

    private static func matches(_ base: UnsafePointer<UInt8>, _ count: Int, at pos: Int, _ pat: [UInt8]) -> Bool {
        let len = pat.count
        guard pos >= 0, pos + len <= count else { return false }
        for k in 0..<len where base[pos + k] != pat[k] { return false }
        return true
    }

    private static func findFirst(_ base: UnsafePointer<UInt8>, _ count: Int, in range: Range<Int>, _ pat: [UInt8]) -> Int? {
        let len = pat.count
        guard len > 0, range.upperBound - range.lowerBound >= len else { return nil }
        let lastStart = range.upperBound - len
        var pos = range.lowerBound
        while pos <= lastStart {
            if base[pos] == pat[0] && matches(base, count, at: pos, pat) { return pos }
            pos += 1
        }
        return nil
    }

    private static func findLast(_ base: UnsafePointer<UInt8>, _ count: Int, in range: Range<Int>, _ pat: [UInt8]) -> Int? {
        let len = pat.count
        guard len > 0, range.upperBound - range.lowerBound >= len else { return nil }
        var pos = range.upperBound - len
        while pos >= range.lowerBound {
            if base[pos] == pat[0] && matches(base, count, at: pos, pat) { return pos }
            if pos == range.lowerBound { break }
            pos -= 1
        }
        return nil
    }

    private static func countOccurrences(_ base: UnsafePointer<UInt8>, _ count: Int, in range: Range<Int>, _ pat: [UInt8]) -> Int {
        let len = pat.count
        guard len > 0, range.upperBound - range.lowerBound >= len else { return 0 }
        var hits = 0, pos = range.lowerBound
        let lastStart = range.upperBound - len
        while pos <= lastStart {
            if base[pos] == pat[0] && matches(base, count, at: pos, pat) { hits += 1; pos += len } else { pos += 1 }
        }
        return hits
    }
}

public struct LocalAttachment: Identifiable, Equatable, Sendable {
    public enum Kind: String, Equatable, Sendable { case file, pdf, document, image, audio, video }

    public enum ReadError: LocalizedError, Sendable {
        case unreadable(String), empty(String), imageNoText(String), speechUnavailable(String), unsupportedBinary(String)
        public var errorDescription: String? {
            switch self {
            case .unreadable(let n): "Couldn't read \"\(n)\"."
            case .empty(let n): "\"\(n)\" has no extractable text or speech."
            case .imageNoText(let n): "\"\(n)\" has no readable text. Switch to a Photos-capable local model for visual Q&A."
            case .speechUnavailable(let d): d
            case .unsupportedBinary(let n): "\"\(n)\" isn't a supported PDF, document, photo, audio/video recording, or text file."
            }
        }
    }

    public static let maxCharacters = 12_000, maxTranscriptCharacters = 48_000
    public static let maxFileBytes = 25 * 1024 * 1024, maxMediaFileBytes = 500 * 1024 * 1024
    public static let maxMediaDurationSeconds: Double = 4 * 3600, maxVisionImageBytes = 1_500_000, maxVisionImageEdge = 1_600
    public static let maxPDFPages = 200, maxVisionImagePixels: Int64 = 100_000_000
    private static let maxRTFDEntries = 2_048
    public static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "heic", "heif", "webp", "tiff", "tif", "bmp", "gif"]
    public static let richDocumentExtensions: Set<String> = ["rtf", "rtfd", "docx", "doc", "odt"]
    public static let audioExtensions: Set<String> = ["m4a", "mp3", "wav", "aiff", "aif", "caf", "flac", "aac", "ogg", "opus"]
    public static let videoExtensions: Set<String> = ["mp4", "mov", "m4v"]

    public var id: UUID = UUID()
    public let name: String, kind: Kind, text: String
    public var truncated: Bool = false, pageCount: Int? = nil, tableCount: Int = 0, durationSeconds: Double? = nil
    public var imageData: Data? = nil, imageMIMEType: String? = nil, imageDimensions: String? = nil
    public var videoDataURI: String? = nil

    public var hasExtractedText: Bool { !text.trimmed.isEmpty }
    public var hasImagePayload: Bool { kind == .image && !(imageData?.isEmpty ?? true) }
    public var hasVideoPayload: Bool { kind == .video && !(videoDataURI?.isEmpty ?? true) }
    public var imageDataURI: String? { imageData.flatMap { $0.isEmpty ? nil : "data:\(imageMIMEType ?? "image/jpeg");base64,\($0.base64EncodedString())" } }

    public var detailBadge: String? {
        switch kind {
        case .audio: return durationSeconds.map { "\(Self.formatDuration($0)) · Transcript" } ?? "Transcript"
        case .video:
            let track = hasVideoPayload ? (hasExtractedText ? "MP4 · Transcript" : "MP4 · Local video") : "Audio track"
            return durationSeconds.map { "\(Self.formatDuration($0)) · \(track)" } ?? track
        case .pdf:
            let parts = [pageCount.map { "\($0) \($0 == 1 ? "page" : "pages")" }, tableCount > 0 ? "\(tableCount) \(tableCount == 1 ? "table" : "tables")" : nil].compactMap { $0 }
            return parts.isEmpty ? nil : parts.joined(separator: " · ")
        case .image:
            let parts = [imageDimensions, tableCount > 0 ? "\(tableCount) \(tableCount == 1 ? "table" : "tables")" : (hasExtractedText ? "OCR" : "Photo")].compactMap { $0 }
            return parts.joined(separator: " · ")
        case .document, .file: return nil
        }
    }

    public static func from(url: URL) throws -> LocalAttachment {
        let accessed = url.startAccessingSecurityScopedResource(); defer { if accessed { url.stopAccessingSecurityScopedResource() } }
        let (resolved, name, ext) = try resolveAndValidateFile(url: url, allowLargeMedia: false)
        if audioExtensions.contains(ext) || videoExtensions.contains(ext) { throw ReadError.speechUnavailable("Use async transcription for audio/video recording \"\(name)\".") }
        if ext == "pdf" { return try fromPDFSync(url: resolved, name: name) }
        if imageExtensions.contains(ext) { return try fromImageSync(url: resolved, name: name) }
        if richDocumentExtensions.contains(ext) { return try fromRichDocument(url: resolved, name: name) }
        return try fromPlainText(url: resolved, name: name)
    }

    public static func fromAsync(url: URL, allowSpeechAssetDownload: Bool = true) async throws -> LocalAttachment {
        let accessed = url.startAccessingSecurityScopedResource(); defer { if accessed { url.stopAccessingSecurityScopedResource() } }
        let (resolved, name, ext) = try resolveAndValidateFile(url: url, allowLargeMedia: true)
        if audioExtensions.contains(ext) { return try await fromMediaAudioTrack(url: resolved, name: name, kind: .audio, allowSpeechAssetDownload: allowSpeechAssetDownload) }
        if videoExtensions.contains(ext) {
            return try await fromVideoAsync(
                url: resolved,
                name: name,
                ext: ext,
                allowSpeechAssetDownload: allowSpeechAssetDownload
            )
        }
        if ext == "pdf" { return try await fromPDFAsync(url: resolved, name: name) }
        if imageExtensions.contains(ext) { return try await fromImageAsync(url: resolved, name: name) }
        if richDocumentExtensions.contains(ext) { return try fromRichDocument(url: resolved, name: name) }
        return try fromPlainText(url: resolved, name: name)
    }

    private static func resolveAndValidateFile(url: URL, allowLargeMedia: Bool) throws -> (URL, String, String) {
        let resolved = url.resolvingSymlinksInPath(), name = url.lastPathComponent
        let ext = resolved.pathExtension.lowercased().nilIfEmpty ?? url.pathExtension.lowercased()
        let isMedia = allowLargeMedia && (audioExtensions.contains(ext) || videoExtensions.contains(ext))
        let byteCap = isMedia ? maxMediaFileBytes : maxFileBytes, capLabel = isMedia ? "500 MB" : "25 MB"
        let values = try? resolved.resourceValues(forKeys: [.fileSizeKey, .isDirectoryKey])
        if values?.isDirectory == true {
            guard ext == "rtfd" else { throw ReadError.unsupportedBinary(name) }
            if directoryByteSize(at: resolved, limit: byteCap + 1) > byteCap { throw ReadError.unreadable("\(name) (exceeds \(capLabel))") }
        } else if let size = values?.fileSize, size > byteCap { throw ReadError.unreadable("\(name) (exceeds \(capLabel))") }
        return (resolved, name, ext)
    }

    private static func readBoundedRegularFile(url: URL, maxBytes: Int, name: String) throws -> Data {
        let fd = Darwin.open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { throw ReadError.unreadable(name) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? handle.close() }
        var st = stat()
        guard Darwin.fstat(fd, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else { throw ReadError.unreadable(name) }
        if st.st_size > Int64(maxBytes) { throw ReadError.unreadable("\(name) (exceeds \(max(1, maxBytes / (1024 * 1024))) MB)") }
        guard let data = try? handle.read(upToCount: maxBytes + 1) else { throw ReadError.unreadable(name) }
        guard data.count <= maxBytes else { throw ReadError.unreadable("\(name) (exceeds \(max(1, maxBytes / (1024 * 1024))) MB)") }
        return data
    }

    private static func fromPlainText(url: URL, name: String) throws -> LocalAttachment {
        let data = try readBoundedRegularFile(url: url, maxBytes: maxFileBytes, name: name)
        let isUTF16 = data.count >= 2 && ((data[0] == 0xFF && data[1] == 0xFE) || (data[0] == 0xFE && data[1] == 0xFF))
        if !isUTF16 && data.prefix(4096).contains(0) { throw ReadError.unsupportedBinary(name) }
        guard let raw = isUTF16 ? String(data: data, encoding: .utf16) : (String(data: data, encoding: .utf8) ?? String(data: data, encoding: .isoLatin1)) else {
            throw ReadError.unsupportedBinary(name)
        }
        return try makeTextAttachment(name: name, kind: .file, raw: raw)
    }

    private static func makeTextAttachment(name: String, kind: Kind, raw: String, limit: Int = maxCharacters, pageCount: Int? = nil, tableCount: Int = 0) throws -> LocalAttachment {
        let cleaned = raw.trimmed; guard !cleaned.isEmpty else { throw ReadError.empty(name) }
        let truncated = cleaned.count > limit
        return LocalAttachment(name: name, kind: kind, text: truncated ? String(cleaned.prefix(limit)) : cleaned, truncated: truncated, pageCount: pageCount, tableCount: tableCount)
    }

    private static func directoryByteSize(at dir: URL, limit: Int) -> Int {
        let keys: [URLResourceKey] = [.fileSizeKey, .isSymbolicLinkKey, .isRegularFileKey, .isDirectoryKey]
        guard let en = FileManager.default.enumerator(at: dir, includingPropertiesForKeys: keys, options: [.skipsPackageDescendants]) else { return limit }
        var total = 0, visited = 0
        for case let item as URL in en {
            visited += 1
            if visited > maxRTFDEntries { return limit }
            guard let vals = try? item.resourceValues(forKeys: Set(keys)), vals.isSymbolicLink != true else { return limit }
            if vals.isRegularFile == true, let sz = vals.fileSize {
                total += sz
                if total >= limit { return total }
            }
        }
        return total
    }

    private static func openUnlockedPDF(url: URL, name: String) throws -> PDFDocument {
        let data = try readBoundedRegularFile(url: url, maxBytes: maxFileBytes, name: name)
        do { try PDFSafetyGuard.validate(data: data) }
        catch let err as PDFSafetyGuard.Rejection { throw ReadError.unreadable("\(name) (\(err.localizedDescription))") }
        guard let doc = PDFDocument(data: data) else { throw ReadError.unreadable(name) }
        if doc.isLocked { throw ReadError.unreadable("\(name) (password-protected PDF)") }
        return doc
    }

    private static func fromPDFSync(url: URL, name: String) throws -> LocalAttachment {
        let doc = try openUnlockedPDF(url: url, name: name), totalPages = doc.pageCount, scanPages = min(totalPages, maxPDFPages)
        var pages: [String] = [], totalLen = 0
        for i in 0..<scanPages {
            if let t = doc.page(at: i)?.string?.trimmed, !t.isEmpty {
                let block = "--- Page \(i + 1) of \(totalPages) ---\n\(t)"
                pages.append(block); totalLen += block.count; if totalLen >= maxCharacters + 200 { break }
            }
        }
        var raw = pages.joined(separator: "\n\n").trimmed
        if raw.isEmpty {
            raw = (0..<min(scanPages, 12)).compactMap { i -> String? in
                guard let cg = renderPDFPage(doc, at: i), let t = recognizeText(in: cg).trimmed.nilIfEmpty else { return nil }
                return "--- Page \(i + 1) of \(totalPages) ---\n\(t)"
            }.joined(separator: "\n\n")
        }
        return try makeTextAttachment(name: name, kind: .pdf, raw: raw, pageCount: totalPages)
    }

    private static func fromPDFAsync(url: URL, name: String) async throws -> LocalAttachment {
        let doc = try openUnlockedPDF(url: url, name: name), totalPages = doc.pageCount, scanPages = min(totalPages, maxPDFPages)
        var pages: [String] = [], totalLen = 0, totalTables = 0, ocrPagesUsed = 0
        for i in 0..<scanPages {
            try Task.checkCancellation()
            let nativeText = doc.page(at: i)?.string?.trimmed ?? ""; var pageBody = nativeText
            if (nativeText.isEmpty || nativeText.count < 80), ocrPagesUsed < 12, let cg = renderPDFPage(doc, at: i) {
                ocrPagesUsed += 1
                let structured = await extractStructuredDocument(from: cg)
                if !structured.text.isEmpty {
                    totalTables += structured.tableCount
                    if structured.tableCount > 0 || structured.text.count > nativeText.count { pageBody = structured.text }
                }
            }
            if !pageBody.isEmpty {
                let block = "--- Page \(i + 1) of \(totalPages) ---\n\(pageBody)"
                pages.append(block); totalLen += block.count; if totalLen >= maxCharacters + 400 { break }
            }
        }
        return try makeTextAttachment(name: name, kind: .pdf, raw: pages.joined(separator: "\n\n"), pageCount: totalPages, tableCount: totalTables)
    }

    private static func richDocumentType(for url: URL) -> NSAttributedString.DocumentType? {
        switch url.pathExtension.lowercased() {
        case "rtf": return .rtf
        case "rtfd": return .rtfd
        case "docx": return .officeOpenXML
        case "doc": return .docFormat
        case "odt": return .openDocument
        default: return nil
        }
    }

    private static func fromRichDocument(url: URL, name: String) throws -> LocalAttachment {
        guard let docType = richDocumentType(for: url) else { throw ReadError.unsupportedBinary(name) }
        let extract: () -> String? = {
            (try? NSAttributedString(url: url, options: [.documentType: docType], documentAttributes: nil))?.string
        }
        guard let raw = Thread.isMainThread ? extract() : DispatchQueue.main.sync(execute: extract) else { throw ReadError.unreadable(name) }
        return try makeTextAttachment(name: name, kind: .document, raw: raw)
    }

    private static func loadCGImage(url: URL, name: String) throws -> CGImage {
        let data = try readBoundedRegularFile(url: url, maxBytes: maxFileBytes, name: name)
        guard let src = CGImageSourceCreateWithData(data as CFData, nil),
              let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any],
              let wNum = props[kCGImagePropertyPixelWidth] as? NSNumber,
              let hNum = props[kCGImagePropertyPixelHeight] as? NSNumber else { throw ReadError.unreadable(name) }
        let w = wNum.int64Value, h = hNum.int64Value
        guard w > 0, h > 0, w <= maxVisionImagePixels / h else {
            throw ReadError.unreadable("\(name) (exceeds 100 MP image safety limit)")
        }
        guard let img = CGImageSourceCreateImageAtIndex(src, 0, [kCGImageSourceShouldCache: false] as CFDictionary) else { throw ReadError.unreadable(name) }
        return img
    }

    private static func buildImageAttachment(cgImage: CGImage, name: String, body: String, tableCount: Int = 0) -> LocalAttachment {
        let encoded = encodeImageForVision(cgImage), truncated = body.count > maxCharacters
        return LocalAttachment(
            name: name, kind: .image, text: truncated ? String(body.prefix(maxCharacters)) : body, truncated: truncated,
            tableCount: tableCount, imageData: encoded?.data, imageMIMEType: encoded?.mimeType, imageDimensions: "\(cgImage.width)×\(cgImage.height)")
    }

    private static func fromImageSync(url: URL, name: String) throws -> LocalAttachment {
        let cg = try loadCGImage(url: url, name: name), ocr = recognizeText(in: cg).trimmed
        return buildImageAttachment(cgImage: cg, name: name, body: ocr.isEmpty ? "" : "Image: \(name) (\(cg.width)×\(cg.height))\nExtracted text (on-device OCR):\n\(ocr)")
    }

    private static func fromImageAsync(url: URL, name: String) async throws -> LocalAttachment {
        let cg = try loadCGImage(url: url, name: name); try Task.checkCancellation()
        let s = await extractStructuredDocument(from: cg)
        let method = s.tableCount > 0 ? "on-device document & table OCR" : "on-device document OCR"
        return buildImageAttachment(cgImage: cg, name: name, body: s.text.isEmpty ? "" : "Image: \(name) (\(cg.width)×\(cg.height))\nExtracted content (\(method)):\n\(s.text)", tableCount: s.tableCount)
    }

    public static func encodeImageForVision(_ cgImage: CGImage) -> (data: Data, mimeType: String)? {
        let w = cgImage.width, h = cgImage.height; guard w > 0, h > 0 else { return nil }
        let longest = max(w, h); var target = cgImage
        if longest > maxVisionImageEdge {
            let s = CGFloat(maxVisionImageEdge) / CGFloat(longest), tw = max(1, Int((CGFloat(w) * s).rounded())), th = max(1, Int((CGFloat(h) * s).rounded()))
            if let ctx = CGContext(data: nil, width: tw, height: th, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) {
                ctx.interpolationQuality = .high; ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: tw, height: th)); target = ctx.makeImage() ?? cgImage
            }
        }
        for quality in [0.85, 0.72, 0.58] as [CGFloat] {
            let buf = NSMutableData()
            guard let dest = CGImageDestinationCreateWithData(buf, UTType.jpeg.identifier as CFString, 1, nil) else { continue }
            CGImageDestinationAddImage(dest, target, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
            if CGImageDestinationFinalize(dest), buf.length > 0, buf.length <= maxVisionImageBytes { return (buf as Data, "image/jpeg") }
        }
        return nil
    }

    private static func renderPDFPage(_ doc: PDFDocument, at index: Int) -> CGImage? {
        guard let page = doc.page(at: index) else { return nil }
        let b = page.bounds(for: .mediaBox); guard b.width > 0, b.height > 0 else { return nil }
        let longest = max(b.width, b.height), scale: CGFloat = min(longest >= 800 ? 1.0 : 1.5, 1280.0 / longest)
        let w = max(Int((b.width * scale).rounded()), 1), h = max(Int((b.height * scale).rounded()), 1)
        guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        ctx.interpolationQuality = .high; ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: w, height: h)); ctx.scaleBy(x: scale, y: scale); page.draw(with: .mediaBox, to: ctx)
        return ctx.makeImage()
    }

    public static func extractStructuredDocument(from cgImage: CGImage) async -> (text: String, tableCount: Int) {
        var req = RecognizeDocumentsRequest()
        req.textRecognitionOptions.useLanguageCorrection = true; req.textRecognitionOptions.automaticallyDetectLanguage = false
        var langs = Locale.preferredLanguages.prefix(3).map(Locale.Language.init(identifier:))
        let enUS = Locale.Language(identifier: "en-US"); if !langs.contains(enUS) { langs.append(enUS) }
        req.textRecognitionOptions.recognitionLanguages = langs
        if let observations = try? await req.perform(on: cgImage), !observations.isEmpty {
            var sections: [String] = [], tableCount = 0
            for obs in observations {
                let doc = obs.document, prose = doc.text.transcript.trimmed
                let tables = doc.tables.map(renderMarkdownTable).filter { !$0.isEmpty }; tableCount += tables.count
                let lists = doc.lists.compactMap { l -> String? in
                    let items = l.items.compactMap { $0.content.text.transcript.replacingOccurrences(of: "\n", with: " ").trimmed.nilIfEmpty.map { "- \($0)" } }
                    return items.isEmpty ? nil : items.joined(separator: "\n")
                }
                let parts = [prose.nilIfEmpty, tables.isEmpty ? nil : "Structured tables:\n\n" + tables.joined(separator: "\n\n"),
                             prose.isEmpty && !lists.isEmpty ? lists.joined(separator: "\n\n") : nil].compactMap { $0 }
                if !parts.isEmpty { sections.append(parts.joined(separator: "\n\n")) }
            }
            if let combined = sections.joined(separator: "\n\n").trimmed.nilIfEmpty { return (combined, tableCount) }
        }
        return (recognizeText(in: cgImage).trimmed, 0)
    }

    private static func renderMarkdownTable(_ table: DocumentObservation.Container.Table) -> String {
        guard let width = table.rows.map(\.count).max(), width > 0 else { return "" }
        var lines: [String] = []
        for (rowIdx, row) in table.rows.enumerated() {
            var cells = row.map { $0.content.text.transcript.replacingOccurrences(of: "\n", with: " ").replacingOccurrences(of: "|", with: "\\|").trimmed }
            if cells.count < width { cells += Array(repeating: "", count: width - cells.count) }
            lines.append("| " + cells.joined(separator: " | ") + " |")
            if rowIdx == 0 { lines.append("| " + Array(repeating: "---", count: width).joined(separator: " | ") + " |") }
        }
        return lines.joined(separator: "\n")
    }

    private static func recognizeText(in cgImage: CGImage) -> String {
        let req = VNRecognizeTextRequest(); req.recognitionLevel = .accurate; req.usesLanguageCorrection = true
        guard (try? VNImageRequestHandler(cgImage: cgImage, options: [:]).perform([req])) != nil, let res = req.results else { return "" }
        return res.compactMap { $0.topCandidates(1).first?.string }.joined(separator: "\n")
    }

    private static func fromVideoAsync(
        url: URL,
        name: String,
        ext: String,
        allowSpeechAssetDownload: Bool
    ) async throws -> LocalAttachment {
        var encodedURI: String? = nil
        if ext == "mp4", let raw = try? readBoundedRegularFile(url: url, maxBytes: 20 * 1024 * 1024, name: name) {
            struct Req: Encodable { let bytesBase64: String }
            struct Res: Decodable { let dataUri: String }
            let req = Req(bytesBase64: raw.base64EncodedString())
            encodedURI = (try? CloakFFI.invoke("attachments.encode_mp4_data_uri", params: req) as Res)?.dataUri
        }
        do {
            var item = try await fromMediaAudioTrack(
                url: url,
                name: name,
                kind: .video,
                allowSpeechAssetDownload: allowSpeechAssetDownload
            )
            item.videoDataURI = encodedURI
            return item
        } catch {
            if let encodedURI {
                return LocalAttachment(name: name, kind: .video, text: "", videoDataURI: encodedURI)
            }
            throw error
        }
    }

    private static func fromMediaAudioTrack(url: URL, name: String, kind: Kind, allowSpeechAssetDownload: Bool = true) async throws -> LocalAttachment {
        guard SpeechTranscriber.isAvailable else { throw ReadError.speechUnavailable("On-device Apple SpeechAnalyzer is unavailable on this Mac.") }
        let asset = AVURLAsset(url: url), durationSec = (try? await asset.load(.duration)).map(CMTimeGetSeconds) ?? 0
        let validDuration = (durationSec.isFinite && durationSec > 0) ? durationSec : nil
        if let validDuration, validDuration > maxMediaDurationSeconds { throw ReadError.unreadable("\(name) (exceeds 4-hour local transcription limit)") }
        let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current) ?? Locale(identifier: "en-US")
        if !(await AssetInventory.reservedLocales).contains(where: { $0.identifier == locale.identifier }) { _ = try? await AssetInventory.reserve(locale: locale) }
        let transcriber = SpeechTranscriber(locale: locale, preset: .timeIndexedTranscriptionWithAlternatives)
        if let installer = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
            guard allowSpeechAssetDownload else { throw ReadError.speechUnavailable(VoiceSessionPolicy.offlineAssetBlockedMessage) }
            try await installer.downloadAndInstall()
        }
        try Task.checkCancellation()
        let analyzer = SpeechAnalyzer(modules: [transcriber]), showHours = (validDuration ?? 0) >= 3600
        let collectTask = Task<[String], Error> {
            var lines: [String] = [], collectedChars = 0
            let maxCollected = maxTranscriptCharacters + 2_000
            for try await r in transcriber.results {
                try Task.checkCancellation()
                guard collectedChars < maxCollected, r.isFinal, let seg = String(r.text.characters).trimmed.nilIfEmpty else { continue }
                let line = "[\(Self.formatTimestamp(max(0, r.range.start.seconds.isFinite ? r.range.start.seconds : 0), includeHours: showHours))] \(seg)"
                lines.append(line)
                collectedChars += line.count + 1
            }
            return lines
        }
        do {
            if kind == .audio, let audioFile = try? AVAudioFile(forReading: url) {
                let fileDuration = audioFile.processingFormat.sampleRate > 0 ? Double(audioFile.length) / audioFile.processingFormat.sampleRate : 0
                if fileDuration > maxMediaDurationSeconds { throw ReadError.unreadable("\(name) (exceeds 4-hour local transcription limit)") }
                if let last = try await analyzer.analyzeSequence(from: audioFile) { try await analyzer.finalizeAndFinish(through: last) } else { await analyzer.cancelAndFinishNow() }
            } else {
                guard let track = (try await asset.loadTracks(withMediaType: .audio)).first else { throw ReadError.empty(name) }
                let fmt = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]) ?? AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false)!
                let reader = try AVAssetReader(asset: asset)
                let output = AVAssetReaderTrackOutput(track: track, outputSettings: [
                    AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: fmt.sampleRate, AVNumberOfChannelsKey: Int(fmt.channelCount),
                    AVLinearPCMBitDepthKey: 32, AVLinearPCMIsFloatKey: true, AVLinearPCMIsBigEndianKey: false, AVLinearPCMIsNonInterleaved: !fmt.isInterleaved,
                ])
                output.alwaysCopiesSampleData = false
                guard reader.canAdd(output) else { throw ReadError.unreadable(name) }
                reader.add(output); guard reader.startReading() else { throw ReadError.unreadable(name) }
                let (stream, cont) = AsyncStream<AnalyzerInput>.makeStream()
                try await analyzer.prepareToAnalyze(in: fmt); try await analyzer.start(inputSequence: stream)
                let ch = Int(fmt.channelCount), interleaved = fmt.isInterleaved
                var decodedSeconds = 0.0
                while reader.status == .reading {
                    if Task.isCancelled { reader.cancelReading(); cont.finish(); throw CancellationError() }
                    guard let sb = output.copyNextSampleBuffer() else { break }
                    if let pcm = Self.pcmBuffer(from: sb, format: fmt, channels: ch, interleaved: interleaved) {
                        let pts = CMSampleBufferGetPresentationTimeStamp(sb)
                        if fmt.sampleRate > 0 { decodedSeconds += Double(pcm.frameLength) / fmt.sampleRate }
                        if decodedSeconds > maxMediaDurationSeconds || (pts.isValid && pts.seconds.isFinite && pts.seconds > maxMediaDurationSeconds) {
                            reader.cancelReading(); cont.finish()
                            throw ReadError.unreadable("\(name) (exceeds 4-hour local transcription limit)")
                        }
                        cont.yield(AnalyzerInput(buffer: pcm, bufferStartTime: pts.isValid ? pts : nil))
                    }
                }
                cont.finish(); try await analyzer.finalizeAndFinishThroughEndOfInput()
            }
        } catch { collectTask.cancel(); await analyzer.cancelAndFinishNow(); throw error }
        let transcriptLines = try await collectTask.value; guard !transcriptLines.isEmpty else { throw ReadError.empty(name) }
        let durText = validDuration.map(Self.formatDuration) ?? "local recording"
        let prefix = kind == .video ? "Video audio-track transcript: \(name) (\(durText), \(locale.identifier), Apple SpeechAnalyzer — audio track transcription only; no translation or speaker labels)"
            : "Audio transcript: \(name) (\(durText), \(locale.identifier), Apple SpeechAnalyzer — transcription only; no translation or speaker labels)"
        let body = prefix + "\n\n" + transcriptLines.joined(separator: "\n"), truncated = body.count > maxTranscriptCharacters
        return LocalAttachment(name: name, kind: kind, text: truncated ? String(body.prefix(maxTranscriptCharacters)) : body, truncated: truncated, durationSeconds: validDuration)
    }

    private static func pcmBuffer(from sb: CMSampleBuffer, format: AVAudioFormat, channels: Int, interleaved: Bool) -> AVAudioPCMBuffer? {
        let frames = AVAudioFrameCount(CMSampleBufferGetNumSamples(sb))
        guard frames > 0, let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames), let bb = CMSampleBufferGetDataBuffer(sb) else { return nil }
        pcm.frameLength = frames; var totalLength = 0, ptr: UnsafeMutablePointer<Int8>?
        guard CMBlockBufferGetDataPointer(bb, atOffset: 0, lengthAtOffsetOut: nil, totalLengthOut: &totalLength, dataPointerOut: &ptr) == kCMBlockBufferNoErr,
              let src = ptr, let floats = pcm.floatChannelData else { return nil }
        let bytesPerCh = Int(frames) * MemoryLayout<Float>.size
        if interleaved { memcpy(floats[0], src, min(totalLength, bytesPerCh * channels)) }
        else { for ch in 0..<channels { let off = ch * bytesPerCh; guard off + bytesPerCh <= totalLength else { break }; memcpy(floats[ch], src.advanced(by: off), bytesPerCh) } }
        return pcm
    }

    public static func formatDuration(_ seconds: Double) -> String {
        let t = (seconds.isFinite && seconds > 0) ? Int(min(seconds, 359_999_999).rounded()) : 0, h = t / 3600, m = (t % 3600) / 60, s = t % 60
        return h > 0 ? "\(h)h \(m)m" : (m > 0 ? "\(m)m \(s)s" : "\(s)s")
    }

    public static func formatTimestamp(_ seconds: Double, includeHours: Bool) -> String {
        let t = (seconds.isFinite && seconds > 0) ? Int(min(seconds, 359_999_999).rounded(.down)) : 0, h = t / 3600, m = (t % 3600) / 60, s = t % 60
        return (includeHours || h > 0) ? String(format: "%02d:%02d:%02d", h, m, s) : String(format: "%02d:%02d", m, s)
    }
}

public enum ApprovedFolderSearch {
    public struct Match: Equatable, Sendable { public let relativePath: String, snippet: String, score: Int }

    private static let allowedExtensions: Set<String> = [
        "md", "markdown", "txt", "json", "csv", "tsv", "yaml", "yml", "toml", "xml", "html", "css", "swift", "py",
        "js", "ts", "tsx", "jsx", "rs", "go", "c", "h", "cpp", "hpp", "m", "mm", "java", "kt", "rb", "sh", "zsh", "sql", "ex", "exs", "org", "tex", "log", "conf", "ini",
    ]
    private static let skippedDirectoryNames: Set<String> = [
        ".git", ".svn", ".hg", "node_modules", ".build", "DerivedData", "target", "dist", "build", ".venv", "venv", "__pycache__", ".next", ".cache", "Pods", "Carthage",
    ]
    private static let secretExtensions: Set<String> = ["pem", "key", "p12", "p8", "pfx", "kdbx", "keystore", "jks", "age", "gpg", "asc"]
    private static let stopWords: Set<String> = [
        "the", "and", "for", "with", "that", "this", "from", "what", "when", "where", "which", "who", "how", "why", "are", "was", "were",
        "have", "has", "had", "can", "could", "would", "should", "will", "about", "into", "your", "you", "please", "tell", "show", "find", "list", "give", "make", "does", "did",
    ]

    public static func search(query: String, folders: [String], maxMatches: Int = 4, maxTotalCharacters: Int = 4_000) -> [Match] {
        guard !folders.isEmpty else { return [] }
        var terms: [String] = []
        for tok in query.lowercased().components(separatedBy: CharacterSet.alphanumerics.inverted) where tok.count >= 3 && !stopWords.contains(tok) {
            if !terms.contains(tok) { terms.append(tok) }; if terms.count >= 12 { break }
        }
        guard !terms.isEmpty else { return [] }
        let fm = FileManager.default; var candidates: [Match] = [], scanned = 0, visited = 0
        let maxFiles = 600, maxVisitedEntries = 20_000, maxFileBytes = 512 * 1024, maxDevDocsBytes = 100 * 1024 * 1024
        for folderPath in folders {
            if scanned >= maxFiles || visited >= maxVisitedEntries { break }
            let rootURL = URL(filePath: folderPath).resolvingSymlinksInPath().standardizedFileURL
            guard fm.fileExists(atPath: rootURL.path),
                  let en = fm.enumerator(at: rootURL, includingPropertiesForKeys: [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey, .fileSizeKey, .isHiddenKey], options: [.skipsPackageDescendants])
            else { continue }
            let isDevDocs = rootURL.lastPathComponent.lowercased() == "devdocs"
            let rootPrefix = rootURL.path.hasSuffix("/") ? rootURL.path : rootURL.path + "/", rootComps = rootURL.pathComponents.count
            for case let fileURL as URL in en {
                visited += 1
                if scanned >= maxFiles || visited > maxVisitedEntries { break }
                let vals = try? fileURL.resourceValues(forKeys: [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey, .fileSizeKey])
                if vals?.isSymbolicLink == true { continue }
                let rawName = fileURL.lastPathComponent, rawLower = rawName.lowercased()
                let resolved = fileURL.resolvingSymlinksInPath().standardizedFileURL, name = resolved.lastPathComponent, lowerName = name.lowercased()
                let hiddenOrSecret = name.hasPrefix(".") || rawName.hasPrefix(".") || lowerName == "env" || rawLower == "env"
                    || lowerName.hasPrefix(".env") || rawLower.hasPrefix(".env") || ((lowerName.contains("secret") || rawLower.contains("secret")) && lowerName.hasSuffix(".json"))
                if hiddenOrSecret { if vals?.isDirectory == true { en.skipDescendants() }; continue }
                if vals?.isDirectory == true {
                    if !resolved.path.hasPrefix(rootPrefix) || resolved.pathComponents.count - rootComps >= 4 || skippedDirectoryNames.contains(name) { en.skipDescendants() }; continue
                }
                let ext = resolved.pathExtension.lowercased(), fileSize = vals?.fileSize ?? 0
                let fullPath = resolved.path
                guard vals?.isRegularFile == true, fileSize > 0, fullPath.hasPrefix(rootPrefix), !secretExtensions.contains(ext), allowedExtensions.contains(ext) else { continue }
                let rel = String(fullPath.dropFirst(rootPrefix.count))
                let displayPath = "\(rootURL.lastPathComponent)/\(rel)", lowerPath = displayPath.lowercased()
                if fileSize > maxFileBytes {
                    guard isDevDocs, ext == "json", fileSize <= maxDevDocsBytes else { continue }
                    scanned += 1; if let m = scanLargeFile(at: resolved, displayPath: displayPath, lowerPath: lowerPath, terms: terms, maxBytes: maxDevDocsBytes) { candidates.append(m) }
                    continue
                }
                scanned += 1
                guard case .success(let content) = SafeLocalFileReader.readUTF8(url: resolved, maxBytes: maxFileBytes), !content.isEmpty else { continue }
                let lowerContent = content.lowercased(); var score = 0, firstRange: Range<String.Index>?
                for term in terms {
                    if lowerPath.contains(term) { score += 5 }
                    if let r = lowerContent.range(of: term) { score += 3; if firstRange == nil { firstRange = r } }
                }
                if score > 0 { candidates.append(Match(relativePath: displayPath, snippet: makeSnippet(from: content, lowerContent: lowerContent, around: firstRange, maxLength: 900), score: score)) }
            }
        }
        candidates.sort { $0.score != $1.score ? $0.score > $1.score : $0.relativePath < $1.relativePath }
        var selected: [Match] = [], used = 0
        for m in candidates.prefix(maxMatches) {
            let cost = m.relativePath.count + m.snippet.count + 24
            if used + cost > maxTotalCharacters, !selected.isEmpty { break }
            selected.append(m); used += cost
        }
        return selected
    }

    private static func scanLargeFile(at url: URL, displayPath: String, lowerPath: String, terms: [String], maxBytes: Int = 100 * 1024 * 1024) -> Match? {
        let fd = Darwin.open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { return nil }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true); defer { try? handle.close() }
        var st = stat()
        guard Darwin.fstat(fd, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else { return nil }
        var matched: Set<String> = [], bestSnippet: String?, bestCount = 0, totalRead = 0
        let pathScore = terms.reduce(0) { $0 + (lowerPath.contains($1) ? 5 : 0) }
        while totalRead < maxBytes, let data = try? handle.read(upToCount: min(256 * 1024, maxBytes - totalRead)), !data.isEmpty {
            totalRead += data.count
            let chunk = String(decoding: data, as: UTF8.self), lower = chunk.lowercased(); var count = 0, first: Range<String.Index>?
            for term in terms { if let r = lower.range(of: term) { matched.insert(term); count += 1; if first == nil { first = r } } }
            if count > bestCount, let first { bestCount = count; bestSnippet = makeSnippet(from: chunk, lowerContent: lower, around: first, maxLength: 900) }
            if bestCount == terms.count { break }
        }
        let score = pathScore + matched.count * 3
        return score > 0 ? bestSnippet.map { Match(relativePath: displayPath, snippet: $0, score: score) } : nil
    }

    static func makeSnippet(from content: String, lowerContent: String, around range: Range<String.Index>?, maxLength: Int) -> String {
        let trimmed = content.trimmed; guard trimmed.count > maxLength else { return trimmed }
        guard let range else { return String(trimmed.prefix(maxLength)) + "…" }
        let startOffset = max(0, lowerContent.distance(from: lowerContent.startIndex, to: range.lowerBound) - 180)
        let startIdx = content.index(content.startIndex, offsetBy: min(startOffset, content.count))
        let endIdx = content.index(startIdx, offsetBy: min(maxLength, content.distance(from: startIdx, to: content.endIndex)))
        return (startOffset > 0 ? "…" : "") + String(content[startIdx..<endIdx]).trimmed + (endIdx < content.endIndex ? "…" : "")
    }
}

public enum PersonalDataConnectors {
    public enum AccessStatus: String, Equatable, Sendable {
        case notDetermined, authorized, denied, restricted
        public var label: String {
            switch self { case .notDetermined: "Not requested"; case .authorized: "Allowed"; case .denied: "Denied"; case .restricted: "Restricted" }
        }
    }

    private static func ekStatus(_ type: EKEntityType) -> AccessStatus {
        switch EKEventStore.authorizationStatus(for: type) {
        case .fullAccess, .authorized: .authorized; case .notDetermined: .notDetermined
        case .denied, .writeOnly: .denied; case .restricted: .restricted; @unknown default: .denied
        }
    }

    public static func calendarStatus() -> AccessStatus { ekStatus(.event) }
    public static func remindersStatus() -> AccessStatus { ekStatus(.reminder) }
    public static func contactsStatus() -> AccessStatus {
        switch CNContactStore.authorizationStatus(for: .contacts) {
        case .authorized: .authorized; case .notDetermined: .notDetermined; case .denied: .denied; case .restricted: .restricted; @unknown default: .denied
        }
    }

    public static func requestCalendarAccess() async -> Bool { (try? await EKEventStore().requestFullAccessToEvents()) ?? false }
    public static func requestRemindersAccess() async -> Bool { (try? await EKEventStore().requestFullAccessToReminders()) ?? false }
    public static func requestContactsAccess() async -> Bool { (try? await CNContactStore().requestAccess(for: .contacts)) ?? false }

    public static func upcomingCalendarLines(now: Date = .now, days: Int = 7, limit: Int = 15) -> [String] {
        guard calendarStatus() == .authorized else { return [] }
        let store = EKEventStore(), end = Calendar.current.date(byAdding: .day, value: days, to: now) ?? now.addingTimeInterval(Double(days) * 86_400)
        let events = store.events(matching: store.predicateForEvents(withStart: now, end: end, calendars: nil)).sorted { $0.startDate < $1.startDate }.prefix(limit)
        let df = DateFormatter(); df.locale = Locale(identifier: "en_US_POSIX"); df.dateFormat = "EEE MMM d, HH:mm"
        let dayDF = DateFormatter(); dayDF.locale = Locale(identifier: "en_US_POSIX"); dayDF.dateFormat = "EEE MMM d"
        return events.map { e in
            let title = e.title?.trimmed.nilIfEmpty ?? "(Untitled event)"
            let when = e.isAllDay ? "\(dayDF.string(from: e.startDate)) (All day)" : df.string(from: e.startDate)
            return e.location?.trimmed.nilIfEmpty.map { "- \(when): \(title) @ \($0)" } ?? "- \(when): \(title)"
        }
    }

    public static func openReminderLines(limit: Int = 20) async -> [String] {
        guard remindersStatus() == .authorized else { return [] }
        let store = EKEventStore()
        return await withCheckedContinuation { cont in
            store.fetchReminders(matching: store.predicateForIncompleteReminders(withDueDateStarting: nil, ending: nil, calendars: nil)) { reminders in
                let df = DateFormatter(); df.locale = Locale(identifier: "en_US_POSIX"); df.dateFormat = "MMM d"
                let sorted = (reminders ?? []).sorted { ($0.dueDateComponents?.date ?? .distantFuture) < ($1.dueDateComponents?.date ?? .distantFuture) }
                cont.resume(returning: sorted.prefix(limit).map { r in
                    let title = r.title?.trimmed.nilIfEmpty ?? "(Untitled reminder)"
                    let meta = [r.calendar?.title.nilIfEmpty, r.dueDateComponents?.date.map { "due \(df.string(from: $0))" }].compactMap { $0 }.joined(separator: ", ")
                    return meta.isEmpty ? "- \(title)" : "- \(title) (\(meta))"
                })
            }
        }
    }

    public static func matchingContactLines(for query: String, limit: Int = 8) -> [String] {
        guard contactsStatus() == .authorized else { return [] }
        let tokens = query.components(separatedBy: CharacterSet.alphanumerics.inverted).map(\.trimmed).filter { $0.count >= 3 }
        guard !tokens.isEmpty else { return [] }
        let store = CNContactStore()
        let keys: [CNKeyDescriptor] = [CNContactGivenNameKey, CNContactFamilyNameKey, CNContactOrganizationNameKey, CNContactEmailAddressesKey, CNContactPhoneNumbersKey].map { $0 as CNKeyDescriptor }
        var seen: Set<String> = [], lines: [String] = []
        for token in Array(Set(tokens)).prefix(8) {
            guard lines.count < limit, let contacts = try? store.unifiedContacts(matching: CNContact.predicateForContacts(matchingName: token), keysToFetch: keys) else { continue }
            for c in contacts where lines.count < limit && seen.insert(c.identifier).inserted {
                let full = [c.givenName, c.familyName].map(\.trimmed).filter { !$0.isEmpty }.joined(separator: " ")
                let display = full.isEmpty ? c.organizationName : full; guard !display.isEmpty else { continue }
                let details = [(!c.organizationName.isEmpty && c.organizationName != display) ? c.organizationName : nil,
                               c.emailAddresses.first?.value as String?, c.phoneNumbers.first?.value.stringValue].compactMap { $0 }
                lines.append("- \(display)" + (details.isEmpty ? "" : " — " + details.joined(separator: " · ")))
            }
        }
        return lines
    }
}

public struct LocalContextOptions: Equatable, Sendable {
    public var shareMacInfo: Bool, useMemory: Bool, syncHermesMemory: Bool, useAIProfile: Bool
    public var sharedProfileCategories: Set<AIProfileCategory>, approvedFolders: [String]
    public var useCalendar: Bool, useReminders: Bool, useContacts: Bool

    public init(
        shareMacInfo: Bool = false, useMemory: Bool = false, syncHermesMemory: Bool = false,
        useAIProfile: Bool = false, sharedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        approvedFolders: [String] = [], useCalendar: Bool = false, useReminders: Bool = false, useContacts: Bool = false
    ) {
        self.shareMacInfo = shareMacInfo; self.useMemory = useMemory; self.syncHermesMemory = syncHermesMemory
        self.useAIProfile = useAIProfile; self.sharedProfileCategories = sharedProfileCategories
        self.approvedFolders = approvedFolders; self.useCalendar = useCalendar; self.useReminders = useReminders; self.useContacts = useContacts
    }

    public var hasAnyEnabled: Bool {
        shareMacInfo || useMemory || (useAIProfile && !sharedProfileCategories.isEmpty) || !approvedFolders.isEmpty || useCalendar || useReminders || useContacts
    }
}

public enum LocalContextBuilder {
    public static func build(
        query: String, options: LocalContextOptions, attachments: [LocalAttachment] = [],
        visionIncluded: Bool = false, memoryStore: LocalMemoryStore = LocalMemoryStore(),
        profileStore: PortableAIProfileStore = .shared, now: Date = .now
    ) async -> String? {
        guard options.hasAnyEnabled || !attachments.isEmpty else { return nil }
        var sections: [String] = []
        if options.shareMacInfo { sections.append("## This Mac\n" + MacSnapshot.current(now: now)) }
        if options.useAIProfile, !options.sharedProfileCategories.isEmpty, let block = profileStore.load().contextBlock(categories: options.sharedProfileCategories) {
            sections.append("## Portable AI Profile\n" + block)
        }
        if options.useMemory {
            let mem = memoryStore.load(syncHermes: options.syncHermesMemory)
            if let u = mem.user.trimmed.nilIfEmpty { sections.append("## User Profile (USER.md)\n" + u) }
            if let m = mem.memory.trimmed.nilIfEmpty { sections.append("## Local Memory (MEMORY.md)\n" + m) }
        }
        if !options.approvedFolders.isEmpty {
            let ragHits = LocalFolderRAGIndex.shared.search(query: query, folders: options.approvedFolders)
            if !ragHits.isEmpty { sections.append("## Indexed Local Folder Matches (RAG)\n" + ragHits.map { "### \($0.formattedHeader)\n\($0.snippet)" }.joined(separator: "\n\n")) }
            else {
                let matches = ApprovedFolderSearch.search(query: query, folders: options.approvedFolders)
                if !matches.isEmpty { sections.append("## Approved Local Folder Matches\n" + matches.map { "### \($0.relativePath)\n\($0.snippet)" }.joined(separator: "\n\n")) }
            }
        }
        if options.useCalendar { let e = PersonalDataConnectors.upcomingCalendarLines(now: now); if !e.isEmpty { sections.append("## Upcoming Calendar (Next 7 Days)\n" + e.joined(separator: "\n")) } }
        if options.useReminders { let r = await PersonalDataConnectors.openReminderLines(); if !r.isEmpty { sections.append("## Open Reminders\n" + r.joined(separator: "\n")) } }
        if options.useContacts { let c = PersonalDataConnectors.matchingContactLines(for: query); if !c.isEmpty { sections.append("## Matching Contacts\n" + c.joined(separator: "\n")) } }
        if let att = formatAttachments(attachments, visionIncluded: visionIncluded) { sections.append("## Attached Local Files\n" + att) }
        return sections.isEmpty ? nil : fence(sections.joined(separator: "\n\n"))
    }

    public static func attachmentsBlock(for attachments: [LocalAttachment], visionIncluded: Bool = false) -> String? {
        formatAttachments(attachments, visionIncluded: visionIncluded).map { fence("## Attached Local Files\n" + $0) }
    }

    private static func fence(_ body: String) -> String { "[Local Context — stays strictly on this Mac; use when relevant to answer the user's request]\n\(body)\n[/Local Context]" }

    private static func formatAttachments(_ attachments: [LocalAttachment], visionIncluded: Bool) -> String? {
        let blocks = attachments.compactMap { item -> String? in
            let note = item.truncated ? " (truncated)" : "", badge = item.detailBadge.map { " [\($0)]" } ?? ""
            if item.hasExtractedText { return "### \(item.name)\(badge)\(note)\n\(item.text)" }
            if item.hasImagePayload {
                let desc = visionIncluded ? "[Attached image included in this message for visual analysis.]" : "[Image attached with no OCR text; the active local model is text-only and cannot inspect raw pixels.]"
                return "### \(item.name)\(badge)\n\(desc)"
            }
            return nil
        }
        return blocks.isEmpty ? nil : blocks.joined(separator: "\n\n")
    }

    public static func inject(_ context: String?, into prompt: String) -> String {
        guard let context, !context.isEmpty else { return prompt }
        return "\(context)\n\nUser message:\n\(prompt)"
    }
}

private extension String {
    var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
