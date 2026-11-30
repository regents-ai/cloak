import AppKit
import CloakChat
@testable import CloakSupervisor
import CoreGraphics
import Foundation
import ImageIO
import PDFKit
import Speech
import Testing
import UniformTypeIdentifiers

@Suite
struct LocalCapabilitiesPhase1Tests {
    // MARK: - Helper: Render Synthetic Table PNG & Multi-Page PDF

    private static func renderFinancialTablePNG() throws -> Data {
        let width = 820
        let height = 420
        let ctx = try #require(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        ctx.setStrokeColor(CGColor(red: 0, green: 0, blue: 0, alpha: 1))
        ctx.setLineWidth(2)
        for row in 0...3 {
            let y = CGFloat(330 - row * 60)
            ctx.move(to: CGPoint(x: 40, y: y))
            ctx.addLine(to: CGPoint(x: 760, y: y))
        }
        for col in [40.0, 390.0, 760.0] {
            ctx.move(to: CGPoint(x: col, y: 150))
            ctx.addLine(to: CGPoint(x: col, y: 330))
        }
        ctx.strokePath()

        func draw(_ text: String, x: CGFloat, y: CGFloat) {
            let attr = NSAttributedString(string: text, attributes: [
                .font: NSFont.systemFont(ofSize: 22),
                .foregroundColor: NSColor.black,
            ])
            let line = CTLineCreateWithAttributedString(attr)
            ctx.textPosition = CGPoint(x: x, y: y)
            CTLineDraw(line, ctx)
        }
        draw("Quarterly Financial Summary", x: 40, y: 360)
        draw("Metric", x: 60, y: 290)
        draw("Amount", x: 410, y: 290)
        draw("Revenue", x: 60, y: 230)
        draw("$1,250,000", x: 410, y: 230)
        draw("Expenses", x: 60, y: 170)
        draw("$420,500", x: 410, y: 170)

        let cgImage = try #require(ctx.makeImage())
        let buffer = NSMutableData()
        let dest = try #require(CGImageDestinationCreateWithData(buffer, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(dest, cgImage, nil)
        #expect(CGImageDestinationFinalize(dest))
        return buffer as Data
    }

    private static func renderBlankPhotoPNG() throws -> Data {
        let width = 320
        let height = 240
        let ctx = try #require(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        ctx.setFillColor(CGColor(red: 0.15, green: 0.45, blue: 0.85, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        ctx.setFillColor(CGColor(red: 0.95, green: 0.75, blue: 0.2, alpha: 1))
        ctx.fillEllipse(in: CGRect(x: 90, y: 60, width: 140, height: 120))
        let cgImage = try #require(ctx.makeImage())
        let buffer = NSMutableData()
        let dest = try #require(CGImageDestinationCreateWithData(buffer, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(dest, cgImage, nil)
        #expect(CGImageDestinationFinalize(dest))
        return buffer as Data
    }

    // MARK: - 1. Structured Document Reading (RecognizeDocumentsRequest + PDF Pages)

