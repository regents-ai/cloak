import AppKit
import AVFoundation
import CloakControl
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

/// Hermes-compatible local memory (`USER.md` and `MEMORY.md`), stored owner-only
/// on this Mac and excluded from Spotlight and Time Machine. Used strictly in
/// Local Mode — never read or transmitted for cloud modes.
public struct LocalMemoryStore: Sendable {
    /// Hermes-compatible character limits.
    public static let userLimit = 1_375
    public static let memoryLimit = 2_200

    public let folder: URL
    public let hermesFolder: URL

    public init(folder: URL = Self.defaultFolder, hermesFolder: URL = Self.defaultHermesFolder) {
        self.folder = folder
        self.hermesFolder = hermesFolder
    }

    public static var defaultFolder: URL {
        Places.support.appending(path: "memories", directoryHint: .isDirectory)
    }

    public static var defaultHermesFolder: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appending(path: ".hermes/memories", directoryHint: .isDirectory)
    }

    public var userFile: URL { folder.appending(path: "USER.md") }
    public var memoryFile: URL { folder.appending(path: "MEMORY.md") }
    public var hermesUserFile: URL { hermesFolder.appending(path: "USER.md") }
    public var hermesMemoryFile: URL { hermesFolder.appending(path: "MEMORY.md") }

    public struct Contents: Equatable, Sendable {
        public var user: String
        public var memory: String

        public init(user: String = "", memory: String = "") {
            self.user = user
            self.memory = memory
        }

        public var isEmpty: Bool {
            user.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && memory.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
    }

    public static func clamped(_ text: String, limit: Int) -> String {
        guard text.count > limit else { return text }
        return String(text.prefix(limit))
    }

    /// Reads `USER.md` and `MEMORY.md` from Cloak's memory folder. When
    /// `syncHermes` is true and a Hermes file exists and is newer (or Cloak's
    /// file is empty), reads from `~/.hermes/memories/` and mirrors locally.
    public func load(syncHermes: Bool = false) -> Contents {
        var user = readTrimmed(userFile, limit: Self.userLimit)
        var memory = readTrimmed(memoryFile, limit: Self.memoryLimit)

        if syncHermes {
            if let importedUser = preferHermesIfNewer(local: userFile, localText: user, hermes: hermesUserFile, limit: Self.userLimit) {
                user = importedUser
            }
            if let importedMemory = preferHermesIfNewer(local: memoryFile, localText: memory, hermes: hermesMemoryFile, limit: Self.memoryLimit) {
                memory = importedMemory
            }
        }
        return Contents(user: user, memory: memory)
    }

    /// Writes clamped `USER.md` and `MEMORY.md` into Cloak's owner-only folder
    /// (and optionally mirrors them into `~/.hermes/memories/`).
    public func save(_ contents: Contents, syncHermes: Bool = false) throws {
        try ensurePrivateFolder(folder)
        let user = Self.clamped(contents.user, limit: Self.userLimit)
        let memory = Self.clamped(contents.memory, limit: Self.memoryLimit)
        try writePrivateFile(user, to: userFile)
        try writePrivateFile(memory, to: memoryFile)

        if syncHermes {
            try ensurePrivateFolder(hermesFolder)
            try writePrivateFile(user, to: hermesUserFile)
            try writePrivateFile(memory, to: hermesMemoryFile)
        }
    }

    /// Imports existing `~/.hermes/memories/{USER.md,MEMORY.md}` into Cloak's
    /// local store if present, returning the imported contents.
    public func importFromHermes() throws -> Contents? {
        let fm = FileManager.default
        guard fm.fileExists(atPath: hermesUserFile.path) || fm.fileExists(atPath: hermesMemoryFile.path) else {
            return nil
        }
        let imported = Contents(
            user: readTrimmed(hermesUserFile, limit: Self.userLimit),
            memory: readTrimmed(hermesMemoryFile, limit: Self.memoryLimit))
        try save(imported, syncHermes: false)
        return imported
    }

    public var hasHermesMemories: Bool {
        let fm = FileManager.default
        return fm.fileExists(atPath: hermesUserFile.path) || fm.fileExists(atPath: hermesMemoryFile.path)
    }

    private func readTrimmed(_ url: URL, limit: Int) -> String {
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return "" }
        return Self.clamped(text, limit: limit)
    }

    private func preferHermesIfNewer(local: URL, localText: String, hermes: URL, limit: Int) -> String? {
        let fm = FileManager.default
        guard fm.fileExists(atPath: hermes.path) else { return nil }
        let hermesText = readTrimmed(hermes, limit: limit)
        guard !hermesText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        if localText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return hermesText
        }
        let localDate = (try? local.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate ?? .distantPast
        let hermesDate = (try? hermes.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate ?? .distantPast
        return hermesDate > localDate ? hermesText : nil
    }

    private func ensurePrivateFolder(_ dir: URL) throws {
        let fm = FileManager.default
        try fm.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
        var excluded = dir
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? excluded.setResourceValues(values)
        let neverIndex = dir.appending(path: ".metadata_never_index")
        if !fm.fileExists(atPath: neverIndex.path) {
            fm.createFile(atPath: neverIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600])
        }
    }

    private func writePrivateFile(_ text: String, to url: URL) throws {
        try Places.writeOwnerOnlyAtomically(Data(text.utf8), to: url, excludeFromBackup: true)
    }
}

/// Concise, non-identifying local hardware & clock snapshot for Local Mode.
/// Never reads serial numbers, UUIDs, usernames, or network addresses.
public enum MacSnapshot {
    public static func current(now: Date = .now) -> String {
        let dateFormatter = DateFormatter()
        dateFormatter.locale = Locale(identifier: "en_US_POSIX")
        dateFormatter.dateFormat = "EEEE, yyyy-MM-dd HH:mm"
        let tz = TimeZone.current
        let tzName = tz.abbreviation(for: now) ?? tz.identifier
        let dateLine = "\(dateFormatter.string(from: now)) \(tzName) (\(tz.identifier))"

        let model = sysctlString("hw.model") ?? "Mac"
        let chip = sysctlString("machdep.cpu.brand_string") ?? "Apple Silicon"
        let cores = ProcessInfo.processInfo.processorCount
        let ramGB = Int((Double(ProcessInfo.processInfo.physicalMemory) / 1_073_741_824.0).rounded())
        let osVersion = ProcessInfo.processInfo.operatingSystemVersionString

        var lines = [
            "Current local time: \(dateLine)",
            "Mac model: \(model)",
            "CPU: \(chip) (\(cores) cores)",
            "Memory: \(ramGB) GB unified RAM",
            "OS: macOS \(osVersion)",
        ]
        if let freeGB = freeDiskGigabytes() {
            lines.append("Available disk space: \(freeGB) GB")
        }
        return lines.joined(separator: "\n")
    }

    private static func sysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 1 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else { return nil }
        let bytes = buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }
        return String(decoding: bytes, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func freeDiskGigabytes() -> Int? {
        let root = URL(filePath: "/")
        guard let values = try? root.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]),
            let bytes = values.volumeAvailableCapacityForImportantUsage
        else { return nil }
        return Int(bytes / 1_000_000_000)
    }
}

/// A local file, PDF, document, photo/scan, or audio/video recording explicitly attached to one Local Mode turn.
public struct LocalAttachment: Identifiable, Equatable, Sendable {
    public enum Kind: String, Equatable, Sendable {
        case file
        case pdf
        case document
        case image
        case audio
        case video
    }

    public enum ReadError: LocalizedError, Sendable {
        case unreadable(String)
        case empty(String)
        case imageNoText(String)
        case speechUnavailable(String)
        case unsupportedBinary(String)

