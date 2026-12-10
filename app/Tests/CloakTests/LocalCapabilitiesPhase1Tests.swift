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
    private static func renderFinancialTablePNG() throws -> Data {
        let (width, height) = (820, 420)
        let ctx = try #require(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1)); ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        ctx.setStrokeColor(CGColor(red: 0, green: 0, blue: 0, alpha: 1)); ctx.setLineWidth(2)
        for row in 0...3 { let y = CGFloat(330 - row * 60); ctx.move(to: CGPoint(x: 40, y: y)); ctx.addLine(to: CGPoint(x: 760, y: y)) }
        for col in [40.0, 390.0, 760.0] { ctx.move(to: CGPoint(x: col, y: 150)); ctx.addLine(to: CGPoint(x: col, y: 330)) }
        ctx.strokePath()
        func draw(_ text: String, x: CGFloat, y: CGFloat) {
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: 22), .foregroundColor: NSColor.black]))
            ctx.textPosition = CGPoint(x: x, y: y); CTLineDraw(line, ctx)
        }
        draw("Quarterly Financial Summary", x: 40, y: 360); draw("Metric", x: 60, y: 290); draw("Amount", x: 410, y: 290)
        draw("Revenue", x: 60, y: 230); draw("$1,250,000", x: 410, y: 230); draw("Expenses", x: 60, y: 170); draw("$420,500", x: 410, y: 170)
        let buffer = NSMutableData(), dest = try #require(CGImageDestinationCreateWithData(buffer, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(dest, try #require(ctx.makeImage()), nil); #expect(CGImageDestinationFinalize(dest))
        return buffer as Data
    }

    private static func renderBlankPhotoPNG() throws -> Data {
        let (width, height) = (320, 240)
        let ctx = try #require(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        ctx.setFillColor(CGColor(red: 0.15, green: 0.45, blue: 0.85, alpha: 1)); ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        ctx.setFillColor(CGColor(red: 0.95, green: 0.75, blue: 0.2, alpha: 1)); ctx.fillEllipse(in: CGRect(x: 90, y: 60, width: 140, height: 120))
        let buffer = NSMutableData(), dest = try #require(CGImageDestinationCreateWithData(buffer, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(dest, try #require(ctx.makeImage()), nil); #expect(CGImageDestinationFinalize(dest))
        return buffer as Data
    }

    @Test func structuredDocumentImageExtractsMarkdownTablesAndVisualBytes() async throws {
        let dir = URL(filePath: "/tmp").appending(path: "cloak-phase1-doc-\(UUID().uuidString.prefix(8))"); try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: dir) }
        let pngURL = dir.appending(path: "financials.png"); try Self.renderFinancialTablePNG().write(to: pngURL)
        let a = try await LocalAttachment.fromAsync(url: pngURL)
        #expect(a.kind == .image); #expect(a.hasImagePayload); #expect(a.imageMIMEType == "image/jpeg"); #expect(a.imageDimensions == "820×420")
        #expect(a.hasExtractedText); #expect(a.text.contains("1,250,000")); #expect(a.text.contains("420,500")); #expect(a.tableCount >= 1)
        #expect(a.text.contains("| Metric | Amount |") || a.text.contains("| --- | --- |")); #expect(a.detailBadge?.contains("table") == true)
    }

    @Test func purePhotoWithoutTextSucceedsWithVisualPayloadAndHonestContextFallback() async throws {
        let dir = URL(filePath: "/tmp").appending(path: "cloak-phase1-photo-\(UUID().uuidString.prefix(8))"); try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: dir) }
        let photoURL = dir.appending(path: "sunset.png"); try Self.renderBlankPhotoPNG().write(to: photoURL)
        let a = try await LocalAttachment.fromAsync(url: photoURL)
        #expect(a.kind == .image); #expect(a.hasImagePayload); #expect(!a.hasExtractedText); #expect(a.imageDataURI?.hasPrefix("data:image/jpeg;base64,") == true); #expect(a.detailBadge == "320×240 · Photo")
        #expect((try #require(LocalContextBuilder.attachmentsBlock(for: [a], visionIncluded: true))).contains("visual analysis"))
        #expect((try #require(LocalContextBuilder.attachmentsBlock(for: [a], visionIncluded: false))).contains("text-only"))
    }

    @Test func scannedPDFPreservesExplicitPageReferencesAndStructuredTables() async throws {
        let dir = URL(filePath: "/tmp").appending(path: "cloak-phase1-pdf-\(UUID().uuidString.prefix(8))"); try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: dir) }
        let pdfURL = dir.appending(path: "report.pdf"), pdf = PDFDocument(), tableImage = try #require(NSImage(data: try Self.renderFinancialTablePNG()))
        pdf.insert(try #require(PDFPage(image: tableImage)), at: 0); pdf.insert(try #require(PDFPage(image: tableImage)), at: 1); #expect(pdf.write(to: pdfURL))
        let a = try await LocalAttachment.fromAsync(url: pdfURL)
        #expect(a.kind == .pdf); #expect(a.pageCount == 2); #expect(a.tableCount >= 2); #expect(a.text.contains("--- Page 1 of 2 ---")); #expect(a.text.contains("--- Page 2 of 2 ---"))
        #expect(a.text.contains("1,250,000")); #expect(a.detailBadge == "2 pages · \(a.tableCount) tables")
    }

    @Test func offlineAudioFileTranscriptionProducesTimestampedTranscript() async throws {
        guard SpeechTranscriber.isAvailable else { return }
        let dir = URL(filePath: "/tmp").appending(path: "cloak-phase1-audio-\(UUID().uuidString.prefix(8))"); try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: dir) }
        let audioURL = dir.appending(path: "briefing.aiff"), say = Process()
        say.executableURL = URL(filePath: "/usr/bin/say"); say.arguments = ["-o", audioURL.path, "Quarterly revenue reached one million two hundred fifty thousand dollars."]
        try say.run(); say.waitUntilExit(); #expect(say.terminationStatus == 0)
        let a = try await LocalAttachment.fromAsync(url: audioURL)
        #expect(a.kind == .audio); #expect((a.durationSeconds ?? 0) > 1.0); #expect(a.text.contains("Audio transcript: briefing.aiff"))
        #expect(a.text.contains("transcription only; no translation or speaker labels")); #expect(a.text.contains("[00:")); #expect(a.text.lowercased().contains("revenue")); #expect(a.detailBadge?.contains("Transcript") == true)
    }

    @Test func multimodalConversationWireEncodingAndFailClosedGuards() throws {
        let png = try Self.renderBlankPhotoPNG()
        let requestData = try #require(LocalLlama.request([.user("What shapes are in this picture?", images: [png, png, png, png, png]), .assistant("I see a yellow circle on blue.", thinking: "checked shape"), .user("Confirm color.")], reasoningEffort: .fast))
        let root = try #require(try JSONSerialization.jsonObject(with: requestData) as? [String: Any]); #expect(root["reasoning_effort"] as? String == "low")
        let messages = try #require(root["messages"] as? [[String: Any]]); #expect(messages.count == 3)
        let userImages = try #require(messages[0]["images"] as? [String]); #expect(userImages.count == 4); #expect(Data(base64Encoded: userImages[0]) == png)
        #expect(messages[1]["images"] == nil); #expect(messages[1]["reasoning_content"] as? String == "checked shape"); #expect(messages[2]["images"] == nil)
        let toolsJSON = #"[{"type":"function","function":{"name":"get_weather","parameters":{"type":"object"}}}]"#
        let toolReq = try #require(LocalLlama.request([.system("You have tools."), .user("Weather in Austin?"), .assistant("", toolCalls: [LocalToolCall(id: "call_1", name: "get_weather", argumentsJSON: #"{"city":"Austin"}"#)]), .tool(#"{"temp_f":72}"#, toolCallID: "call_1")], reasoningEffort: .fast, toolsJSON: toolsJSON))
        let toolRoot = try #require(try JSONSerialization.jsonObject(with: toolReq) as? [String: Any]); #expect(toolRoot["tools_json"] as? String == toolsJSON)
        let toolMsgs = try #require(toolRoot["messages"] as? [[String: Any]])
        #expect(toolMsgs.count == 4); #expect(toolMsgs[0]["role"] as? String == "system"); #expect((toolMsgs[2]["tool_calls"] as? [[String: Any]])?.count == 1); #expect(toolMsgs[3]["role"] as? String == "tool"); #expect(toolMsgs[3]["tool_call_id"] as? String == "call_1")
        let decodedReply = try #require(LocalLlama.answer(Data(#"{"choices":[{"message":{"content":"","tool_calls":[{"id":"call_9","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Austin\"}"}}]},"finish_reason":"tool_calls"}]}"#.utf8)))
        #expect(decodedReply.finishReason == "tool_calls"); #expect(decodedReply.toolCalls.count == 1); #expect(decodedReply.toolCalls[0].name == "get_weather"); #expect(decodedReply.toolCalls[0].argumentsJSON.contains("Austin"))
    }

    @Test func testedCatalogSeparatesMetricsAndEnforcesHonestCapabilityBadges() throws {
        let ssdStreamedIDs: Set<String> = ["qwen38-flash-next-jang2l", "qwen38-flash-next-jang4m", "qwen4-35b-a3b-ud-q3"]
        for name in ["qwen35-4b-vmlx", "inkling-mini-jangh2", "qwen4-35b-a3b-ud-q3", "inkling-mini-nano", "inkling-mini-ora-2.6bpw", "inkling-mini-ora-2.4bpw", "inkling-mini-ud-q3-gguf", "inkling-mini-nvfp4-gguf", "inkling-mini-cyber-iq4", "inkling-mini-cyber-q6k", "qwen38-27b-vmlx", "qwen38-flash-next-jang2l", "qwen38-flash-next-jang4m"] {
            let rec = LocalModelCatalog.builtInRecord(for: name); #expect(rec != nil, "Missing tested catalog record for built-in model \(name)")
            if let rec {
                #expect(rec.downloadGB > 0); #expect(rec.workingMemoryGB > 0); #expect(rec.testedContextTokens > 0)
                if ssdStreamedIDs.contains(name) { #expect(rec.workingMemoryGB < rec.downloadGB); #expect(rec.resourceSummary.contains("SSD n-gram")) } else { #expect(rec.workingMemoryGB >= rec.downloadGB) }
            }
        }
        let qwen4b = try #require(LocalModelCatalog.builtInRecord(for: "qwen35-4b-vmlx")); #expect(qwen4b.capabilities.images && qwen4b.capabilities.tools && qwen4b.capabilities.badges.contains("Photos") && qwen4b.capabilities.badges.contains("Coding tools"))
        let inklingFast = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-jangh2")); #expect(!inklingFast.capabilities.images && inklingFast.capabilities.tools && !inklingFast.capabilities.badges.contains("Photos") && inklingFast.capabilities.badges.contains("Coding tools"))
        let inklingNano = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-nano")); #expect(inklingNano.capabilities.images && inklingNano.capabilities.tools && inklingNano.capabilities.badges.contains("Photos") && inklingNano.capabilities.badges.contains("Coding tools") && inklingNano.minMacRAMGiB == 32 && inklingNano.status == .verifiedAlternative)
        let inklingOra26 = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-ora-2.6bpw")); #expect(inklingOra26.capabilities.images && !inklingOra26.capabilities.tools && inklingOra26.capabilities.badges.contains("Photos") && inklingOra26.minMacRAMGiB == 16)
        let inklingOra24 = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-ora-2.4bpw")); #expect(inklingOra24.capabilities.images && !inklingOra24.capabilities.tools && inklingOra24.capabilities.badges.contains("Photos") && inklingOra24.minMacRAMGiB == 16)
        let qwen27b = try #require(LocalModelCatalog.builtInRecord(for: "qwen38-27b-vmlx")); #expect(qwen27b.capabilities.images && qwen27b.capabilities.tools && qwen27b.minMacRAMGiB == 36 && qwen27b.recommendedMinChipTier == .max)
        let qwenFlash2L = try #require(LocalModelCatalog.builtInRecord(for: "qwen38-flash-next-jang2l")); #expect(qwenFlash2L.capabilities.images && qwenFlash2L.capabilities.tools && qwenFlash2L.capabilities.badges.contains("Photos") && qwenFlash2L.capabilities.badges.contains("Coding tools") && qwenFlash2L.minMacRAMGiB == 64 && qwenFlash2L.license == "qwen-community-1.0")
        let qwenFlash4M = try #require(LocalModelCatalog.builtInRecord(for: "qwen38-flash-next-jang4m")); #expect(qwenFlash4M.capabilities.images && qwenFlash4M.capabilities.tools && qwenFlash4M.minMacRAMGiB == 128 && qwenFlash4M.recommendedMinChipTier == .max && qwenFlash4M.license == "qwen-community-1.0")
        let inklingGGUF = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-nvfp4-gguf")); #expect(!inklingGGUF.capabilities.images && !inklingGGUF.capabilities.tools)
        let inklingCyberIQ4 = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-cyber-iq4")); #expect(inklingCyberIQ4.role == .specialist && inklingCyberIQ4.capabilities.images && inklingCyberIQ4.capabilities.reasoningEffort && !inklingCyberIQ4.capabilities.tools && inklingCyberIQ4.capabilities.badges.contains("Photos") && inklingCyberIQ4.capabilities.badges.contains("Thinking depth") && inklingCyberIQ4.minMacRAMGiB == 32 && inklingCyberIQ4.license == "Apache-2.0")
        let inklingCyberQ6K = try #require(LocalModelCatalog.builtInRecord(for: "inkling-mini-cyber-q6k")); #expect(inklingCyberQ6K.role == .specialist && inklingCyberQ6K.capabilities.images && inklingCyberQ6K.capabilities.reasoningEffort && inklingCyberQ6K.minMacRAMGiB == 36)
        let splashInkling = LocalModelCatalog.externalCapabilities(server: .splash, modelID: "Inkling-2-Mini-IQ4_NL"); #expect(splashInkling.images && splashInkling.tools && splashInkling.badges.contains("Photos") && splashInkling.badges.contains("Coding tools"))
        let externalAion = LocalModelCatalog.externalCapabilities(server: .lmStudio, modelID: "microsoft/Aion-1.0-Instruct-2.3B"); #expect(!externalAion.images && !externalAion.tools && !externalAion.badges.contains("Photos") && !externalAion.badges.contains("Coding tools"))
        let customSft = LocalModelCatalog.externalCapabilities(server: .ollama, modelID: "gitmoji-sft:v1"); #expect(!customSft.images && !customSft.tools)
        let qwenCoding = LocalModelCatalog.externalCapabilities(server: .mlxServe, modelID: "Qwen/Qwen3.8-27B"); #expect(qwenCoding.images && qwenCoding.tools)
        #expect(LocalModelCatalog.recommended(for: .fastSmall, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "qwen35-4b-vmlx")
        #expect(LocalModelCatalog.recommended(for: .everyday, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "qwen35-4b-vmlx")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 8, chipTier: .base, chipGeneration: 2)?.id == "qwen35-4b-vmlx")
        #expect(LocalModelCatalog.recommended(for: .everyday, memoryGiB: 16, chipTier: .base, chipGeneration: 1)?.id == "inkling-mini-jangh2")
        #expect(LocalModelCatalog.recommendedList(for: .everyday, memoryGiB: 16, chipTier: .base, chipGeneration: 1).map(\.id) == ["inkling-mini-jangh2"])
        #expect(LocalModelCatalog.recommendedList(for: .everyday, memoryGiB: 48, chipTier: .max, chipGeneration: 4).map(\.id) == ["inkling-mini-jangh2", "qwen4-35b-a3b-ud-q3"])
        let qwen4 = try #require(LocalModelCatalog.builtInRecord(for: "qwen4-35b-a3b-ud-q3")); #expect(qwen4.role == .everyday && qwen4.capabilities.images && qwen4.capabilities.tools && qwen4.minMacRAMGiB == 32 && qwen4.repo == "Qwen/Qwen4-35B-A3B")
        #expect(LocalModelCatalog.recommended(for: .fastSmall, memoryGiB: 16, chipTier: .base, chipGeneration: 1)?.id == "qwen35-4b-vmlx")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 16, chipTier: .base, chipGeneration: 1)?.id == "inkling-mini-jangh2")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 32, chipTier: .base, chipGeneration: 4)?.id == "inkling-mini-nvfp4-gguf")
        let base32Coding = LocalModelCatalog.records(for: .codingTools, memoryGiB: 32, chipTier: .base)
        let moeIdx = try #require(base32Coding.firstIndex(where: { $0.id == "qwen3.6-35b-a3b" })), denseIdx = try #require(base32Coding.firstIndex(where: { $0.id == "qwen38-27b-vmlx" }))
        #expect(moeIdx < denseIdx); #expect(base32Coding[denseIdx].bandwidthNote(chipTier: .base) == "Best on Max/Ultra"); #expect(base32Coding[moeIdx].bandwidthNote(chipTier: .base) == nil)
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 48, chipTier: .max, chipGeneration: 4)?.id == "qwen38-27b-vmlx"); #expect(base32Coding[denseIdx].bandwidthNote(chipTier: .max) == nil)
        #expect(LocalModelCatalog.hardwareGuidance(memoryGiB: 48, chipTier: .max, chipGeneration: 4).contains("Max tier")); #expect(LocalModelCatalog.hardwareGuidance(memoryGiB: 32, chipTier: .base, chipGeneration: 4).contains("Base/Pro tier"))
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 64, chipTier: .pro, chipGeneration: 4)?.id == "qwen38-flash-next-jang2l")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 64, chipTier: .max, chipGeneration: 5)?.id == "qwen38-flash-next-jang2l")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 128, chipTier: .max, chipGeneration: 4)?.id == "qwen38-flash-next-jang4m")
        #expect(LocalModelCatalog.recommended(for: .codingTools, memoryGiB: 256, chipTier: .ultra, chipGeneration: 5)?.id == "qwen38-flash-next-jang4m")
        let m5Guidance64 = LocalModelCatalog.hardwareGuidance(memoryGiB: 64, chipTier: .max, chipGeneration: 5)
        #expect(m5Guidance64.contains("M5 Neural Accelerator") && m5Guidance64.contains("Qwen 3.8 Flash Next") && m5Guidance64.contains("best local coding model"))
        let m5Guidance256 = LocalModelCatalog.hardwareGuidance(memoryGiB: 256, chipTier: .ultra, chipGeneration: 5)
        #expect(m5Guidance256.contains("Inkling 2 Small") && m5Guidance256.contains("Qwen 3.8 Flash Next 4M"))
        #expect(LocalModelCatalog.records(for: .specialist, memoryGiB: 64, chipTier: .max).contains(where: { $0.id == "kolibri-1.1" }))
    }
}