    @Test func structuredDocumentImageExtractsMarkdownTablesAndVisualBytes() async throws {
        let dir = URL(filePath: "/tmp").appending(path: "cloak-phase1-doc-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let pngURL = dir.appending(path: "financials.png")
        try Self.renderFinancialTablePNG().write(to: pngURL)

        let attachment = try await LocalAttachment.fromAsync(url: pngURL)
        #expect(attachment.kind == .image)
        #expect(attachment.hasImagePayload)
        #expect(attachment.imageMIMEType == "image/jpeg")
        #expect(attachment.imageDimensions == "820×420")
        #expect(attachment.hasExtractedText)
        #expect(attachment.text.contains("1,250,000"))
        #expect(attachment.text.contains("420,500"))
        #expect(attachment.tableCount >= 1)
        #expect(attachment.text.contains("| Metric | Amount |") || attachment.text.contains("| --- | --- |"))
        #expect(attachment.detailBadge?.contains("table") == true)
    }

    @Test func purePhotoWithoutTextSucceedsWithVisualPayloadAndHonestContextFallback() async throws {
        let dir = URL(filePath: "/tmp").appending(path: "cloak-phase1-photo-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let photoURL = dir.appending(path: "sunset.png")
        try Self.renderBlankPhotoPNG().write(to: photoURL)

        let attachment = try await LocalAttachment.fromAsync(url: photoURL)
        #expect(attachment.kind == .image)
        #expect(attachment.hasImagePayload)
        #expect(!attachment.hasExtractedText)
        #expect(attachment.imageDataURI?.hasPrefix("data:image/jpeg;base64,") == true)
        #expect(attachment.detailBadge == "320×240 · Photo")

        let visionBlock = try #require(LocalContextBuilder.attachmentsBlock(for: [attachment], visionIncluded: true))
        #expect(visionBlock.contains("visual analysis"))

        let textOnlyBlock = try #require(LocalContextBuilder.attachmentsBlock(for: [attachment], visionIncluded: false))
        #expect(textOnlyBlock.contains("text-only"))
    }

    @Test func scannedPDFPreservesExplicitPageReferencesAndStructuredTables() async throws {
        let dir = URL(filePath: "/tmp").appending(path: "cloak-phase1-pdf-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let pdfURL = dir.appending(path: "report.pdf")
        let pdf = PDFDocument()
        let tableImage = try #require(NSImage(data: try Self.renderFinancialTablePNG()))
        let page1 = try #require(PDFPage(image: tableImage))
        let page2 = try #require(PDFPage(image: tableImage))
        pdf.insert(page1, at: 0)
        pdf.insert(page2, at: 1)
        #expect(pdf.write(to: pdfURL))

        let attachment = try await LocalAttachment.fromAsync(url: pdfURL)
        #expect(attachment.kind == .pdf)
        #expect(attachment.pageCount == 2)
        #expect(attachment.tableCount >= 2)
        #expect(attachment.text.contains("--- Page 1 of 2 ---"))
        #expect(attachment.text.contains("--- Page 2 of 2 ---"))
        #expect(attachment.text.contains("1,250,000"))
        #expect(attachment.detailBadge == "2 pages · \(attachment.tableCount) tables")
    }

    // MARK: - 2. Offline Audio Transcription (macOS 26 SpeechAnalyzer)

    @Test func offlineAudioFileTranscriptionProducesTimestampedTranscript() async throws {
        guard SpeechTranscriber.isAvailable else { return }
        let dir = URL(filePath: "/tmp").appending(path: "cloak-phase1-audio-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let audioURL = dir.appending(path: "briefing.aiff")
        let say = Process()
        say.executableURL = URL(filePath: "/usr/bin/say")
        say.arguments = ["-o", audioURL.path, "Quarterly revenue reached one million two hundred fifty thousand dollars."]
        try say.run()
        say.waitUntilExit()
        #expect(say.terminationStatus == 0)

        let attachment = try await LocalAttachment.fromAsync(url: audioURL)
        #expect(attachment.kind == .audio)
        #expect((attachment.durationSeconds ?? 0) > 1.0)
        #expect(attachment.text.contains("Audio transcript: briefing.aiff"))
        #expect(attachment.text.contains("transcription only; no translation or speaker labels"))
        #expect(attachment.text.contains("[00:"))
        #expect(attachment.text.lowercased().contains("revenue"))
        #expect(attachment.detailBadge?.contains("Transcript") == true)
    }

    // MARK: - 3. Multimodal LocalLlama Wire Invariants

    @Test func multimodalConversationWireEncodingAndFailClosedGuards() throws {
        let png = try Self.renderBlankPhotoPNG()
        let requestData = try #require(LocalLlama.request([
            .user("What shapes are in this picture?", images: [png, png, png, png, png]),
            .assistant("I see a yellow circle on blue.", thinking: "checked shape"),
            .user("Confirm color."),
        ], reasoningEffort: .fast))

        let root = try #require(try JSONSerialization.jsonObject(with: requestData) as? [String: Any])
        #expect(root["reasoning_effort"] as? String == "low")
        let messages = try #require(root["messages"] as? [[String: Any]])
        #expect(messages.count == 3)
        // Bounded at max 4 images per user message!
        let userImages = try #require(messages[0]["images"] as? [String])
        #expect(userImages.count == 4)
        #expect(Data(base64Encoded: userImages[0]) == png)
        // Assistant messages NEVER emit images, and preserve reasoning_content.
        #expect(messages[1]["images"] == nil)
        #expect(messages[1]["reasoning_content"] as? String == "checked shape")
        // Text-only user turns omit the images field cleanly.
        #expect(messages[2]["images"] == nil)
    }

    // MARK: - 4. Role-Based Tested Model Catalog Invariants

    @Test func testedCatalogSeparatesMetricsAndEnforcesHonestCapabilityBadges() throws {
        // Every built-in model record must separate download, working memory (>= download), and tested context.
        for name in ["inkling-mini-jangh2", "inkling-mini-ud-q3-gguf", "inkling-mini-nvfp4-gguf"] {
            let rec = LocalModelCatalog.builtInRecord(for: name)
            #expect(rec != nil, "Missing tested catalog record for built-in model \(name)")
            if let rec {
                #expect(rec.downloadGB > 0)
                #expect(rec.workingMemoryGB >= rec.downloadGB)
                #expect(rec.testedContextTokens > 0)
                // Current built-in JANGH2/GGUF models are text-only & do not pass tools: never advertise false badges!
                #expect(!rec.capabilities.images)
                #expect(!rec.capabilities.tools)
                #expect(!rec.capabilities.badges.contains("Photos"))
                #expect(!rec.capabilities.badges.contains("Coding tools"))
            }
        }

        // External loopback vision servers accurately report Photos + Coding tools, while text-only models do not.
        let splashInkling = LocalModelCatalog.externalCapabilities(server: .splash, modelID: "Inkling-2-Mini-IQ4_NL")
        #expect(splashInkling.images)
        #expect(splashInkling.tools)
        #expect(splashInkling.badges.contains("Photos"))
        #expect(splashInkling.badges.contains("Coding tools"))

        let externalAion = LocalModelCatalog.externalCapabilities(server: .lmStudio, modelID: "microsoft/Aion-1.0-Instruct-2.3B")
        #expect(!externalAion.images)
        #expect(!externalAion.tools)
        #expect(!externalAion.badges.contains("Photos"))
        #expect(!externalAion.badges.contains("Coding tools"))

        let customSft = LocalModelCatalog.externalCapabilities(server: .ollama, modelID: "gitmoji-sft:v1")
        #expect(!customSft.images)
        #expect(!customSft.tools)

        let qwenCoding = LocalModelCatalog.externalCapabilities(server: .mlxServe, modelID: "Qwen/Qwen3.8-27B")
        #expect(qwenCoding.images)
        #expect(qwenCoding.tools)

        // Hardware-tier role recommendations work cleanly across chip generation, bandwidth tier, and RAM.
        // 8 GB Base Mac: gracefully steps Everyday & Coding down to Aion 2.3B instead of recommending OOM models.
        #expect(LocalModelCatalog.recommended(for: .fastSmall, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "aion-1.0-instruct-2.3b")
        #expect(LocalModelCatalog.recommended(for: .everyday, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "aion-1.0-instruct-2.3b")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "aion-1.0-instruct-2.3b")

        // 16 GB Base Mac: Everyday is lean Inkling JANGH2; Coding steps down instead of recommending 32 GB+ models.
        #expect(LocalModelCatalog.recommended(for: .everyday, memoryGiB: 16, chipTier: .base, chipGeneration: 1)?.id == "inkling-mini-jangh2")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 16, chipTier: .base, chipGeneration: 1)?.id == "inkling-mini-jangh2")

        // 32 GB Base/Pro Mac: sparse MoE (Inkling NVFP4 / Qwen3.6-35B-A3B) ranks ahead of dense 27B (Qwen3.8 / DaisyRose).
        let base32Coding = LocalModelCatalog.records(for: .codingTools, memoryGiB: 32, chipTier: .base)
        let moeIdx = try #require(base32Coding.firstIndex(where: { $0.id == "qwen3.6-35b-a3b" }))
        let denseIdx = try #require(base32Coding.firstIndex(where: { $0.id == "qwen3.8-27b" }))
        #expect(moeIdx < denseIdx)
        #expect(base32Coding[denseIdx].bandwidthNote(chipTier: .base) == "Best on Max/Ultra")
        #expect(base32Coding[moeIdx].bandwidthNote(chipTier: .base) == nil)

        // 48 GB Max Mac: Max bandwidth removes dense 27B warning & surfaces Inkling NVFP4 as verified coding pick.
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 48, chipTier: .max, chipGeneration: 4)?.id == "inkling-mini-nvfp4-gguf")
        #expect(base32Coding[denseIdx].bandwidthNote(chipTier: .max) == nil)
        #expect(LocalModelCatalog.hardwareGuidance(memoryGiB: 48, chipTier: .max, chipGeneration: 4).contains("Max tier"))
        #expect(LocalModelCatalog.hardwareGuidance(memoryGiB: 32, chipTier: .base, chipGeneration: 4).contains("Base/Pro tier"))

        // 64 GB M5 Max & 256 GB M5 Ultra guidance.
        #expect(LocalModelCatalog.hardwareGuidance(memoryGiB: 64, chipTier: .max, chipGeneration: 5).contains("M5 Neural Accelerator"))
        #expect(LocalModelCatalog.hardwareGuidance(memoryGiB: 256, chipTier: .ultra, chipGeneration: 5).contains("Inkling 2 Small"))
        #expect(LocalModelCatalog.records(for: .specialist, memoryGiB: 64, chipTier: .max).contains(where: { $0.id == "kolibri-1.1" }))
    }
}