        public var errorDescription: String? {
            switch self {
            case .unreadable(let name):
                "Couldn't read \"\(name)\"."
            case .empty(let name):
                "\"\(name)\" has no extractable text or speech."
            case .imageNoText(let name):
                "\"\(name)\" has no readable text. Switch to a Photos-capable local model for visual Q&A."
            case .speechUnavailable(let detail):
                detail
            case .unsupportedBinary(let name):
                "\"\(name)\" isn't a supported PDF, document, photo, audio/video recording, or text file."
            }
        }
    }

    public static let maxCharacters = 12_000
    /// Generous transcript cap so a 30–60 minute local meeting recording stays intact for summarization.
    public static let maxTranscriptCharacters = 48_000
    public static let maxFileBytes = 25 * 1024 * 1024
    /// Audio/video recordings can be larger on disk while only their audio track is streamed through SpeechAnalyzer.
    public static let maxMediaFileBytes = 500 * 1024 * 1024
    /// Maximum media duration accepted in one local transcription pass (4 hours).
    public static let maxMediaDurationSeconds: Double = 4 * 3600
    /// Maximum encoded image payload retained per attached photo for local VLM inference.
    public static let maxVisionImageBytes = 1_500_000
    public static let maxVisionImageEdge = 1_600

    public static let imageExtensions: Set<String> = [
        "png", "jpg", "jpeg", "heic", "heif", "webp", "tiff", "tif", "bmp", "gif",
    ]
    public static let richDocumentExtensions: Set<String> = [
        "rtf", "rtfd", "docx", "doc", "odt",
    ]
    public static let audioExtensions: Set<String> = [
        "m4a", "mp3", "wav", "aiff", "aif", "caf", "flac", "aac", "ogg", "opus",
    ]
    public static let videoExtensions: Set<String> = [
        "mp4", "mov", "m4v",
    ]

    public let id: UUID
    public let name: String
    public let kind: Kind
    public let text: String
    public let truncated: Bool
    /// Total PDF page count when `kind == .pdf`.
    public let pageCount: Int?
    /// Number of structured Markdown tables detected via `RecognizeDocumentsRequest`.
    public let tableCount: Int
    /// Recording duration in seconds when `kind == .audio` or `.video`.
    public let durationSeconds: Double?
    /// Bounded local visual bytes (JPEG/PNG) retained for end-to-end local VLM photo Q&A.
    public let imageData: Data?
    /// MIME type of `imageData` (e.g. `"image/jpeg"` or `"image/png"`).
    public let imageMIMEType: String?
    /// Original pixel dimensions label (e.g. `"1600×900"`) for photo attachments.
    public let imageDimensions: String?

    public init(
        id: UUID = UUID(),
        name: String,
        kind: Kind,
        text: String,
        truncated: Bool = false,
        pageCount: Int? = nil,
        tableCount: Int = 0,
        durationSeconds: Double? = nil,
        imageData: Data? = nil,
        imageMIMEType: String? = nil,
        imageDimensions: String? = nil
    ) {
        self.id = id
        self.name = name
        self.kind = kind
        self.text = text
        self.truncated = truncated
        self.pageCount = pageCount
        self.tableCount = tableCount
        self.durationSeconds = durationSeconds
        self.imageData = imageData
        self.imageMIMEType = imageMIMEType
        self.imageDimensions = imageDimensions
    }

    /// True when this attachment carries extracted prose, OCR, tables, or transcript text.
    public var hasExtractedText: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// True when this photo attachment carries encoded visual bytes ready for local VLM inference.
    public var hasImagePayload: Bool {
        kind == .image && !(imageData?.isEmpty ?? true)
    }

    /// Base64 `data:<mime>;base64,...` URI for OpenAI-compatible local VLM servers (loopback only).
    public var imageDataURI: String? {
        guard let imageData, !imageData.isEmpty else { return nil }
        let mime = imageMIMEType ?? "image/jpeg"
        return "data:\(mime);base64,\(imageData.base64EncodedString())"
    }

    /// Compact metadata badge shown on attachment chips and the inspection popover.
    public var detailBadge: String? {
        switch kind {
        case .audio:
            if let dur = durationSeconds {
                return "\(Self.formatDuration(dur)) · Transcript"
            }
            return "Transcript"
        case .video:
            if let dur = durationSeconds {
                return "\(Self.formatDuration(dur)) · Audio track"
            }
            return "Audio track"
        case .pdf:
            var parts: [String] = []
            if let pages = pageCount {
                parts.append("\(pages) \(pages == 1 ? "page" : "pages")")
            }
            if tableCount > 0 {
                parts.append("\(tableCount) \(tableCount == 1 ? "table" : "tables")")
            }
            return parts.isEmpty ? nil : parts.joined(separator: " · ")
        case .image:
            var parts: [String] = []
            if let dims = imageDimensions { parts.append(dims) }
            if tableCount > 0 {
                parts.append("\(tableCount) \(tableCount == 1 ? "table" : "tables")")
            } else if hasExtractedText {
                parts.append("OCR")
            } else {
                parts.append("Photo")
            }
            return parts.joined(separator: " · ")
        case .document, .file:
            return nil
        }
    }

    /// Synchronous attachment loader for text, PDF, rich documents, and photos.
    /// Audio/video files require `fromAsync(url:)` (which runs on-device `SpeechAnalyzer`).
    public static func from(url: URL) throws -> LocalAttachment {
        let accessed = url.startAccessingSecurityScopedResource()
        defer { if accessed { url.stopAccessingSecurityScopedResource() } }

        let (resolved, name, ext) = try resolveAndValidateFile(url: url, allowLargeMedia: false)

        if audioExtensions.contains(ext) || videoExtensions.contains(ext) {
            throw ReadError.speechUnavailable("Use async transcription for audio/video recording \"\(name)\".")
        }
        if ext == "pdf" {
            return try fromPDFSync(url: resolved, name: name)
        }
        if imageExtensions.contains(ext) {
            return try fromImageSync(url: resolved, name: name)
        }
        if richDocumentExtensions.contains(ext) {
            return try fromRichDocument(url: resolved, name: name)
        }
        return try fromPlainText(url: resolved, name: name)
    }

    /// Full async local attachment loader supporting:
    /// - Offline audio & video audio-track transcription (`SpeechAnalyzer` — uses Apple's on-device speech recognition; a language download may be needed before first use)
    /// - Structured PDF & scan extraction with Markdown tables & page references (`RecognizeDocumentsRequest`)
    /// - Photos with both structured OCR/tables and bounded visual bytes for local VLM inference
    /// - Rich documents (`RTF`/`DOCX`/`ODT`) and plain text / source code files.
    public static func fromAsync(url: URL) async throws -> LocalAttachment {
        let accessed = url.startAccessingSecurityScopedResource()
        defer { if accessed { url.stopAccessingSecurityScopedResource() } }

        let (resolved, name, ext) = try resolveAndValidateFile(url: url, allowLargeMedia: true)

        if audioExtensions.contains(ext) {
            return try await fromMediaAudioTrack(url: resolved, name: name, kind: .audio)
        }
        if videoExtensions.contains(ext) {
            return try await fromMediaAudioTrack(url: resolved, name: name, kind: .video)
        }
        if ext == "pdf" {
            return try await fromPDFAsync(url: resolved, name: name)
        }
        if imageExtensions.contains(ext) {
            return try await fromImageAsync(url: resolved, name: name)
        }
        if richDocumentExtensions.contains(ext) {
            return try fromRichDocument(url: resolved, name: name)
        }
        return try fromPlainText(url: resolved, name: name)
    }

    // MARK: - File Validation & Plain Text

