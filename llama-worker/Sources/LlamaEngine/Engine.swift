import CLlama
import CryptoKit
import Foundation
import RewriterKit

/// Loaded GGUF model + pinned chat template (`cloak_llama.h`); serialized requests with thread-safe `cancel`.
public final class Engine: @unchecked Sendable {
    public struct Rewrite: Sendable {
        public enum Finish: Sendable { case stop, length, cancelled, tooLong, thinkingExhausted, failed(step: String, code: Int32) }
        public let finish: Finish
        public let text: String
        public let reasoning: String?
        public let toolCalls: [Conversation.ToolCallWire]
        public let promptTokens: Int
        public let generatedTokens: Int
        public let contextTokens: UInt32
        public let promptSeconds: Double
        public let generateSeconds: Double
        public let metalAllocatedBytes: UInt64
    }
    public enum Ask: Sendable { case rewrite, details }

    private let engine: OpaquePointer
    private let grammar: String?
    private let detailsGrammar = String(decoding: Data(PackageResources.details_reply_gbnf), as: UTF8.self)
    private let queue = DispatchQueue(label: "sh.regents.cloak.rewriter-llama")

    public static func ggufFiles(in pin: ModelPin) throws -> (weights: String, mmproj: String?) {
        let ggufs = pin.files.map(\.path).filter { $0.hasSuffix(".gguf") }.sorted()
        let mmprojs = ggufs.filter { URL(filePath: $0).lastPathComponent.lowercased().hasPrefix("mmproj") }
        let weights = ggufs.filter { !URL(filePath: $0).lastPathComponent.lowercased().hasPrefix("mmproj") }
        guard !weights.isEmpty else { throw WorkerError("\(pin.name) pins no GGUF files") }
        guard mmprojs.count <= 1 else { throw WorkerError("\(pin.name) pins multiple mmproj files") }
        return (weights[0], mmprojs.first)
    }

    public init(pin: ModelPin, directory: URL, lora: URL? = nil) throws {
        if let pinned = pin.grammar {
            let built = Data(PackageResources.rewrite_reply_gbnf)
            let digest = SHA256.hash(data: built).map { String(format: "%02x", $0) }.joined()
            guard pinned.file == "rewrite-reply.gbnf", pinned.sha256 == digest else {
                throw WorkerError("\(pin.name) pins a grammar this worker was not built with")
            }
            grammar = String(decoding: built, as: UTF8.self)
        } else { grammar = nil }
        let files = try Self.ggufFiles(in: pin)
        let template = try String(contentsOf: directory.appending(path: "chat_template.jinja"), encoding: .utf8)
        let settings = pin.chatTemplateContext.sorted { $0.key < $1.key }
        let names = settings.map { strdup($0.key) }, values = settings.map { strdup($0.value.json) }
        defer { (names + values).forEach { free($0) } }
        var error = [CChar](repeating: 0, count: 1024)
        guard let loaded = cloak_engine_load(
            directory.appending(path: files.weights).path, template, lora?.path,
            files.mmproj.map { directory.appending(path: $0).path },
            names.map { UnsafePointer($0) }, values.map { UnsafePointer($0) }, settings.count, &error, error.count)
        else { throw WorkerError(String(decoding: error.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)) }
        if lora != nil { cloak_engine_set_lora_scale(loaded, pin.unfilteredLoraScale) }
        engine = loaded
    }

    public func close() { cloak_engine_free(engine) }
    public var weightsBytes: UInt64 { cloak_engine_weights_bytes(engine) }
    public var supportsVision: Bool { cloak_engine_has_vision(engine) }
    public static var metalAllocatedBytes: UInt64 { cloak_metal_allocated_bytes() }
    public func arm() { cloak_engine_arm(engine) }
    public func cancel() { cloak_engine_cancel(engine) }

    public func grammar(for request: ChatRequest) -> (ask: Ask, grammar: String)? {
        guard let grammar else { return nil }
        let user = Data(request.user.utf8)
        if let msg = try? JSONDecoder().decode([String: [String]].self, from: user), msg.count == 1, let texts = msg["texts"], !texts.isEmpty {
            return (.rewrite, grammar + "texts ::= item" + String(repeating: " \",\" item", count: texts.count - 1) + "\n")
        }
        if let msg = try? JSONDecoder().decode([String: String].self, from: user), msg.count == 1, msg["draft"] != nil {
            return (.details, detailsGrammar)
        }
        return nil
    }

    public func rewrite(_ request: ChatRequest, grammar: String) async -> Rewrite {
        await run { cloak_engine_rewrite(self.engine, request.system, request.user, Int32(request.maxTokens), grammar) }
    }

    private final class PartialBox: @unchecked Sendable {
        let handler: @Sendable (String) -> Void
        init(_ handler: @escaping @Sendable (String) -> Void) { self.handler = handler }
    }

