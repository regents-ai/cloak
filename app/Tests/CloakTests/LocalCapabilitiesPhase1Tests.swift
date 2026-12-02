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

        // Native tool-calling wire round-trip (CloakDoor -> LocalLlama -> VmlxWorker -> LocalAnswer).
        let toolsJSON = #"[{"type":"function","function":{"name":"get_weather","parameters":{"type":"object"}}}]"#
        let toolReq = try #require(LocalLlama.request([
            .system("You have tools."),
            .user("Weather in Austin?"),
            .assistant("", toolCalls: [LocalToolCall(id: "call_1", name: "get_weather", argumentsJSON: #"{"city":"Austin"}"#)]),
            .tool(#"{"temp_f":72}"#, toolCallID: "call_1"),
        ], reasoningEffort: .fast, toolsJSON: toolsJSON))
        let toolRoot = try #require(try JSONSerialization.jsonObject(with: toolReq) as? [String: Any])
        #expect(toolRoot["tools_json"] as? String == toolsJSON)
        let toolMsgs = try #require(toolRoot["messages"] as? [[String: Any]])
        #expect(toolMsgs.count == 4)
        #expect(toolMsgs[0]["role"] as? String == "system")
        #expect((toolMsgs[2]["tool_calls"] as? [[String: Any]])?.count == 1)
        #expect(toolMsgs[3]["role"] as? String == "tool")
        #expect(toolMsgs[3]["tool_call_id"] as? String == "call_1")

        let replyJSON = Data(#"{"choices":[{"message":{"content":"","tool_calls":[{"id":"call_9","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Austin\"}"}}]},"finish_reason":"tool_calls"}]}"#.utf8)
        let decodedReply = try #require(LocalLlama.answer(replyJSON))
        #expect(decodedReply.finishReason == "tool_calls")
        #expect(decodedReply.toolCalls.count == 1)
        #expect(decodedReply.toolCalls[0].name == "get_weather")
        #expect(decodedReply.toolCalls[0].argumentsJSON.contains("Austin"))
    }

    // MARK: - 4. Role-Based Tested Model Catalog Invariants

    @Test func testedCatalogSeparatesMetricsAndEnforcesHonestCapabilityBadges() throws {
        // Every built-in model record must separate download, working memory, and tested context.
        // Standard resident models require workingMemoryGB >= downloadGB; SSD-streamed n-gram models
        // explicitly label their lower resident working memory in `resourceSummary`.
        let ssdStreamedIDs: Set<String> = ["qwen38-flash-next-jang2l", "qwen38-flash-next-jang4m"]
        for name in [
            "qwen35-4b-vmlx",
            "inkling-mini-jangh2",
            "inkling-mini-nano",
            "inkling-mini-ora-2.6bpw",
            "inkling-mini-ora-2.4bpw",
            "inkling-mini-ud-q3-gguf",
            "inkling-mini-nvfp4-gguf",
            "inkling-mini-cyber-iq4",
            "inkling-mini-cyber-q6k",
            "qwen38-27b-vmlx",
            "qwen38-flash-next-jang2l",
            "qwen38-flash-next-jang4m",
        ] {
            let rec = LocalModelCatalog.builtInRecord(for: name)
            #expect(rec != nil, "Missing tested catalog record for built-in model \(name)")
            if let rec {
                #expect(rec.downloadGB > 0)
                #expect(rec.workingMemoryGB > 0)
                if ssdStreamedIDs.contains(name) {
                    #expect(rec.workingMemoryGB < rec.downloadGB)
                    #expect(rec.resourceSummary.contains("SSD n-gram"))
                } else {
                    #expect(rec.workingMemoryGB >= rec.downloadGB)
                }
                #expect(rec.testedContextTokens > 0)
            }
        }

        // Verified built-in capability pills reflect exact end-to-end hardware evals.
        let qwen4b = try #require(LocalModelCatalog.builtInRecord(for: "qwen35-4b-vmlx"))
        #expect(qwen4b.capabilities.images && qwen4b.capabilities.tools)
        #expect(qwen4b.capabilities.badges.contains("Photos"))
        #expect(qwen4b.capabilities.badges.contains("Coding tools"))

        let inklingFast = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-jangh2"))
        #expect(!inklingFast.capabilities.images)
        #expect(inklingFast.capabilities.tools)
        #expect(!inklingFast.capabilities.badges.contains("Photos"))
        #expect(inklingFast.capabilities.badges.contains("Coding tools"))

        let inklingNano = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-nano"))
        #expect(inklingNano.capabilities.images && inklingNano.capabilities.tools)
        #expect(inklingNano.capabilities.badges.contains("Photos"))
        #expect(inklingNano.capabilities.badges.contains("Coding tools"))
        #expect(inklingNano.minMacRAMGiB == 32)
        #expect(inklingNano.status == .verifiedAlternative)

        let inklingOra26 = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-ora-2.6bpw"))
        #expect(inklingOra26.capabilities.images)
        #expect(!inklingOra26.capabilities.tools)
        #expect(inklingOra26.capabilities.badges.contains("Photos"))
        #expect(inklingOra26.minMacRAMGiB == 16)

        let inklingOra24 = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-ora-2.4bpw"))
        #expect(inklingOra24.capabilities.images)
        #expect(!inklingOra24.capabilities.tools)
        #expect(inklingOra24.capabilities.badges.contains("Photos"))
        #expect(inklingOra24.minMacRAMGiB == 16)

        let qwen27b = try #require(LocalModelCatalog.builtInRecord(for: "qwen38-27b-vmlx"))
        #expect(qwen27b.capabilities.images && qwen27b.capabilities.tools)
        #expect(qwen27b.minMacRAMGiB == 36)
        #expect(qwen27b.recommendedMinChipTier == .max)

        let qwenFlash2L = try #require(LocalModelCatalog.builtInRecord(for: "qwen38-flash-next-jang2l"))
        #expect(qwenFlash2L.capabilities.images && qwenFlash2L.capabilities.tools)
        #expect(qwenFlash2L.capabilities.badges.contains("Photos"))
        #expect(qwenFlash2L.capabilities.badges.contains("Coding tools"))
        #expect(qwenFlash2L.highlightBadge == "Best local coding model")
        #expect(qwenFlash2L.minMacRAMGiB == 64)
        #expect(qwenFlash2L.license == "qwen-community-1.0")

        let qwenFlash4M = try #require(LocalModelCatalog.builtInRecord(for: "qwen38-flash-next-jang4m"))
        #expect(qwenFlash4M.capabilities.images && qwenFlash4M.capabilities.tools)
        #expect(qwenFlash4M.highlightBadge == "Best local coding model")
        #expect(qwenFlash4M.minMacRAMGiB == 128)
        #expect(qwenFlash4M.recommendedMinChipTier == .max)
        #expect(qwenFlash4M.license == "qwen-community-1.0")

        let inklingGGUF = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-nvfp4-gguf"))
        #expect(!inklingGGUF.capabilities.images && !inklingGGUF.capabilities.tools)

        let inklingCyberIQ4 = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-cyber-iq4"))
        #expect(inklingCyberIQ4.role == .specialist)
        #expect(inklingCyberIQ4.capabilities.images && inklingCyberIQ4.capabilities.reasoningEffort)
        #expect(!inklingCyberIQ4.capabilities.tools)
        #expect(inklingCyberIQ4.capabilities.badges.contains("Photos"))
        #expect(inklingCyberIQ4.capabilities.badges.contains("Thinking depth"))
        #expect(inklingCyberIQ4.highlightBadge == "Cybersecurity & CTI")
        #expect(inklingCyberIQ4.minMacRAMGiB == 32)
        #expect(inklingCyberIQ4.license == "Apache-2.0")

        let inklingCyberQ6K = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-cyber-q6k"))
        #expect(inklingCyberQ6K.role == .specialist)
        #expect(inklingCyberQ6K.capabilities.images && inklingCyberQ6K.capabilities.reasoningEffort)
        #expect(inklingCyberQ6K.minMacRAMGiB == 36)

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
        // 8 GB Base Mac: built-in Qwen 3.5 4B (Fast + Vision) handles Everyday, Fast & small, and Coding cleanly!
        #expect(LocalModelCatalog.recommended(for: .fastSmall, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "qwen35-4b-vmlx")
        #expect(LocalModelCatalog.recommended(for: .everyday, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "qwen35-4b-vmlx")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "qwen35-4b-vmlx")

        // 16 GB Base Mac: Everyday is Inkling JANGH2; Fast & small is Qwen 3.5 4B; Coding steps down cleanly.
        #expect(LocalModelCatalog.recommended(for: .everyday, memoryGiB: 16, chipTier: .base, chipGeneration: 1)?.id == "inkling-mini-jangh2")
        #expect(LocalModelCatalog.recommended(for: .fastSmall, memoryGiB: 16, chipTier: .base, chipGeneration: 1)?.id == "qwen35-4b-vmlx")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 16, chipTier: .base, chipGeneration: 1)?.id == "inkling-mini-jangh2")

        // 32 GB Base/Pro Mac: sparse MoE (Inkling NVFP4 / Qwen3.6-35B-A3B) ranks ahead of dense 27B (Qwen 3.8 / DaisyRose).
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 32, chipTier: .base, chipGeneration: 4)?.id == "inkling-mini-nvfp4-gguf")
        let base32Coding = LocalModelCatalog.records(for: .codingTools, memoryGiB: 32, chipTier: .base)
        let moeIdx = try #require(base32Coding.firstIndex(where: { $0.id == "qwen3.6-35b-a3b" }))
        let denseIdx = try #require(base32Coding.firstIndex(where: { $0.id == "qwen38-27b-vmlx" }))
        #expect(moeIdx < denseIdx)
        #expect(base32Coding[denseIdx].bandwidthNote(chipTier: .base) == "Best on Max/Ultra")
        #expect(base32Coding[moeIdx].bandwidthNote(chipTier: .base) == nil)

        // 48 GB Max Mac: built-in Qwen 3.8 27B (Coding + Vision) wins Coding & tools with zero bandwidth warning.
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 48, chipTier: .max, chipGeneration: 4)?.id == "qwen38-27b-vmlx")
        #expect(base32Coding[denseIdx].bandwidthNote(chipTier: .max) == nil)
        #expect(LocalModelCatalog.hardwareGuidance(memoryGiB: 48, chipTier: .max, chipGeneration: 4).contains("Max tier"))
        #expect(LocalModelCatalog.hardwareGuidance(memoryGiB: 32, chipTier: .base, chipGeneration: 4).contains("Base/Pro tier"))

        // 64 GB & 128 GB+ Macs: Qwen 3.8 Flash Next wins Coding & tools ("Best local coding model").
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 64, chipTier: .pro, chipGeneration: 4)?.id == "qwen38-flash-next-jang2l")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 64, chipTier: .max, chipGeneration: 5)?.id == "qwen38-flash-next-jang2l")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 128, chipTier: .max, chipGeneration: 4)?.id == "qwen38-flash-next-jang4m")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 256, chipTier: .ultra, chipGeneration: 5)?.id == "qwen38-flash-next-jang4m")

        // 64 GB M5 Max & 256 GB M5 Ultra guidance.
        let m5Guidance64 = LocalModelCatalog.hardwareGuidance(memoryGiB: 64, chipTier: .max, chipGeneration: 5)
        #expect(m5Guidance64.contains("M5 Neural Accelerator"))
        #expect(m5Guidance64.contains("Qwen 3.8 Flash Next"))
        #expect(m5Guidance64.contains("best local coding model"))
        let m5Guidance256 = LocalModelCatalog.hardwareGuidance(memoryGiB: 256, chipTier: .ultra, chipGeneration: 5)
        #expect(m5Guidance256.contains("Inkling 2 Small"))
        #expect(m5Guidance256.contains("Qwen 3.8 Flash Next 4M"))
        #expect(LocalModelCatalog.records(for: .specialist, memoryGiB: 64, chipTier: .max).contains(where: { $0.id == "kolibri-1.1" }))
    }
}