    private static func resolveAndValidateFile(url: URL, allowLargeMedia: Bool) throws -> (URL, String, String) {
        // Resolve symlinks before inspecting directory/file size so a tiny
        // symlink cannot bypass size caps or directory guards.
        let resolved = url.resolvingSymlinksInPath()
        let name = url.lastPathComponent
        let ext = resolved.pathExtension.lowercased().isEmpty ? url.pathExtension.lowercased() : resolved.pathExtension.lowercased()
        let isMedia = allowLargeMedia && (audioExtensions.contains(ext) || videoExtensions.contains(ext))
        let byteCap = isMedia ? maxMediaFileBytes : maxFileBytes
        let capLabel = isMedia ? "500 MB" : "25 MB"

        let values = try? resolved.resourceValues(forKeys: [.fileSizeKey, .isDirectoryKey])
        if values?.isDirectory == true {
            guard ext == "rtfd" else {
                throw ReadError.unsupportedBinary(name)
            }
            let bundleSize = directoryByteSize(at: resolved, limit: byteCap + 1)
            if bundleSize > byteCap {
                throw ReadError.unreadable("\(name) (exceeds \(capLabel))")
            }
        } else if let size = values?.fileSize, size > byteCap {
            throw ReadError.unreadable("\(name) (exceeds \(capLabel))")
        }
        return (resolved, name, ext)
    }

    private static func fromPlainText(url: URL, name: String) throws -> LocalAttachment {
        guard let data = try? Data(contentsOf: url) else {
            throw ReadError.unreadable(name)
        }
        // Check UTF-16 BOM before rejecting NUL bytes so UTF-16 text files work.
        let decoded: String?
        if data.count >= 2 && ((data[0] == 0xFF && data[1] == 0xFE) || (data[0] == 0xFE && data[1] == 0xFF)) {
            decoded = String(data: data, encoding: .utf16)
        } else {
            if data.prefix(4096).contains(0) {
                throw ReadError.unsupportedBinary(name)
            }
            decoded = String(data: data, encoding: .utf8) ?? String(data: data, encoding: .isoLatin1)
        }
        guard let raw = decoded else {
            throw ReadError.unsupportedBinary(name)
        }
        let cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { throw ReadError.empty(name) }
        let truncated = cleaned.count > maxCharacters
        return LocalAttachment(
            name: name, kind: .file,
            text: truncated ? String(cleaned.prefix(maxCharacters)) : cleaned,
            truncated: truncated)
    }

    private static func directoryByteSize(at dir: URL, limit: Int) -> Int {
        guard let enumerator = FileManager.default.enumerator(
            at: dir, includingPropertiesForKeys: [.fileSizeKey], options: [.skipsPackageDescendants])
        else { return 0 }
        var total = 0
        for case let item as URL in enumerator {
            if let sz = try? item.resourceValues(forKeys: [.fileSizeKey]).fileSize {
                total += sz
                if total >= limit { return total }
            }
        }
        return total
    }

    // MARK: - PDF & Structured Document Extraction (RecognizeDocumentsRequest)

    private static func fromPDFSync(url: URL, name: String) throws -> LocalAttachment {
        guard let doc = PDFDocument(url: url) else {
            throw ReadError.unreadable(name)
        }
        if doc.isLocked {
            throw ReadError.unreadable("\(name) (password-protected PDF)")
        }
        let totalPages = doc.pageCount
        var pages: [String] = []
        var totalLen = 0
        for pageIndex in 0..<totalPages {
            if let pageText = doc.page(at: pageIndex)?.string?.trimmingCharacters(in: .whitespacesAndNewlines),
                !pageText.isEmpty
            {
                let block = "--- Page \(pageIndex + 1) of \(totalPages) ---\n\(pageText)"
                pages.append(block)
                totalLen += block.count
                if totalLen >= maxCharacters + 200 { break }
            }
        }
        var cleaned = pages.joined(separator: "\n\n").trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.isEmpty {
            cleaned = ocrPDFSync(doc, maxPages: 12).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard !cleaned.isEmpty else { throw ReadError.empty(name) }
        let truncated = cleaned.count > maxCharacters
        return LocalAttachment(
            name: name, kind: .pdf,
            text: truncated ? String(cleaned.prefix(maxCharacters)) : cleaned,
            truncated: truncated,
            pageCount: totalPages)
    }

    private static func fromPDFAsync(url: URL, name: String) async throws -> LocalAttachment {
        guard let doc = PDFDocument(url: url) else {
            throw ReadError.unreadable(name)
        }
        if doc.isLocked {
            throw ReadError.unreadable("\(name) (password-protected PDF)")
        }
        let totalPages = doc.pageCount
        var pages: [String] = []
        var totalLen = 0
        var totalTables = 0
        var ocrPagesUsed = 0
        let maxOCRPages = 12

        for pageIndex in 0..<totalPages {
            try Task.checkCancellation()
            let nativeText = doc.page(at: pageIndex)?.string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            var pageBody = nativeText

            // Use macOS 26 RecognizeDocumentsRequest for scanned/image-only pages or sparse pages
            // so tables, lists, and receipts retain exact row/column structure.
            if (nativeText.isEmpty || nativeText.count < 80), ocrPagesUsed < maxOCRPages,
                let cgImage = renderPDFPage(doc, at: pageIndex)
            {
                ocrPagesUsed += 1
                let structured = await extractStructuredDocument(from: cgImage)
                if !structured.text.isEmpty {
                    totalTables += structured.tableCount
                    if structured.tableCount > 0 || structured.text.count > nativeText.count {
                        pageBody = structured.text
                    }
                }
            }

            if !pageBody.isEmpty {
                let block = "--- Page \(pageIndex + 1) of \(totalPages) ---\n\(pageBody)"
                pages.append(block)
                totalLen += block.count
                if totalLen >= maxCharacters + 400 { break }
            }
        }

        let cleaned = pages.joined(separator: "\n\n").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { throw ReadError.empty(name) }
        let truncated = cleaned.count > maxCharacters
        return LocalAttachment(
            name: name,
            kind: .pdf,
            text: truncated ? String(cleaned.prefix(maxCharacters)) : cleaned,
            truncated: truncated,
            pageCount: totalPages,
            tableCount: totalTables)
    }

    private static func fromRichDocument(url: URL, name: String) throws -> LocalAttachment {
        // AppKit's RTF/DOCX/ODT importers must run on the main thread on macOS.
        let extract: () -> String? = {
            (try? NSAttributedString(url: url, options: [:], documentAttributes: nil))?.string
        }
        let rawString: String?
        if Thread.isMainThread {
            rawString = extract()
        } else {
            rawString = DispatchQueue.main.sync(execute: extract)
        }
        guard let rawString else {
            throw ReadError.unreadable(name)
        }
        let cleaned = rawString.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { throw ReadError.empty(name) }
        let truncated = cleaned.count > maxCharacters
        return LocalAttachment(
            name: name, kind: .document,
            text: truncated ? String(cleaned.prefix(maxCharacters)) : cleaned,
            truncated: truncated)
    }

    // MARK: - Photos & Document Images (Structured Vision + Visual Payload)

    private static func fromImageSync(url: URL, name: String) throws -> LocalAttachment {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
            let cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else {
            throw ReadError.unreadable(name)
        }
        let ocrText = recognizeText(in: cgImage).trimmingCharacters(in: .whitespacesAndNewlines)
        let encoded = encodeImageForVision(cgImage)
        let dims = "\(cgImage.width)×\(cgImage.height)"
        let body: String
        if !ocrText.isEmpty {
            body = "Image: \(name) (\(dims))\nExtracted text (on-device OCR):\n\(ocrText)"
        } else {
            body = ""
        }
        let truncated = body.count > maxCharacters
        return LocalAttachment(
            name: name,
            kind: .image,
            text: truncated ? String(body.prefix(maxCharacters)) : body,
            truncated: truncated,
            imageData: encoded?.data,
            imageMIMEType: encoded?.mimeType,
            imageDimensions: dims)
    }

    private static func fromImageAsync(url: URL, name: String) async throws -> LocalAttachment {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
            let cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else {
            throw ReadError.unreadable(name)
        }
        try Task.checkCancellation()
        let structured = await extractStructuredDocument(from: cgImage)
        let encoded = encodeImageForVision(cgImage)
        let dims = "\(cgImage.width)×\(cgImage.height)"
        let body: String
        if !structured.text.isEmpty {
            let method = structured.tableCount > 0 ? "on-device document & table OCR" : "on-device document OCR"
            body = "Image: \(name) (\(dims))\nExtracted content (\(method)):\n\(structured.text)"
        } else {
            body = ""
        }
        let truncated = body.count > maxCharacters
        return LocalAttachment(
            name: name,
            kind: .image,
            text: truncated ? String(body.prefix(maxCharacters)) : body,
            truncated: truncated,
            tableCount: structured.tableCount,
            imageData: encoded?.data,
            imageMIMEType: encoded?.mimeType,
            imageDimensions: dims)
    }

    /// Encodes a downscaled JPEG copy (max 1600px edge, <= 1.5 MB) strictly in memory for local VLM inference.
    static func encodeImageForVision(_ cgImage: CGImage) -> (data: Data, mimeType: String)? {
        let w = cgImage.width
        let h = cgImage.height
        guard w > 0, h > 0 else { return nil }
        let longest = max(w, h)
        let targetImage: CGImage
        if longest > maxVisionImageEdge {
            let scale = CGFloat(maxVisionImageEdge) / CGFloat(longest)
            let tw = max(1, Int((CGFloat(w) * scale).rounded()))
            let th = max(1, Int((CGFloat(h) * scale).rounded()))
            if let ctx = CGContext(
                data: nil, width: tw, height: th, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ) {
                ctx.interpolationQuality = .high
                ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: tw, height: th))
                targetImage = ctx.makeImage() ?? cgImage
            } else {
                targetImage = cgImage
            }
        } else {
            targetImage = cgImage
        }