    public func answer(
        _ conversation: Conversation, decodedImages: [[Data]]? = nil,
        maxAnswerTokens: Int32, maxThinkingTokens: Int32, maxContext: UInt32,
        onPartial: (@Sendable (String) -> Void)? = nil
    ) async -> Rewrite {
        await run {
            let roles = conversation.messages.map { strdup($0.role) }
            let contents = conversation.messages.map { strdup($0.content) }
            let reasonings: [UnsafeMutablePointer<CChar>?] = conversation.messages.map {
                $0.reasoningContent.flatMap { strdup($0) }
            }
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.withoutEscapingSlashes]
            let toolCallsJSONs: [UnsafeMutablePointer<CChar>?] = conversation.messages.map { msg in
                guard let calls = msg.toolCalls, !calls.isEmpty,
                      let encoded = try? encoder.encode(calls),
                      let text = String(data: encoded, encoding: .utf8) else { return nil }
                return strdup(text)
            }
            let toolCallIDs: [UnsafeMutablePointer<CChar>?] = conversation.messages.map {
                $0.toolCallId.flatMap { strdup($0) }
            }
            let effort = conversation.reasoningEffort.flatMap { strdup($0) }
            let toolsJSON = conversation.toolsJSON.flatMap { strdup($0) }
            defer {
                (roles + contents + reasonings + toolCallsJSONs + toolCallIDs).forEach { free($0) }
                free(effort)
                free(toolsJSON)
            }

            let perMsg = decodedImages ?? Array(repeating: [], count: conversation.messages.count)
            let imageCounts = perMsg.map(\.count), totalImages = imageCounts.reduce(0, +)
            let totalBytes = perMsg.reduce(0) { $0 + $1.reduce(0) { $0 + $1.count } }
            let flat = totalBytes > 0 ? UnsafeMutablePointer<UInt8>.allocate(capacity: totalBytes) : nil
            defer { flat?.deallocate() }
            var imageBuffers: [cloak_image_buffer] = []; imageBuffers.reserveCapacity(totalImages)
            if let flat {
                var offset = 0
                for list in perMsg { for d in list {
                    d.copyBytes(to: flat.advanced(by: offset), count: d.count)
                    imageBuffers.append(cloak_image_buffer(data: UnsafePointer(flat.advanced(by: offset)), length: d.count))
                    offset += d.count
                }}
            }
            let box = onPartial.map(PartialBox.init)
            let callback: cloak_partial_callback? = box == nil ? nil : { text, length, ctx in
                guard let text, let ctx else { return }
                Unmanaged<PartialBox>.fromOpaque(ctx).takeUnretainedValue()
                    .handler(String(decoding: UnsafeRawBufferPointer(start: text, count: length), as: UTF8.self))
            }
            return withExtendedLifetime(box) {
                imageCounts.withUnsafeBufferPointer { countsPtr in
                    imageBuffers.withUnsafeBufferPointer { imagesPtr in
                        cloak_engine_answer(
                            self.engine,
                            roles.map { UnsafePointer($0) },
                            contents.map { UnsafePointer($0) },
                            reasonings.map { $0.map { UnsafePointer<CChar>($0) } },
                            toolCallsJSONs.map { $0.map { UnsafePointer<CChar>($0) } },
                            toolCallIDs.map { $0.map { UnsafePointer<CChar>($0) } },
                            countsPtr.baseAddress,
                            imagesPtr.baseAddress,
                            totalImages,
                            roles.count,
                            effort.map { UnsafePointer($0) },
                            toolsJSON.map { UnsafePointer($0) },
                            maxAnswerTokens,
                            maxThinkingTokens,
                            maxContext,
                            callback,
                            box.map { Unmanaged.passUnretained($0).toOpaque() }
                        )
                    }
                }
            }
        }
    }

    private func run(_ compute: @escaping @Sendable () -> cloak_result) async -> Rewrite {
        await withCheckedContinuation { cont in
            queue.async {
                var r = compute(); defer { cloak_result_free(&r) }
                let finish: Rewrite.Finish = switch r.finish {
                case CLOAK_FINISH_STOP: .stop
                case CLOAK_FINISH_LENGTH: .length
                case CLOAK_FINISH_CANCELLED: .cancelled
                case CLOAK_FINISH_TOO_LONG: .tooLong
                case CLOAK_FINISH_THINKING_EXHAUSTED: .thinkingExhausted
                default: .failed(step: String(cString: r.failed_step), code: r.failed_code)
                }
                let text = r.text.map {
                    String(decoding: UnsafeRawBufferPointer(start: $0, count: r.text_length), as: UTF8.self)
                } ?? ""
                let reasoning = r.reasoning.flatMap {
                    r.reasoning_length > 0
                        ? String(decoding: UnsafeRawBufferPointer(start: $0, count: r.reasoning_length), as: UTF8.self)
                        : nil
                }
                let toolCalls: [Conversation.ToolCallWire] = r.tool_calls_json.flatMap { ptr in
                    guard r.tool_calls_json_length > 0 else { return nil }
                    let data = Data(bytes: ptr, count: r.tool_calls_json_length)
                    return try? JSONDecoder().decode([Conversation.ToolCallWire].self, from: data)
                } ?? []
                cont.resume(returning: Rewrite(
                    finish: finish,
                    text: text,
                    reasoning: reasoning,
                    toolCalls: toolCalls,
                    promptTokens: Int(r.prompt_tokens),
                    generatedTokens: Int(r.generated_tokens),
                    contextTokens: r.context_tokens,
                    promptSeconds: r.prompt_seconds,
                    generateSeconds: r.generate_seconds,
                    metalAllocatedBytes: r.metal_allocated_bytes
                ))
            }
        }
    }
}
