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

    public static func clamped(_ text: String, limit: Int) -> String { text.count > limit ? String(text.prefix(limit)) : text }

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
        let existing = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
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
        if (try? url.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == true { return "" }
        if (try? url.deletingLastPathComponent().resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == true { return "" }
        return (try? String(contentsOf: url, encoding: .utf8)).map { Self.clamped($0, limit: limit) } ?? ""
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
    public static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "heic", "heif", "webp", "tiff", "tif", "bmp", "gif"]
    public static let richDocumentExtensions: Set<String> = ["rtf", "rtfd", "docx", "doc", "odt"]
    public static let audioExtensions: Set<String> = ["m4a", "mp3", "wav", "aiff", "aif", "caf", "flac", "aac", "ogg", "opus"]
    public static let videoExtensions: Set<String> = ["mp4", "mov", "m4v"]

    public let id: UUID, name: String, kind: Kind, text: String, truncated: Bool
    public let pageCount: Int?, tableCount: Int, durationSeconds: Double?
    public let imageData: Data?, imageMIMEType: String?, imageDimensions: String?

    public init(
        id: UUID = UUID(), name: String, kind: Kind, text: String, truncated: Bool = false,
        pageCount: Int? = nil, tableCount: Int = 0, durationSeconds: Double? = nil,
        imageData: Data? = nil, imageMIMEType: String? = nil, imageDimensions: String? = nil
    ) {
        self.id = id; self.name = name; self.kind = kind; self.text = text; self.truncated = truncated
        self.pageCount = pageCount; self.tableCount = tableCount; self.durationSeconds = durationSeconds
        self.imageData = imageData; self.imageMIMEType = imageMIMEType; self.imageDimensions = imageDimensions
    }

    public var hasExtractedText: Bool { !text.trimmed.isEmpty }
    public var hasImagePayload: Bool { kind == .image && !(imageData?.isEmpty ?? true) }
    public var imageDataURI: String? { imageData.flatMap { $0.isEmpty ? nil : "data:\(imageMIMEType ?? "image/jpeg");base64,\($0.base64EncodedString())" } }

    public var detailBadge: String? {
        switch kind {
        case .audio: return durationSeconds.map { "\(Self.formatDuration($0)) · Transcript" } ?? "Transcript"
        case .video: return durationSeconds.map { "\(Self.formatDuration($0)) · Audio track" } ?? "Audio track"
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

    public static func fromAsync(url: URL) async throws -> LocalAttachment {
        let accessed = url.startAccessingSecurityScopedResource(); defer { if accessed { url.stopAccessingSecurityScopedResource() } }
        let (resolved, name, ext) = try resolveAndValidateFile(url: url, allowLargeMedia: true)
        if audioExtensions.contains(ext) { return try await fromMediaAudioTrack(url: resolved, name: name, kind: .audio) }
        if videoExtensions.contains(ext) { return try await fromMediaAudioTrack(url: resolved, name: name, kind: .video) }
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

    private static func fromPlainText(url: URL, name: String) throws -> LocalAttachment {
        guard let data = try? Data(contentsOf: url) else { throw ReadError.unreadable(name) }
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
        guard let en = FileManager.default.enumerator(at: dir, includingPropertiesForKeys: [.fileSizeKey], options: [.skipsPackageDescendants]) else { return 0 }
        var total = 0
        for case let item as URL in en { if let sz = try? item.resourceValues(forKeys: [.fileSizeKey]).fileSize { total += sz; if total >= limit { return total } } }
        return total
    }

    private static func openUnlockedPDF(url: URL, name: String) throws -> PDFDocument {
        guard let doc = PDFDocument(url: url) else { throw ReadError.unreadable(name) }
        if doc.isLocked { throw ReadError.unreadable("\(name) (password-protected PDF)") }
        return doc
    }

    private static func fromPDFSync(url: URL, name: String) throws -> LocalAttachment {
        let doc = try openUnlockedPDF(url: url, name: name), totalPages = doc.pageCount
        var pages: [String] = [], totalLen = 0
        for i in 0..<totalPages {
            if let t = doc.page(at: i)?.string?.trimmed, !t.isEmpty {
                let block = "--- Page \(i + 1) of \(totalPages) ---\n\(t)"
                pages.append(block); totalLen += block.count; if totalLen >= maxCharacters + 200 { break }
            }
        }
        var raw = pages.joined(separator: "\n\n").trimmed
        if raw.isEmpty {
            raw = (0..<min(totalPages, 12)).compactMap { i -> String? in
                guard let cg = renderPDFPage(doc, at: i), let t = recognizeText(in: cg).trimmed.nilIfEmpty else { return nil }
                return "--- Page \(i + 1) of \(totalPages) ---\n\(t)"
            }.joined(separator: "\n\n")
        }
        return try makeTextAttachment(name: name, kind: .pdf, raw: raw, pageCount: totalPages)
    }

    private static func fromPDFAsync(url: URL, name: String) async throws -> LocalAttachment {
        let doc = try openUnlockedPDF(url: url, name: name), totalPages = doc.pageCount
        var pages: [String] = [], totalLen = 0, totalTables = 0, ocrPagesUsed = 0
        for i in 0..<totalPages {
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

    private static func fromRichDocument(url: URL, name: String) throws -> LocalAttachment {
        let extract: () -> String? = { (try? NSAttributedString(url: url, options: [:], documentAttributes: nil))?.string }
        guard let raw = Thread.isMainThread ? extract() : DispatchQueue.main.sync(execute: extract) else { throw ReadError.unreadable(name) }
        return try makeTextAttachment(name: name, kind: .document, raw: raw)
    }

    private static func loadCGImage(url: URL, name: String) throws -> CGImage {
        guard let src = CGImageSourceCreateWithURL(url as CFURL, nil), let img = CGImageSourceCreateImageAtIndex(src, 0, nil) else { throw ReadError.unreadable(name) }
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

    static func encodeImageForVision(_ cgImage: CGImage) -> (data: Data, mimeType: String)? {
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

    private static func fromMediaAudioTrack(url: URL, name: String, kind: Kind) async throws -> LocalAttachment {
        guard SpeechTranscriber.isAvailable else { throw ReadError.speechUnavailable("On-device Apple SpeechAnalyzer is unavailable on this Mac.") }
        let asset = AVURLAsset(url: url), durationSec = (try? await asset.load(.duration)).map(CMTimeGetSeconds) ?? 0
        if durationSec.isFinite, durationSec > maxMediaDurationSeconds { throw ReadError.unreadable("\(name) (exceeds 4-hour local transcription limit)") }
        let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current) ?? Locale(identifier: "en-US")
        if !(await AssetInventory.reservedLocales).contains(where: { $0.identifier == locale.identifier }) { _ = try? await AssetInventory.reserve(locale: locale) }
        let transcriber = SpeechTranscriber(locale: locale, preset: .timeIndexedTranscriptionWithAlternatives)
        if let installer = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) { try await installer.downloadAndInstall() }
        try Task.checkCancellation()
        let analyzer = SpeechAnalyzer(modules: [transcriber]), showHours = durationSec >= 3600
        let collectTask = Task<[String], Error> {
            var lines: [String] = []
            for try await r in transcriber.results {
                try Task.checkCancellation(); guard r.isFinal, let seg = String(r.text.characters).trimmed.nilIfEmpty else { continue }
                lines.append("[\(Self.formatTimestamp(max(0, r.range.start.seconds.isFinite ? r.range.start.seconds : 0), includeHours: showHours))] \(seg)")
            }
            return lines
        }
        do {
            if kind == .audio, let audioFile = try? AVAudioFile(forReading: url) {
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
                while reader.status == .reading {
                    if Task.isCancelled { reader.cancelReading(); cont.finish(); throw CancellationError() }
                    guard let sb = output.copyNextSampleBuffer() else { break }
                    if let pcm = Self.pcmBuffer(from: sb, format: fmt, channels: ch, interleaved: interleaved) {
                        let pts = CMSampleBufferGetPresentationTimeStamp(sb)
                        cont.yield(AnalyzerInput(buffer: pcm, bufferStartTime: pts.isValid ? pts : nil))
                    }
                }
                cont.finish(); try await analyzer.finalizeAndFinishThroughEndOfInput()
            }
        } catch { collectTask.cancel(); await analyzer.cancelAndFinishNow(); throw error }
        let transcriptLines = try await collectTask.value; guard !transcriptLines.isEmpty else { throw ReadError.empty(name) }
        let durText = durationSec > 0 ? Self.formatDuration(durationSec) : "local recording"
        let prefix = kind == .video ? "Video audio-track transcript: \(name) (\(durText), \(locale.identifier), Apple SpeechAnalyzer — audio track transcription only; no translation or speaker labels)"
            : "Audio transcript: \(name) (\(durText), \(locale.identifier), Apple SpeechAnalyzer — transcription only; no translation or speaker labels)"
        let body = prefix + "\n\n" + transcriptLines.joined(separator: "\n"), truncated = body.count > maxTranscriptCharacters
        return LocalAttachment(name: name, kind: kind, text: truncated ? String(body.prefix(maxTranscriptCharacters)) : body, truncated: truncated, durationSeconds: durationSec > 0 ? durationSec : nil)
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
        let t = max(0, Int(seconds.rounded())), h = t / 3600, m = (t % 3600) / 60, s = t % 60
        return h > 0 ? "\(h)h \(m)m" : (m > 0 ? "\(m)m \(s)s" : "\(s)s")
    }

    public static func formatTimestamp(_ seconds: Double, includeHours: Bool) -> String {
        let t = max(0, Int(seconds.rounded(.down))), h = t / 3600, m = (t % 3600) / 60, s = t % 60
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
        let fm = FileManager.default; var candidates: [Match] = [], scanned = 0
        let maxFiles = 600, maxFileBytes = 512 * 1024, maxDevDocsBytes = 100 * 1024 * 1024
        for folderPath in folders {
            let rootURL = URL(filePath: folderPath).resolvingSymlinksInPath().standardizedFileURL
            guard fm.fileExists(atPath: rootURL.path),
                  let en = fm.enumerator(at: rootURL, includingPropertiesForKeys: [.isRegularFileKey, .isDirectoryKey, .fileSizeKey, .isHiddenKey], options: [.skipsPackageDescendants])
            else { continue }
            let isDevDocs = rootURL.lastPathComponent.lowercased() == "devdocs"
            let rootPrefix = rootURL.path.hasSuffix("/") ? rootURL.path : rootURL.path + "/", rootComps = rootURL.pathComponents.count
            for case let fileURL as URL in en {
                if scanned >= maxFiles { break }
                let resolved = fileURL.resolvingSymlinksInPath().standardizedFileURL, name = resolved.lastPathComponent, lowerName = name.lowercased()
                let vals = try? fileURL.resourceValues(forKeys: [.isRegularFileKey, .isDirectoryKey, .fileSizeKey])
                if name.hasPrefix(".") || lowerName == "env" || lowerName.hasPrefix(".env") || (lowerName.contains("secret") && lowerName.hasSuffix(".json")) {
                    if vals?.isDirectory == true { en.skipDescendants() }; continue
                }
                if vals?.isDirectory == true {
                    if resolved.pathComponents.count - rootComps >= 4 || skippedDirectoryNames.contains(name) { en.skipDescendants() }; continue
                }
                let ext = resolved.pathExtension.lowercased(), fileSize = vals?.fileSize ?? 0
                guard vals?.isRegularFile == true, fileSize > 0, !secretExtensions.contains(ext), allowedExtensions.contains(ext) else { continue }
                let fullPath = resolved.path, rel = fullPath.hasPrefix(rootPrefix) ? String(fullPath.dropFirst(rootPrefix.count)) : name
                let displayPath = "\(rootURL.lastPathComponent)/\(rel)", lowerPath = displayPath.lowercased()
                if fileSize > maxFileBytes {
                    guard isDevDocs, ext == "json", fileSize <= maxDevDocsBytes else { continue }
                    scanned += 1; if let m = scanLargeFile(at: resolved, displayPath: displayPath, lowerPath: lowerPath, terms: terms) { candidates.append(m) }
                    continue
                }
                scanned += 1
                guard let content = try? String(contentsOf: resolved, encoding: .utf8), !content.isEmpty else { continue }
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

    private static func scanLargeFile(at url: URL, displayPath: String, lowerPath: String, terms: [String]) -> Match? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }; defer { try? handle.close() }
        var matched: Set<String> = [], bestSnippet: String?, bestCount = 0
        let pathScore = terms.reduce(0) { $0 + (lowerPath.contains($1) ? 5 : 0) }
        while let data = try? handle.read(upToCount: 256 * 1024), !data.isEmpty {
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