        for quality in [0.85, 0.72, 0.58] as [CGFloat] {
            let buffer = NSMutableData()
            guard let dest = CGImageDestinationCreateWithData(buffer, UTType.jpeg.identifier as CFString, 1, nil) else {
                continue
            }
            let opts: [CFString: Any] = [kCGImageDestinationLossyCompressionQuality: quality]
            CGImageDestinationAddImage(dest, targetImage, opts as CFDictionary)
            if CGImageDestinationFinalize(dest), buffer.length > 0, buffer.length <= maxVisionImageBytes {
                return (buffer as Data, "image/jpeg")
            }
        }
        return nil
    }

    private static func renderPDFPage(_ doc: PDFDocument, at index: Int) -> CGImage? {
        guard let page = doc.page(at: index) else { return nil }
        let bounds = page.bounds(for: .mediaBox)
        guard bounds.width > 0, bounds.height > 0 else { return nil }
        // Keep rendered page dimensions near RecognizeDocumentsRequest's optimal ~1280px working band
        // (1.5x for standard US Letter 792pt PDFs; avoids over-upscaling embedded bitmap scans).
        let longest = max(bounds.width, bounds.height)
        let scale: CGFloat = longest >= 800 ? min(1.0, 1280.0 / longest) : min(1.5, 1280.0 / longest)
        let width = max(Int((bounds.width * scale).rounded()), 1)
        let height = max(Int((bounds.height * scale).rounded()), 1)
        guard let ctx = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        ctx.interpolationQuality = .high
        ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        ctx.scaleBy(x: scale, y: scale)
        page.draw(with: .mediaBox, to: ctx)
        return ctx.makeImage()
    }

    private static func ocrPDFSync(_ doc: PDFDocument, maxPages: Int) -> String {
        var pages: [String] = []
        let limit = min(doc.pageCount, maxPages)
        for index in 0..<limit {
            guard let cgImage = renderPDFPage(doc, at: index) else { continue }
            let text = recognizeText(in: cgImage).trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty {
                pages.append("--- Page \(index + 1) of \(doc.pageCount) ---\n\(text)")
            }
        }
        return pages.joined(separator: "\n\n")
    }

    /// Runs macOS 26 `RecognizeDocumentsRequest` on `cgImage` to preserve Markdown tables,
    /// lists, and paragraphs; falls back to `VNRecognizeTextRequest` when unavailable or empty.
    public static func extractStructuredDocument(from cgImage: CGImage) async -> (text: String, tableCount: Int) {
        var request = RecognizeDocumentsRequest()
        request.textRecognitionOptions.useLanguageCorrection = true
        // Use the user's configured macOS preferred languages (plus en-US) instead of
        // unconstrained auto-detection, which can hallucinate diacritics on compressed PDF digits.
        request.textRecognitionOptions.automaticallyDetectLanguage = false
        var langs = Locale.preferredLanguages.prefix(3).map { Locale.Language(identifier: $0) }
        let enUS = Locale.Language(identifier: "en-US")
        if !langs.contains(enUS) { langs.append(enUS) }
        request.textRecognitionOptions.recognitionLanguages = langs
        if let observations = try? await request.perform(on: cgImage), !observations.isEmpty {
            var sections: [String] = []
            var tableCount = 0
            for obs in observations {
                let doc = obs.document
                let prose = doc.text.transcript.trimmingCharacters(in: .whitespacesAndNewlines)
                var markdownTables: [String] = []
                for table in doc.tables {
                    let md = renderMarkdownTable(table)
                    if !md.isEmpty {
                        markdownTables.append(md)
                        tableCount += 1
                    }
                }
                var markdownLists: [String] = []
                for list in doc.lists {
                    let lines = list.items.compactMap { item -> String? in
                        let t = item.content.text.transcript
                            .replacingOccurrences(of: "\n", with: " ")
                            .trimmingCharacters(in: .whitespacesAndNewlines)
                        return t.isEmpty ? nil : "- \(t)"
                    }
                    if !lines.isEmpty {
                        markdownLists.append(lines.joined(separator: "\n"))
                    }
                }
                var blockParts: [String] = []
                if !prose.isEmpty {
                    blockParts.append(prose)
                }
                if !markdownTables.isEmpty {
                    blockParts.append("Structured tables:\n\n" + markdownTables.joined(separator: "\n\n"))
                }
                if prose.isEmpty, !markdownLists.isEmpty {
                    blockParts.append(markdownLists.joined(separator: "\n\n"))
                }
                if !blockParts.isEmpty {
                    sections.append(blockParts.joined(separator: "\n\n"))
                }
            }
            let combined = sections.joined(separator: "\n\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !combined.isEmpty {
                return (combined, tableCount)
            }
        }
        let fallback = recognizeText(in: cgImage).trimmingCharacters(in: .whitespacesAndNewlines)
        return (fallback, 0)
    }

    private static func renderMarkdownTable(_ table: DocumentObservation.Container.Table) -> String {
        guard !table.rows.isEmpty else { return "" }
        let width = table.rows.map(\.count).max() ?? 0
        guard width > 0 else { return "" }
        var lines: [String] = []
        for (rowIdx, row) in table.rows.enumerated() {
            var cells = row.map { cell -> String in
                cell.content.text.transcript
                    .replacingOccurrences(of: "\n", with: " ")
                    .replacingOccurrences(of: "|", with: "\\|")
                    .trimmingCharacters(in: .whitespacesAndNewlines)
            }
            while cells.count < width { cells.append("") }
            lines.append("| " + cells.joined(separator: " | ") + " |")
            if rowIdx == 0 {
                lines.append("| " + Array(repeating: "---", count: width).joined(separator: " | ") + " |")
            }
        }
        return lines.joined(separator: "\n")
    }

    private static func recognizeText(in cgImage: CGImage) -> String {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = true
        let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
        guard (try? handler.perform([request])) != nil,
            let observations = request.results
        else { return "" }
        return observations
            .compactMap { $0.topCandidates(1).first?.string }
            .joined(separator: "\n")
    }

    // MARK: - Offline Audio & Video Audio-Track Transcription (macOS 26 SpeechAnalyzer)

    private static func fromMediaAudioTrack(url: URL, name: String, kind: Kind) async throws -> LocalAttachment {
        guard SpeechTranscriber.isAvailable else {
            throw ReadError.speechUnavailable("On-device Apple SpeechAnalyzer is unavailable on this Mac.")
        }

        let asset = AVURLAsset(url: url)
        let cmDuration = try? await asset.load(.duration)
        let durationSec = cmDuration.map { CMTimeGetSeconds($0) } ?? 0
        if durationSec.isFinite, durationSec > maxMediaDurationSeconds {
            throw ReadError.unreadable("\(name) (exceeds 4-hour local transcription limit)")
        }

        let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current)
            ?? Locale(identifier: "en-US")
        let reserved = await AssetInventory.reservedLocales
        if !reserved.contains(where: { $0.identifier == locale.identifier }) {
            _ = try? await AssetInventory.reserve(locale: locale)
        }

        let transcriber = SpeechTranscriber(locale: locale, preset: .timeIndexedTranscriptionWithAlternatives)
        if let installer = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
            try await installer.downloadAndInstall()
        }
        try Task.checkCancellation()

        let analyzer = SpeechAnalyzer(modules: [transcriber])
        let showHours = durationSec >= 3600

        let collectTask = Task<[String], Error> {
            var lines: [String] = []
            for try await result in transcriber.results {
                try Task.checkCancellation()
                guard result.isFinal else { continue }
                let segmentText = String(result.text.characters)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                guard !segmentText.isEmpty else { continue }
                let startSec = max(0, result.range.start.seconds.isFinite ? result.range.start.seconds : 0)
                let stamp = Self.formatTimestamp(startSec, includeHours: showHours)
                lines.append("[\(stamp)] \(segmentText)")
            }
            return lines
        }

        do {
            if kind == .audio, let audioFile = try? AVAudioFile(forReading: url) {
                if let lastSample = try await analyzer.analyzeSequence(from: audioFile) {
                    try await analyzer.finalizeAndFinish(through: lastSample)
                } else {
                    await analyzer.cancelAndFinishNow()
                }
            } else {
                // Video container (.mp4/.mov/.m4v) or audio codec not directly readable by AVAudioFile:
                // decode ONLY the audio track locally via AVAssetReader into SpeechAnalyzer.
                let audioTracks = try await asset.loadTracks(withMediaType: .audio)
                guard let audioTrack = audioTracks.first else {
                    collectTask.cancel()
                    await analyzer.cancelAndFinishNow()
                    throw ReadError.empty(name)
                }
                // 16 kHz mono 32-bit float is a standard format, so AVAudioFormat always makes it.
                let targetFormat = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber])
                    ?? AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false)!
                let reader = try AVAssetReader(asset: asset)
                let outputSettings: [String: Any] = [
                    AVFormatIDKey: kAudioFormatLinearPCM,
                    AVSampleRateKey: targetFormat.sampleRate,
                    AVNumberOfChannelsKey: Int(targetFormat.channelCount),
                    AVLinearPCMBitDepthKey: 32,
                    AVLinearPCMIsFloatKey: true,
                    AVLinearPCMIsBigEndianKey: false,
                    AVLinearPCMIsNonInterleaved: !targetFormat.isInterleaved,
                ]
                let output = AVAssetReaderTrackOutput(track: audioTrack, outputSettings: outputSettings)
                output.alwaysCopiesSampleData = false
                guard reader.canAdd(output) else {
                    collectTask.cancel()
                    await analyzer.cancelAndFinishNow()
                    throw ReadError.unreadable(name)
                }
                reader.add(output)
                guard reader.startReading() else {
                    collectTask.cancel()
                    await analyzer.cancelAndFinishNow()
                    throw ReadError.unreadable(name)
                }

                let (stream, continuation) = AsyncStream<AnalyzerInput>.makeStream()
                try await analyzer.prepareToAnalyze(in: targetFormat)
                try await analyzer.start(inputSequence: stream)

                let channels = Int(targetFormat.channelCount)
                let interleaved = targetFormat.isInterleaved
                while reader.status == .reading {
                    if Task.isCancelled {
                        reader.cancelReading()
                        continuation.finish()
                        await analyzer.cancelAndFinishNow()
                        collectTask.cancel()
                        throw CancellationError()
                    }
                    guard let sampleBuffer = output.copyNextSampleBuffer() else { break }
                    if let pcm = Self.pcmBuffer(from: sampleBuffer, format: targetFormat, channels: channels, interleaved: interleaved) {
                        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
                        continuation.yield(AnalyzerInput(buffer: pcm, bufferStartTime: pts.isValid ? pts : nil))
                    }
                }
                continuation.finish()
                try await analyzer.finalizeAndFinishThroughEndOfInput()
            }
        } catch {
            collectTask.cancel()
            await analyzer.cancelAndFinishNow()
            throw error
        }

        let transcriptLines = try await collectTask.value
        guard !transcriptLines.isEmpty else {
            throw ReadError.empty(name)
        }

        let durText = durationSec > 0 ? Self.formatDuration(durationSec) : "local recording"
        let header: String = if kind == .video {
            "Video audio-track transcript: \(name) (\(durText), \(locale.identifier), Apple SpeechAnalyzer — audio track transcription only; no translation or speaker labels)"
        } else {
            "Audio transcript: \(name) (\(durText), \(locale.identifier), Apple SpeechAnalyzer — transcription only; no translation or speaker labels)"
        }
        let body = header + "\n\n" + transcriptLines.joined(separator: "\n")
        let truncated = body.count > maxTranscriptCharacters
        return LocalAttachment(
            name: name,
            kind: kind,
            text: truncated ? String(body.prefix(maxTranscriptCharacters)) : body,
            truncated: truncated,
            durationSeconds: durationSec > 0 ? durationSec : nil)
    }

    private static func pcmBuffer(
        from sampleBuffer: CMSampleBuffer,
        format: AVAudioFormat,
        channels: Int,
        interleaved: Bool
    ) -> AVAudioPCMBuffer? {
        let frameCount = AVAudioFrameCount(CMSampleBufferGetNumSamples(sampleBuffer))
        guard frameCount > 0, let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frameCount) else {
            return nil
        }
        pcm.frameLength = frameCount
        guard let blockBuffer = CMSampleBufferGetDataBuffer(sampleBuffer) else { return nil }
        var totalLength = 0
        var dataPointer: UnsafeMutablePointer<Int8>?
        guard CMBlockBufferGetDataPointer(blockBuffer, atOffset: 0, lengthAtOffsetOut: nil, totalLengthOut: &totalLength, dataPointerOut: &dataPointer) == kCMBlockBufferNoErr,
            let src = dataPointer,
            let floatChannels = pcm.floatChannelData
        else { return nil }

        let bytesPerChannel = Int(frameCount) * MemoryLayout<Float>.size
        if interleaved {
            let copyLen = min(totalLength, bytesPerChannel * channels)
            memcpy(floatChannels[0], src, copyLen)
        } else {
            for ch in 0..<channels {
                let offset = ch * bytesPerChannel
                guard offset + bytesPerChannel <= totalLength else { break }
                memcpy(floatChannels[ch], src.advanced(by: offset), bytesPerChannel)
            }
        }
        return pcm
    }

    public static func formatDuration(_ seconds: Double) -> String {
        let total = max(0, Int(seconds.rounded()))
        let h = total / 3600
        let m = (total % 3600) / 60
        let s = total % 60
        if h > 0 { return "\(h)h \(m)m" }
        if m > 0 { return "\(m)m \(s)s" }
        return "\(s)s"
    }

    public static func formatTimestamp(_ seconds: Double, includeHours: Bool) -> String {
        let total = max(0, Int(seconds.rounded(.down)))
        let h = total / 3600
        let m = (total % 3600) / 60
        let s = total % 60
        if includeHours || h > 0 {
            return String(format: "%02d:%02d:%02d", h, m, s)
        }
        return String(format: "%02d:%02d", m, s)
    }
}

