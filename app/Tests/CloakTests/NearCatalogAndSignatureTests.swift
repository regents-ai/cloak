import CloakChat
import CryptoKit
import Foundation
import Testing

struct NearCatalogAndSignatureTests {
    @Test func parseConfidentialTEEModelsStrictlyFiltersNearAIOwnedReadyChatModels() throws {
        let catalogJSON = Data(#"""
        {
          "object": "list",
          "data": [
            {
              "id": "anthropic/claude-fable-5",
              "owned_by": "anthropic",
              "name": "Claude Fable 5",
              "is_ready": true,
              "context_length": 1000000,
              "input_modalities": ["text", "image"],
              "output_modalities": ["text"],
              "supported_features": ["tools", "reasoning"]
            },
            {
              "id": "openai/gpt-5.4",
              "owned_by": "openai",
              "name": "GPT 5.4",
              "is_ready": true,
              "input_modalities": ["text"],
              "output_modalities": ["text"]
            },
            {
              "id": "black-forest-labs/FLUX.2-klein-4B",
              "owned_by": "nearai",
              "name": "FLUX.2-klein-4B",
              "input_modalities": ["text"],
              "output_modalities": ["image"]
            },
            {
              "id": "openai/privacy-filter",
              "owned_by": "nearai",
              "name": "Privacy Filter",
              "input_modalities": ["text"],
              "output_modalities": ["text"]
            },
            {
              "id": "openai/whisper-large-v3",
              "owned_by": "nearai",
              "name": "Whisper Large v3",
              "input_modalities": ["audio"],
              "output_modalities": ["text"]
            },
            {
              "id": "Qwen/Qwen3-Embedding-0.6B",
              "owned_by": "nearai",
              "input_modalities": ["text"],
              "output_modalities": ["embedding"]
            },
            {
              "id": "Qwen/Qwen3-Reranker-0.6B",
              "owned_by": "nearai",
              "input_modalities": ["text"],
              "output_modalities": ["text"]
            },
            {
              "id": "Qwen/Qwen3-Offline-Model",
              "owned_by": "nearai",
              "is_ready": false,
              "input_modalities": ["text"],
              "output_modalities": ["text"]
            },
            {
              "id": "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated",
              "owned_by": "nearai",
              "name": "DeepSeek V4.1 Flash 1017 Abliterated",
              "context_length": 1048576,
              "pricing": {"input": 0.30, "output": 1.20},
              "input_modalities": ["text", "image"],
              "output_modalities": ["text"],
              "supported_features": ["tools", "reasoning"]
            },
            {
              "id": "z-ai/glm-5.3-flash",
              "owned_by": "nearai",
              "name": "GLM 5.3 Flash",
              "is_ready": true,
              "context_length": 1048576,
              "pricing": {"input": 0.08, "output": 0.50},
              "input_modalities": ["text", "image"],
              "output_modalities": ["text"],
              "supported_features": ["tools", "reasoning"]
            },
            {
              "id": "Qwen/Qwen3.8-27B",
              "owned_by": "nearai",
              "name": "Qwen 3.8 27B",
              "is_ready": true,
              "context_length": 262144,
              "pricing": {"input": 0.04, "output": 1.35},
              "input_modalities": ["text", "image"],
              "output_modalities": ["text"],
              "supported_features": ["tools", "reasoning"]
            }
          ]
        }
        """#.utf8)

        let parsed = NearModel.parseConfidentialTEEModels(from: catalogJSON)
        #expect(parsed.map(\.id) == [
            "Qwen/Qwen3.8-27B",
            "z-ai/glm-5.3-flash",
            "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated",
        ])

        let qwen = try #require(parsed.first)
        #expect(qwen.name == "Qwen 3.8 27B")
        #expect(qwen.contextLabel == "256K ctx")
        #expect(qwen.pricingLabel == "$0.04 / $1.35 per 1M")
        #expect(qwen.supportsImages == true)
        #expect(qwen.supportsTools == true)
        #expect(qwen.supportsReasoning == true)
        #expect(qwen.isRedTeam == false)

        let glm = parsed[1]
        #expect(glm.contextLabel == "1M ctx")
        #expect(glm.isRedTeam == false)

        let red = parsed[2]
        #expect(red.isRedTeam == true)
        #expect(red.name.contains("Red"))

        // Verify OpenAI /v1/models JSON projection includes pricing metadata.
        let openAI = try NearModel.openAIModelsJSON(for: parsed)
        let decoded = try #require(JSONSerialization.jsonObject(with: openAI) as? [String: Any])
        let data = try #require(decoded["data"] as? [[String: Any]])
        #expect(data.count == 3)
        #expect(data[0]["id"] as? String == "Qwen/Qwen3.8-27B")
        let pricing = try #require(data[0]["pricing"] as? [String: Any])
        #expect(pricing["input"] as? Double == 0.04)
        #expect(pricing["output"] as? Double == 1.35)
    }

    @Test func sanitizedChatPayloadPreservesAllowedNearModelAndMapsForeignModels() throws {
        let deepseekBody = Data(#"""
        {
          "model": "deepseek-ai/DeepSeek-V4.1-Flash-1017",
          "messages": [{"role": "user", "content": "Hello"}]
        }
        """#.utf8)
        let cleanDeepseek = try Near.sanitizedChatPayload(from: deepseekBody, defaultModel: "Qwen/Qwen3.8-27B")
        #expect(cleanDeepseek["model"] as? String == "deepseek-ai/DeepSeek-V4.1-Flash-1017")

        let foreignBody = Data(#"""
        {
          "model": "anthropic/claude-fable-5",
          "messages": [{"role": "user", "content": "Hello"}]
        }
        """#.utf8)
        let cleanFallback = try Near.sanitizedChatPayload(from: foreignBody, defaultModel: "z-ai/glm-5.3-flash")
        #expect(cleanFallback["model"] as? String == "z-ai/glm-5.3-flash")
    }

    @Test func nearHelperRoundTripsModelsAndProviderTeeSignatureOutcome() async throws {
        let folder = URL(filePath: "/tmp").appending(path: "cloak-near-sig-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: folder) }
        let keptAsk = folder.appending(path: "ask-line")
        let helper = folder.appending(path: "cloak-near")

        let modelsAnswer = #"""
            {"answer":"models","sent":false,"models":{"object":"list","data":[{"id":"z-ai/glm-5.3-flash","owned_by":"nearai","name":"GLM 5.3 Flash","is_ready":true,"context_length":1048576,"pricing":{"input":0.08,"output":0.5},"input_modalities":["text","image"],"output_modalities":["text"],"supported_features":["tools","reasoning"]},{"id":"anthropic/claude-fable-5","owned_by":"anthropic","is_ready":true,"input_modalities":["text"],"output_modalities":["text"]}]}}
            """#
        let askAnswer = #"""
            {"answer":"replied","sent":true,"proof":{"passed_at":1795125440,"model_servers":2,"gpus":8,"model_key":"aa","gateway_tls_key_sha256":"bb"},"signature":{"status":"verified","kind":"provider_tee","chat_id":"chatcmpl-999","signing_algo":"ed25519","signing_address":"abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789","request_hash":"1111111111111111111111111111111111111111111111111111111111111111","response_hash":"2222222222222222222222222222222222222222222222222222222222222222"},"reply":{"id":"chatcmpl-999","choices":[{"index":0,"message":{"role":"assistant","content":"verified reply"},"finish_reason":"stop"}]}}
            """#

        let script = """
            #!/bin/sh
            while IFS= read -r line; do
                case "$line" in
                    *'"request":"models"'*)
                        printf '%s\\n' '\(modelsAnswer)'
                        ;;
                    *)
                        printf '%s\\n' "$line" > '\(keptAsk.path)'
                        printf '%s\\n' '\(askAnswer)'
                        ;;
                esac
            done
            """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let sha256 = SHA256.hash(data: try Data(contentsOf: helper)).map { String(format: "%02x", $0) }.joined()
        let near = Near(helper: helper, sha256: sha256)
        defer { near.stop() }

        let models = try await near.models(route: .direct)
        #expect(models.map(\.id) == ["z-ai/glm-5.3-flash"])

        let turn = Turn(original: "verify me", reworded: nil)
        let answered = try await near.ask(
            model: "z-ai/glm-5.3-flash",
            route: .direct,
            proofAge: .tenMinutes,
            key: { "sk-test" },
            turn: turn.id,
            in: Conversation(turns: [turn]),
            requireSignature: true
        )
        #expect(answered.text == "verified reply")
        let sig = try #require(answered.signature)
        #expect(sig.status == .verified)
        #expect(sig.kind == .providerTee)
        #expect(sig.isVerified == true)
        #expect(sig.badgeLabel == "Model TEE signed")
        #expect(sig.chatId == "chatcmpl-999")
        #expect(sig.signingAlgo == "ed25519")
        #expect(sig.requestHash == String(repeating: "1", count: 64))
        #expect(sig.responseHash == String(repeating: "2", count: 64))

        let sentLine = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: keptAsk)) as? [String: Any])
        #expect(sentLine["model"] as? String == "z-ai/glm-5.3-flash")
        #expect(sentLine["require_signature"] as? Bool == true)
    }

    @Test func signatureBadgesAndConversationPersistenceRoundTripCleanly() throws {
        let gwSig = NearResponseSignature(
            status: .verified,
            kind: .gateway,
            chatId: "chatcmpl-gw",
            signingAlgo: "ed25519",
            signingAddress: "aa",
            requestHash: "bb",
            responseHash: "cc"
        )
        #expect(gwSig.badgeLabel == "Gateway signed")
        #expect(gwSig.isVerified == true)

        let unavail = NearResponseSignature(
            status: .unavailable,
            chatId: "chatcmpl-404",
            detail: "signature not found (HTTP 404)"
        )
        #expect(unavail.badgeLabel == "Signature unavailable")
        #expect(unavail.isVerified == false)

        var conv = Conversation(turns: [
            Turn(original: "hi", reworded: nil, answer: "hello", nearSignature: gwSig)
        ])
        conv.near = true
        conv.nearModel = "z-ai/glm-5.3-flash"

        let encoded = try JSONEncoder().encode(conv)
        let decoded = try JSONDecoder().decode(Conversation.self, from: encoded)
        #expect(decoded.nearModel == "z-ai/glm-5.3-flash")
        #expect(decoded.turns.first?.nearSignature == gwSig)

        // Trace exporter records the conversation's pinned NEAR model ID.
        let traceBytes = try NearTraceExporter.encode(decoded)
        let records = try #require(JSONSerialization.jsonObject(with: traceBytes) as? [[String: String]])
        #expect(records.first?["model"] == "z-ai/glm-5.3-flash")
    }

    @Test func nearAskPreservesBlockedSignatureFailuresFromHelperStopReplyWireFormat() async throws {
        // Exact wire strings produced by `guest/near/src/chat.rs` (`impl fmt::Display for Stop`,
        // `Stop::Reply`) and serialized by `guest/near/src/helper.rs` (`stopped`).
        let cases: [(wireText: String, expected: NearStop.SignatureFailure?)] = [
            (
                "the reply was refused: response signature failed verification: ed25519 signature did not verify",
                .invalid
            ),
            (
                "the reply was refused: required response signature unavailable: signature endpoint returned HTTP 404",
                .requiredButUnavailable
            ),
            (
                "the reply was refused: the v4 response envelope could not be authenticated",
                nil
            ),
        ]

        for entry in cases {
            let folder = URL(filePath: "/tmp").appending(path: "cloak-near-sigblock-\(UUID().uuidString.prefix(8))")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
            defer { try? FileManager.default.removeItem(at: folder) }

            let helper = folder.appending(path: "cloak-near")
            let stoppedJSON = """
                {"answer":"stopped","sent":true,"stop":"reply","text":"\(entry.wireText)"}
                """
            let script = """
                #!/bin/sh
                IFS= read -r _line
                printf '%s\\n' '\(stoppedJSON)'
                """
            try Data(script.utf8).write(to: helper)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
            let sha256 = SHA256.hash(data: try Data(contentsOf: helper)).map { String(format: "%02x", $0) }.joined()
            let near = Near(helper: helper, sha256: sha256)
            defer { near.stop() }

            let turn = Turn(original: "check signature block", reworded: nil)
            do {
                _ = try await near.ask(
                    model: "z-ai/glm-5.3-flash",
                    route: .direct,
                    proofAge: .tenMinutes,
                    key: { "sk-test" },
                    turn: turn.id,
                    in: Conversation(turns: [turn]),
                    requireSignature: true
                )
                Issue.record("Expected Near.ask to throw NearStop for wire text: \(entry.wireText)")
            } catch let stop as NearStop {
                #expect(stop.kind == .reply)
                #expect(stop.sent == true)
                #expect(stop.text == entry.wireText)
                #expect(stop.signatureFailure == entry.expected)
            }
        }

        // Non-.reply stop kinds must never classify as a reply signature failure.
        let nonReply = NearStop(
            kind: .send,
            sent: true,
            text: "the reply was refused: response signature failed verification: forged"
        )
        #expect(nonReply.signatureFailure == nil)
    }
}
