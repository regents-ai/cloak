import Foundation
import NanoWorkerCore
import RewriterKit
import Testing

@Suite("NanoWorkerCore — Inkling Template, Parser & KV Prefix Planner")
struct NanoWorkerTests {
    @Test func templateRendersEffortToolsImagesAndToolResults() throws {
        let tools = """
        [{"type":"function","function":{"name":"read_file","description":"Read a file","parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}}}]
        """
        let pngB64 = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]).base64EncodedString()
        let messages: [Conversation.Message] = [
            .init(role: "system", content: "You are concise."),
            .init(role: "user", content: "Inspect this screenshot and read Cargo.toml", images: [pngB64]),
            .init(
                role: "assistant",
                content: "",
                reasoningContent: "Let me read Cargo.toml first.",
                toolCalls: [.init(id: "call_0", function: .init(name: "read_file", arguments: "{\"path\":\"Cargo.toml\"}"))]
            ),
            .init(role: "tool", content: "version = \"0.5.2\"", toolCallId: "call_0"),
        ]
        let rendered = InklingTemplate.render(messages: messages, reasoningEffort: "low", toolsJSON: tools)
        #expect(rendered.declaredToolNames == ["read_file"])
        #expect(rendered.imageDataURIs == ["data:image/png;base64,\(pngB64)"])
        #expect(rendered.prompt.contains("<|message_system|>tool_declare<|content_xml|>"))
        #expect(rendered.prompt.contains("<|message_system|><|content_text|>Thinking effort level: 0.2<|end_message|>"))
        #expect(rendered.prompt.contains("<|message_user|><|content_image|><|unused_200054|><|end_message|>"))
        #expect(rendered.prompt.contains("<|message_model|>read_file<|content_invoke_tool_json|>{\"name\":\"read_file\",\"args\":{\"path\":\"Cargo.toml\"}}<|end_message|>"))
        #expect(rendered.prompt.contains("<|content_model_end_sampling|>"))
        #expect(rendered.prompt.contains("<|message_tool|>read_file<|content_text|>version = \"0.5.2\"<|end_message|>"))
        #expect(!rendered.prompt.hasSuffix("<|message_model|>"))
    }

    @Test func parserExtractsThinkingVisibleTextAndValidatedToolCalls() throws {
        let raw = "<|message_model|><|content_thinking|>Need to read release.json.<|end_message|><|message_model|>read_file<|content_invoke_tool_json|>{\"name\":\"read_file\",\"args\":{\"path\":\"app/release.json\"}}<|end_message|><|content_model_end_sampling|>"
        let parsed = InklingParser.parse(specialText: raw, declaredTools: ["read_file"], stoppedByEOS: true)
        #expect(parsed.reasoning == "Need to read release.json.")
        #expect(parsed.text.isEmpty)
        #expect(parsed.finishReason == "tool_calls")
        #expect(parsed.toolCalls.count == 1)
        #expect(parsed.toolCalls[0].function.name == "read_file")
        #expect(parsed.toolCalls[0].function.arguments == "{\"path\":\"app/release.json\"}")
        let parsed2 = InklingParser.parse(specialText: raw, declaredTools: ["read_file"], stoppedByEOS: true)
        #expect(parsed.toolCalls[0].id != parsed2.toolCalls[0].id)
        let multi: [Conversation.Message] = [
            .init(role: "user", content: "hi"),
            .init(role: "assistant", content: "", toolCalls: [.init(id: "call_0", function: .init(name: "read_file", arguments: "{}"))]),
            .init(role: "tool", content: "r1", toolCallId: "call_0"),
            .init(role: "assistant", content: "", toolCalls: [.init(id: "call_0", function: .init(name: "write_file", arguments: "{}"))]),
            .init(role: "tool", content: "r2", toolCallId: "call_0"),
        ]
        let renderedMulti = InklingTemplate.render(messages: multi, reasoningEffort: "low", toolsJSON: nil).prompt
        #expect(renderedMulti.contains("<|message_tool|>read_file<|content_text|>r1<|end_message|>"))
        #expect(renderedMulti.contains("<|message_tool|>write_file<|content_text|>r2<|end_message|>"))
        let conv = try JSONDecoder().decode(Conversation.self, from: Data(#"{"messages":[{"role":"user","content":"stop"}]}"#.utf8))
        let bridge = NanoSessionBridge(nanoBinary: URL(filePath: "/nonexistent/nano"), modelDirectory: URL(filePath: "/tmp"), draftDirectory: nil, knobsFile: URL(filePath: "/tmp/k.json"), maxContext: 4096)
        let turn = bridge.beginTurn(); bridge.cancelCurrent()
        do { _ = try bridge.complete(conversation: conv, turn: turn); Issue.record("Expected cancelled") }
        catch let err as NanoSessionBridge.BridgeError { guard case .cancelled = err else { Issue.record("Expected .cancelled, got \(err)"); return } }
        catch { Issue.record("Unexpected error \(error)") }
    }

    @Test func parserRejectsUndeclaredOrTruncatedToolCallsFailClosed() {
        let undeclared = "<|message_model|>rm_rf<|content_invoke_tool_json|>{\"name\":\"rm_rf\",\"args\":{\"path\":\"/\"}}<|end_message|><|content_model_end_sampling|>"
        let p1 = InklingParser.parse(specialText: undeclared, declaredTools: ["read_file"], stoppedByEOS: true)
        #expect(p1.toolCalls.isEmpty)
        #expect(p1.finishReason == "stop")

        let truncated = "<|message_model|>read_file<|content_invoke_tool_json|>{\"name\":\"read_file\",\"args\":{\"path\":\"a\"}}<|end_message|>"
        let p2 = InklingParser.parse(specialText: truncated, declaredTools: ["read_file"], stoppedByEOS: false)
        #expect(p2.toolCalls.isEmpty)
        #expect(p2.finishReason == "length")
    }

    @Test func kvPrefixPlannerReusesExactSuffixAndResetsOnDivergence() {
        let cached: [UInt32] = [10, 20, 30, 40]
        let nextSamePrefix: [UInt32] = [10, 20, 30, 40, 50, 60]
        let p1 = NanoSessionBridge.planSuffix(
            promptTokens: nextSamePrefix, imageDataURIs: [],
            cachedTokens: cached, cachedImageURIs: []
        )
        #expect(p1.reset == false)
        #expect(p1.tokensToSend == [50, 60])
        #expect(p1.reusedPrefix == 4)

        let diverged: [UInt32] = [10, 99, 30, 40, 50]
        let p2 = NanoSessionBridge.planSuffix(
            promptTokens: diverged, imageDataURIs: [],
            cachedTokens: cached, cachedImageURIs: []
        )
        #expect(p2.reset == true)
        #expect(p2.tokensToSend == diverged)
        #expect(p2.reusedPrefix == 0)

        // New image forces clean reset so vision encoder runs
        let p3 = NanoSessionBridge.planSuffix(
            promptTokens: nextSamePrefix, imageDataURIs: ["data:image/jpeg;base64,AAA"],
            cachedTokens: cached, cachedImageURIs: []
        )
        #expect(p3.reset == true)
        #expect(p3.imagesToSend == ["data:image/jpeg;base64,AAA"])
    }

    @Test func modelPinLoadsInklingMiniNanoAndSafePresetCapsMemory() throws {
        let pin = try ModelPin.load(name: "inkling-mini-nano")
        #expect(pin.engine == .nano)
        #expect(pin.files.count == 11)
        #expect(pin.answers?.contextTokens == 19_456)
        #expect(pin.files.contains(where: { $0.path == "dflash2/model.safetensors" }))
        #expect(pin.files.contains(where: { $0.path == "model-00001-of-00001.safetensors" }))

        let presetURL = URL(filePath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appending(path: "presets/inkling-safe.json")
        let data = try Data(contentsOf: presetURL)
        let obj = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let batch = try #require(obj["batch"] as? Int)
        let expertTileRows = try #require(obj["expert_tile_rows"] as? Int)
        let d2Gate = try #require(obj["d2_gate"] as? Bool)
        let tailTrim = try #require(obj["tail_trim"] as? Int)
        #expect(batch <= 256)
        #expect(expertTileRows <= 256)
        #expect(d2Gate == false)
        #expect(tailTrim <= 128)
    }

    @Test func modelPinLoadsQwen38FlashNextJangTiers() throws {
        let jang2l = try ModelPin.load(name: "qwen38-flash-next-jang2l")
        #expect(jang2l.engine == .vmlx)
        #expect(jang2l.files.count == 32)
        #expect(jang2l.answers?.contextTokens == 32_768)
        #expect(jang2l.files.contains(where: { $0.path == "mtp_draft/vmlx_mtp_proposal_head.safetensors" }))
        #expect(jang2l.files.contains(where: { $0.path == "preprocessor_config.json" }))

        let jang4m = try ModelPin.load(name: "qwen38-flash-next-jang4m")
        #expect(jang4m.engine == .vmlx)
        #expect(jang4m.files.count == 39)
        #expect(jang4m.answers?.contextTokens == 32_768)
        #expect(jang4m.files.contains(where: { $0.path == "mtp_draft/vmlx_mtp_proposal_head.safetensors" }))
        #expect(jang4m.files.contains(where: { $0.path == "preprocessor_config.json" }))
    }

    private static func makeStubBinary(_ script: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "nano-audit-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let bin = dir.appending(path: "nano-stub.sh")
        try Data(script.utf8).write(to: bin)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: bin.path)
        return bin
    }

    @Test func helperWithLargeStderrDoesNotDeadlockPipe() throws {
        let bin = try Self.makeStubBinary("""
        #!/bin/sh
        if [ "$1" = "tokenize" ]; then
          dd if=/dev/zero bs=1024 count=192 2>/dev/null | tr '\\0' 'e' >&2
          printf '[11,22,33]'
          exit 0
        fi
        exit 1
        """)
        defer { try? FileManager.default.removeItem(at: bin.deletingLastPathComponent()) }
        let bridge = NanoSessionBridge(nanoBinary: bin, modelDirectory: bin.deletingLastPathComponent(), draftDirectory: nil, knobsFile: bin, maxContext: 4096)
        #expect(try bridge.tokenize("hello") == [11, 22, 33])
    }

    @Test func concurrentCancelDuringSessionReadDoesNotRaceOrHang() throws {
        let bin = try Self.makeStubBinary("""
        #!/bin/sh
        case "$1" in
          tokenize) printf '[1,2,3]' ;;
          detokenize) printf 'ok' ;;
          session) while IFS= read -r _line; do sleep 5; done ;;
        esac
        """)
        defer { try? FileManager.default.removeItem(at: bin.deletingLastPathComponent()) }
        let conv = try JSONDecoder().decode(Conversation.self, from: Data(#"{"messages":[{"role":"user","content":"race"}]}"#.utf8))
        let bridge = NanoSessionBridge(nanoBinary: bin, modelDirectory: bin.deletingLastPathComponent(), draftDirectory: nil, knobsFile: bin, maxContext: 4096)
        defer { bridge.shutdown() }
        for _ in 0..<5 {
            let turn = bridge.beginTurn(), done = DispatchSemaphore(value: 0)
            let box = NSLock(); nonisolated(unsafe) var caught: Error?
            DispatchQueue.global().async {
                do { _ = try bridge.complete(conversation: conv, turn: turn) } catch { box.withLock { caught = error } }
                done.signal()
            }
            usleep(30_000)
            bridge.cancelCurrent()
            #expect(done.wait(timeout: .now() + 5) == .success)
            let err = box.withLock { caught }
            if case NanoSessionBridge.BridgeError.cancelled? = err {} else { Issue.record("Expected .cancelled, got \(String(describing: err))") }
        }
    }

    @Test func dflash2PresetsAndSessionArgumentsSupportQwen4AndMuseGlimmer15() throws {
        let presetsDir = URL(filePath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appending(path: "presets")
        for (modelName, expectedFamily, expectedPreset, expectedMaxDraft) in [
            ("qwen4-35b-a3b-ud-q3", NanoModelFamily.qwen4_35b, "qwen4-35b-dflash2.json", 4),
            ("muse-glimmer-1.5-30b-ud-q4-k-xl", NanoModelFamily.museGlimmer15, "muse-glimmer-1.5-dflash2.json", 7),
            ("inkling-mini-nano", NanoModelFamily.inkling2Mini, "inkling-safe.json", 7),
        ] {
            let tmpModelDir = FileManager.default.temporaryDirectory
                .appending(path: "nano-dflash2-\(UUID().uuidString)")
            let draftDir = tmpModelDir.appending(path: "dflash2")
            try FileManager.default.createDirectory(at: draftDir, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: tmpModelDir) }
            try Data("{}".utf8).write(to: draftDir.appending(path: "config.json"))
            try Data("stub".utf8).write(to: draftDir.appending(path: "model.safetensors"))

            let resolved = NanoDFlash2Preset.resolve(
                modelName: modelName,
                modelDirectory: tmpModelDir,
                workerDirectory: presetsDir
            )
            #expect(resolved.family == expectedFamily)
            #expect(resolved.presetURL.lastPathComponent == expectedPreset)
            #expect(resolved.draftPath?.path == draftDir.path)
            #expect(resolved.maxDraftTokens == expectedMaxDraft)

            let presetObj = try #require(
                JSONSerialization.jsonObject(with: Data(contentsOf: resolved.presetURL)) as? [String: Any]
            )
            #expect((presetObj["batch"] as? Int ?? 999) <= 256)
            #expect((presetObj["d2_gate"] as? Bool) == false)
            #expect((presetObj["dflash_dcut"] as? Bool) == true)

            let args = NanoSessionBridge.sessionArguments(
                modelDirectory: tmpModelDir,
                maxContext: 32_768,
                knobsFile: resolved.presetURL,
                draftDirectory: resolved.draftPath,
                maxDraftTokens: resolved.maxDraftTokens
            )
            #expect(args.contains("--draft"))
            #expect(args.contains("dflash_max_draft_tokens=\(expectedMaxDraft)"))
        }
    }
}