/// Read-only keyword search over user-approved local folders for Local Mode.
/// Strictly skips hidden files/directories, `.env*`, private keys, and binary files.
public enum ApprovedFolderSearch {
    public struct Match: Equatable, Sendable {
        public let relativePath: String
        public let snippet: String
        public let score: Int
    }

    private static let allowedExtensions: Set<String> = [
        "md", "markdown", "txt", "json", "csv", "tsv", "yaml", "yml", "toml",
        "xml", "html", "css", "swift", "py", "js", "ts", "tsx", "jsx", "rs",
        "go", "c", "h", "cpp", "hpp", "m", "mm", "java", "kt", "rb", "sh",
        "zsh", "sql", "ex", "exs", "org", "tex", "log", "conf", "ini",
    ]

    private static let skippedDirectoryNames: Set<String> = [
        ".git", ".svn", ".hg", "node_modules", ".build", "DerivedData",
        "target", "dist", "build", ".venv", "venv", "__pycache__", ".next",
        ".cache", "Pods", "Carthage",
    ]

    private static let secretExtensions: Set<String> = [
        "pem", "key", "p12", "p8", "pfx", "kdbx", "keystore", "jks", "age", "gpg", "asc",
    ]

    private static let stopWords: Set<String> = [
        "the", "and", "for", "with", "that", "this", "from", "what", "when", "where",
        "which", "who", "how", "why", "are", "was", "were", "have", "has", "had",
        "can", "could", "would", "should", "will", "about", "into", "your", "you",
        "please", "tell", "show", "find", "list", "give", "make", "does", "did",
    ]

    public static func search(
        query: String,
        folders: [String],
        maxMatches: Int = 4,
        maxTotalCharacters: Int = 4_000
    ) -> [Match] {
        guard !folders.isEmpty else { return [] }
        let terms = extractTerms(from: query)
        guard !terms.isEmpty else { return [] }

        let fm = FileManager.default
        var candidates: [Match] = []
        var scanned = 0
        let maxFilesToScan = 600
        let maxFileBytes = 512 * 1024
        let maxDevDocsBytes = 100 * 1024 * 1024

        for folderPath in folders {
            let rootURL = URL(filePath: folderPath).resolvingSymlinksInPath().standardizedFileURL
            guard fm.fileExists(atPath: rootURL.path) else { continue }
            let isDevDocsRoot = rootURL.lastPathComponent.lowercased() == "devdocs"
            let rootPrefix = rootURL.path.hasSuffix("/") ? rootURL.path : rootURL.path + "/"
            let rootComponents = rootURL.pathComponents.count

            guard let enumerator = fm.enumerator(
                at: rootURL,
                includingPropertiesForKeys: [.isRegularFileKey, .isDirectoryKey, .fileSizeKey, .isHiddenKey],
                options: [.skipsPackageDescendants]
            ) else { continue }

            for case let fileURL as URL in enumerator {
                if scanned >= maxFilesToScan { break }
                let resolvedFileURL = fileURL.resolvingSymlinksInPath().standardizedFileURL
                let name = resolvedFileURL.lastPathComponent
                let lowerName = name.lowercased()

                // Strictly skip dotfiles, .env variants, and ignored build/dependency directories.
                if name.hasPrefix(".") || lowerName == "env" || lowerName.hasPrefix(".env")
                    || lowerName.contains("secret") && lowerName.hasSuffix(".json")
                {
                    if (try? fileURL.resourceValues(forKeys: [.isDirectoryKey]))?.isDirectory == true {
                        enumerator.skipDescendants()
                    }
                    continue
                }

                let values = try? fileURL.resourceValues(forKeys: [.isRegularFileKey, .isDirectoryKey, .fileSizeKey])
                if values?.isDirectory == true {
                    let depth = resolvedFileURL.pathComponents.count - rootComponents
                    if depth >= 4 || skippedDirectoryNames.contains(name) {
                        enumerator.skipDescendants()
                    }
                    continue
                }

                guard values?.isRegularFile == true else { continue }
                let ext = resolvedFileURL.pathExtension.lowercased()
                guard !secretExtensions.contains(ext), allowedExtensions.contains(ext) else { continue }
                let fileSize = values?.fileSize ?? 0
                guard fileSize > 0 else { continue }

                let fullPath = resolvedFileURL.path
                let relative = fullPath.hasPrefix(rootPrefix) ? String(fullPath.dropFirst(rootPrefix.count)) : name
                let displayPath = "\(rootURL.lastPathComponent)/\(relative)"
                let lowerPath = displayPath.lowercased()

                if fileSize > maxFileBytes {
                    // Stream-scan large DevDocs JSON bundles in bounded chunks so
                    // multi-megabyte packs (rust.json, python, js, etc.) work in Local Mode.
                    guard isDevDocsRoot, ext == "json", fileSize <= maxDevDocsBytes else { continue }
                    scanned += 1
                    if let match = scanLargeFile(
                        at: resolvedFileURL,
                        displayPath: displayPath,
                        lowerPath: lowerPath,
                        terms: terms
                    ) {
                        candidates.append(match)
                    }
                    continue
                }

                scanned += 1
                guard let content = try? String(contentsOf: resolvedFileURL, encoding: .utf8), !content.isEmpty else { continue }
                let lowerContent = content.lowercased()

                var score = 0
                var firstMatchRange: Range<String.Index>?
                for term in terms {
                    if lowerPath.contains(term) { score += 5 }
                    if let range = lowerContent.range(of: term) {
                        score += 3
                        if firstMatchRange == nil { firstMatchRange = range }
                    }
                }
                guard score > 0 else { continue }

                let snippet = makeSnippet(from: content, lowerContent: lowerContent, around: firstMatchRange, maxLength: 900)
                candidates.append(Match(relativePath: displayPath, snippet: snippet, score: score))
            }
        }

        candidates.sort { lhs, rhs in
            if lhs.score != rhs.score { return lhs.score > rhs.score }
            return lhs.relativePath < rhs.relativePath
        }

        var selected: [Match] = []
        var usedChars = 0
        for match in candidates.prefix(maxMatches) {
            let cost = match.relativePath.count + match.snippet.count + 24
            if usedChars + cost > maxTotalCharacters, !selected.isEmpty { break }
            selected.append(match)
            usedChars += cost
        }
        return selected
    }

    /// Streams a large DevDocs JSON file in bounded 256 KB UTF-8 chunks without
    /// loading the entire multi-megabyte archive into memory.
    private static func scanLargeFile(
        at url: URL,
        displayPath: String,
        lowerPath: String,
        terms: [String]
    ) -> Match? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }

        let chunkSize = 256 * 1024
        var matchedTerms: Set<String> = []
        var bestSnippet: String?
        var bestChunkMatches = 0
        var pathScore = 0
        for term in terms where lowerPath.contains(term) {
            pathScore += 5
        }

        while true {
            guard let data = try? handle.read(upToCount: chunkSize), !data.isEmpty else { break }
            let chunk = String(decoding: data, as: UTF8.self)
            let lowerChunk = chunk.lowercased()
            var chunkMatches = 0
            var firstRange: Range<String.Index>?
            for term in terms {
                if let range = lowerChunk.range(of: term) {
                    matchedTerms.insert(term)
                    chunkMatches += 1
                    if firstRange == nil { firstRange = range }
                }
            }
            if chunkMatches > bestChunkMatches, let firstRange {
                bestChunkMatches = chunkMatches
                bestSnippet = makeSnippet(from: chunk, lowerContent: lowerChunk, around: firstRange, maxLength: 900)
            }
            // Stop early once a chunk matches every query term.
            if bestChunkMatches == terms.count { break }
        }

        let score = pathScore + matchedTerms.count * 3
        guard score > 0, let snippet = bestSnippet else { return nil }
        return Match(relativePath: displayPath, snippet: snippet, score: score)
    }

    private static func extractTerms(from query: String) -> [String] {
        let rawTokens = query.lowercased().components(separatedBy: CharacterSet.alphanumerics.inverted)
        var unique: [String] = []
        for token in rawTokens where token.count >= 3 && !stopWords.contains(token) {
            if !unique.contains(token) {
                unique.append(token)
            }
            if unique.count >= 12 { break }
        }
        return unique
    }

    private static func makeSnippet(
        from content: String,
        lowerContent: String,
        around range: Range<String.Index>?,
        maxLength: Int
    ) -> String {
        let trimmed = content.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > maxLength else { return trimmed }
        guard let range else {
            return String(trimmed.prefix(maxLength)) + "…"
        }
        // Map offset safely in `content`.
        let offset = lowerContent.distance(from: lowerContent.startIndex, to: range.lowerBound)
        let startOffset = max(0, offset - 180)
        let startIdx = content.index(content.startIndex, offsetBy: min(startOffset, content.count))
        let endIdx = content.index(startIdx, offsetBy: min(maxLength, content.distance(from: startIdx, to: content.endIndex)))
        let prefix = startOffset > 0 ? "…" : ""
        let suffix = endIdx < content.endIndex ? "…" : ""
        return prefix + String(content[startIdx..<endIdx]).trimmingCharacters(in: .whitespacesAndNewlines) + suffix
    }
}

/// Strictly opt-in, read-only macOS Personal Data connectors (Calendar, Reminders,
/// Contacts) for Local Mode. Permission prompts are triggered ONLY by explicit
/// `request*Access()` calls from Settings when the user flips a toggle ON.
public enum PersonalDataConnectors {
    public enum AccessStatus: String, Equatable, Sendable {
        case notDetermined
        case authorized
        case denied
        case restricted

        public var label: String {
            switch self {
            case .notDetermined: "Not requested"
            case .authorized: "Allowed"
            case .denied: "Denied"
            case .restricted: "Restricted"
            }
        }
    }

    public static func calendarStatus() -> AccessStatus {
        switch EKEventStore.authorizationStatus(for: .event) {
        case .fullAccess, .authorized: .authorized
        case .notDetermined: .notDetermined
        case .denied, .writeOnly: .denied
        case .restricted: .restricted
        @unknown default: .denied
        }
    }

    public static func remindersStatus() -> AccessStatus {
        switch EKEventStore.authorizationStatus(for: .reminder) {
        case .fullAccess, .authorized: .authorized
        case .notDetermined: .notDetermined
        case .denied, .writeOnly: .denied
        case .restricted: .restricted
        @unknown default: .denied
        }
    }

    public static func contactsStatus() -> AccessStatus {
        switch CNContactStore.authorizationStatus(for: .contacts) {
        case .authorized: .authorized
        case .notDetermined: .notDetermined
        case .denied: .denied
        case .restricted: .restricted
        @unknown default: .denied
        }
    }

    public static func requestCalendarAccess() async -> Bool {
        let store = EKEventStore()
        return (try? await store.requestFullAccessToEvents()) ?? false
    }

    public static func requestRemindersAccess() async -> Bool {
        let store = EKEventStore()
        return (try? await store.requestFullAccessToReminders()) ?? false
    }

    public static func requestContactsAccess() async -> Bool {
        let store = CNContactStore()
        return (try? await store.requestAccess(for: .contacts)) ?? false
    }

    /// Reads upcoming calendar events for the next `days` days if already authorized.
    /// Never triggers a permission prompt.
    public static func upcomingCalendarLines(now: Date = .now, days: Int = 7, limit: Int = 15) -> [String] {
        guard calendarStatus() == .authorized else { return [] }
        let store = EKEventStore()
        let end = Calendar.current.date(byAdding: .day, value: days, to: now) ?? now.addingTimeInterval(Double(days) * 86_400)
        let predicate = store.predicateForEvents(withStart: now, end: end, calendars: nil)
        let events = store.events(matching: predicate)
            .sorted { $0.startDate < $1.startDate }
            .prefix(limit)

        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "EEE MMM d, HH:mm"

        let dayFormatter = DateFormatter()
        dayFormatter.locale = Locale(identifier: "en_US_POSIX")
        dayFormatter.dateFormat = "EEE MMM d"

        return events.map { event in
            let title = event.title?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "(Untitled event)"
            let when = event.isAllDay
                ? "\(dayFormatter.string(from: event.startDate)) (All day)"
                : formatter.string(from: event.startDate)
            let location = event.location?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            if let location {
                return "- \(when): \(title) @ \(location)"
            }
            return "- \(when): \(title)"
        }
    }

    /// Reads incomplete reminders if already authorized. Never triggers a permission prompt.
    public static func openReminderLines(limit: Int = 20) async -> [String] {
        guard remindersStatus() == .authorized else { return [] }
        let store = EKEventStore()
        let predicate = store.predicateForIncompleteReminders(withDueDateStarting: nil, ending: nil, calendars: nil)
        let lines: [String] = await withCheckedContinuation { continuation in
            store.fetchReminders(matching: predicate) { reminders in
                let formatter = DateFormatter()
                formatter.locale = Locale(identifier: "en_US_POSIX")
                formatter.dateFormat = "MMM d"

                let sorted = (reminders ?? []).sorted { lhs, rhs in
                    let lDate = lhs.dueDateComponents?.date ?? .distantFuture
                    let rDate = rhs.dueDateComponents?.date ?? .distantFuture
                    return lDate < rDate
                }
                let formatted = sorted.prefix(limit).map { reminder -> String in
                    let title = reminder.title?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "(Untitled reminder)"
                    let listName = reminder.calendar?.title.nilIfEmpty
                    let due = reminder.dueDateComponents?.date.map { "due \(formatter.string(from: $0))" }
                    let meta = [listName, due].compactMap { $0 }.joined(separator: ", ")
                    return meta.isEmpty ? "- \(title)" : "- \(title) (\(meta))"
                }
                continuation.resume(returning: formatted)
            }
        }
        return lines
    }

    /// Reads only contacts matching a name/organization mentioned in `query`.
    /// Never dumps the entire address book and never triggers a permission prompt.
    public static func matchingContactLines(for query: String, limit: Int = 8) -> [String] {
        guard contactsStatus() == .authorized else { return [] }
        let tokens = query
            .components(separatedBy: CharacterSet.alphanumerics.inverted)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { $0.count >= 3 }
        guard !tokens.isEmpty else { return [] }

        let store = CNContactStore()
        let keys: [CNKeyDescriptor] = [
            CNContactGivenNameKey as CNKeyDescriptor,
            CNContactFamilyNameKey as CNKeyDescriptor,
            CNContactOrganizationNameKey as CNKeyDescriptor,
            CNContactEmailAddressesKey as CNKeyDescriptor,
            CNContactPhoneNumbersKey as CNKeyDescriptor,
        ]

        var seenIDs: Set<String> = []
        var lines: [String] = []
        for token in Array(Set(tokens)).prefix(8) {
            guard lines.count < limit else { break }
            let predicate = CNContact.predicateForContacts(matchingName: token)
            guard let contacts = try? store.unifiedContacts(matching: predicate, keysToFetch: keys) else { continue }
            for contact in contacts {
                guard lines.count < limit else { break }
                guard seenIDs.insert(contact.identifier).inserted else { continue }
                let fullName = [contact.givenName, contact.familyName]
                    .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                    .filter { !$0.isEmpty }
                    .joined(separator: " ")
                let display = fullName.isEmpty ? contact.organizationName : fullName
                guard !display.isEmpty else { continue }

                var details: [String] = []
                if !contact.organizationName.isEmpty && contact.organizationName != display {
                    details.append(contact.organizationName)
                }
                if let email = contact.emailAddresses.first?.value as String? {
                    details.append(email)
                }
                if let phone = contact.phoneNumbers.first?.value.stringValue {
                    details.append(phone)
                }
                let suffix = details.isEmpty ? "" : " — " + details.joined(separator: " · ")
                lines.append("- \(display)\(suffix)")
            }
        }
        return lines
    }
}

/// Configuration for what local-only context to attach to a Local Mode prompt.
public struct LocalContextOptions: Equatable, Sendable {
    public var shareMacInfo: Bool
    public var useMemory: Bool
    public var syncHermesMemory: Bool
    public var useAIProfile: Bool
    public var sharedProfileCategories: Set<AIProfileCategory>
    public var approvedFolders: [String]
    public var useCalendar: Bool
    public var useReminders: Bool
    public var useContacts: Bool

    public init(
        shareMacInfo: Bool = false,
        useMemory: Bool = false,
        syncHermesMemory: Bool = false,
        useAIProfile: Bool = false,
        sharedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        approvedFolders: [String] = [],
        useCalendar: Bool = false,
        useReminders: Bool = false,
        useContacts: Bool = false
    ) {
        self.shareMacInfo = shareMacInfo
        self.useMemory = useMemory
        self.syncHermesMemory = syncHermesMemory
        self.useAIProfile = useAIProfile
        self.sharedProfileCategories = sharedProfileCategories
        self.approvedFolders = approvedFolders
        self.useCalendar = useCalendar
        self.useReminders = useReminders
        self.useContacts = useContacts
    }

    public var hasAnyEnabled: Bool {
        shareMacInfo
            || useMemory
            || (useAIProfile && !sharedProfileCategories.isEmpty)
            || !approvedFolders.isEmpty
            || useCalendar
            || useReminders
            || useContacts
    }
}

/// Builds a bounded, clearly fenced offline context block for Local Mode turns.
public enum LocalContextBuilder {
    /// Builds the local context string from enabled sources and any explicit
    /// per-turn attachments, or returns `nil` if nothing is enabled or attached.
    public static func build(
        query: String,
        options: LocalContextOptions,
        attachments: [LocalAttachment] = [],
        visionIncluded: Bool = false,
        memoryStore: LocalMemoryStore = LocalMemoryStore(),
        profileStore: PortableAIProfileStore = .shared,
        now: Date = .now
    ) async -> String? {
        guard options.hasAnyEnabled || !attachments.isEmpty else { return nil }

        var sections: [String] = []

        if options.shareMacInfo {
            sections.append("## This Mac\n" + MacSnapshot.current(now: now))
        }

        if options.useAIProfile, !options.sharedProfileCategories.isEmpty {
            let profile = profileStore.load()
            if let block = profile.contextBlock(categories: options.sharedProfileCategories) {
                sections.append("## Portable AI Profile\n" + block)
            }
        }

        if options.useMemory {
            let mem = memoryStore.load(syncHermes: options.syncHermesMemory)
            let user = mem.user.trimmingCharacters(in: .whitespacesAndNewlines)
            let notes = mem.memory.trimmingCharacters(in: .whitespacesAndNewlines)
            if !user.isEmpty {
                sections.append("## User Profile (USER.md)\n" + user)
            }
            if !notes.isEmpty {
                sections.append("## Local Memory (MEMORY.md)\n" + notes)
            }
        }

        if !options.approvedFolders.isEmpty {
            let ragHits = LocalFolderRAGIndex.shared.search(query: query, folders: options.approvedFolders)
            if !ragHits.isEmpty {
                let body = ragHits.map { "### \($0.formattedHeader)\n\($0.snippet)" }.joined(separator: "\n\n")
                sections.append("## Indexed Local Folder Matches (RAG)\n" + body)
            } else {
                let matches = ApprovedFolderSearch.search(query: query, folders: options.approvedFolders)
                if !matches.isEmpty {
                    let body = matches.map { "### \($0.relativePath)\n\($0.snippet)" }.joined(separator: "\n\n")
                    sections.append("## Approved Local Folder Matches\n" + body)
                }
            }
        }

        if options.useCalendar {
            let events = PersonalDataConnectors.upcomingCalendarLines(now: now)
            if !events.isEmpty {
                sections.append("## Upcoming Calendar (Next 7 Days)\n" + events.joined(separator: "\n"))
            }
        }

        if options.useReminders {
            let reminders = await PersonalDataConnectors.openReminderLines()
            if !reminders.isEmpty {
                sections.append("## Open Reminders\n" + reminders.joined(separator: "\n"))
            }
        }

        if options.useContacts {
            let contacts = PersonalDataConnectors.matchingContactLines(for: query)
            if !contacts.isEmpty {
                sections.append("## Matching Contacts\n" + contacts.joined(separator: "\n"))
            }
        }

        if let attachmentsSection = formatAttachments(attachments, visionIncluded: visionIncluded) {
            sections.append("## Attached Local Files\n" + attachmentsSection)
        }

        guard !sections.isEmpty else { return nil }
        return """
            [Local Context — stays strictly on this Mac; use when relevant to answer the user's request]
            \(sections.joined(separator: "\n\n"))
            [/Local Context]
            """
    }

    /// Formats only the explicitly attached files into a context block so
    /// follow-up turns in the same Local session retain prior attached files.
    public static func attachmentsBlock(for attachments: [LocalAttachment], visionIncluded: Bool = false) -> String? {
        guard let body = formatAttachments(attachments, visionIncluded: visionIncluded) else { return nil }
        return """
            [Local Context — stays strictly on this Mac; use when relevant to answer the user's request]
            ## Attached Local Files
            \(body)
            [/Local Context]
            """
    }

    private static func formatAttachments(_ attachments: [LocalAttachment], visionIncluded: Bool) -> String? {
        let blocks = attachments.compactMap { item -> String? in
            let note = item.truncated ? " (truncated)" : ""
            let badge = item.detailBadge.map { " [\($0)]" } ?? ""
            if item.hasExtractedText {
                return "### \(item.name)\(badge)\(note)\n\(item.text)"
            }
            if item.hasImagePayload {
                if visionIncluded {
                    return "### \(item.name)\(badge)\n[Attached image included in this message for visual analysis.]"
                }
                return "### \(item.name)\(badge)\n[Image attached with no OCR text; the active local model is text-only and cannot inspect raw pixels.]"
            }
            return nil
        }
        guard !blocks.isEmpty else { return nil }
        return blocks.joined(separator: "\n\n")
    }

    /// Prepends `context` onto the latest user message in `prompt`, preserving
    /// alternating `user`/`assistant` message structure required by local workers.
    public static func inject(_ context: String?, into prompt: String) -> String {
        guard let context, !context.isEmpty else { return prompt }
        return "\(context)\n\nUser message:\n\(prompt)"
    }
}

private extension String {
    var nilIfEmpty: String? {
        isEmpty ? nil : self
    }
}
