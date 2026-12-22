import Foundation
import Majorana1Metal
import MLX
import MLXHuggingFace
import MLXLLM
import MLXLMCommon
import MLXVLM
import RewriterKit
import VMLXTokenizers
import os

// cloak-worker-vmlx --name <model> --dir <model directory>
//
// Sandboxed pure-Swift vMLX worker (osaurus-ai/vmlx-swift, MIT) + Majorana1Metal
// (`inkling_packed_v1`, 1.716 bpw trellis runtime) for fast Local Chat models.
// Speaks the exact same RewriterKit.Frames stdin / stdout protocol as cloak-rewriter-llama.

@main
struct CloakVmlxWorkerMain {
    /// Exit status for model files this worker cannot open; the supervisor reports it as `model_unreadable`.
    private static let modelUnreadable: Int32 = 4

    static func main() async {
        let opts = WorkerBootstrap.initialize(
            usage: "usage: cloak-worker-vmlx --name <model> --dir <model directory>",
            validatePin: { pin in
                (pin.engine == .vmlx && pin.answers != nil) ? nil : "\(pin.name) is not a vMLX answer model"
            }
        )
        let (name, directory, pin) = (opts.name, opts.directory, opts.pin)

        // Keep MLX buffer cache and RAM-only paged KV pool tight across all RAM tiers
        // so active Local Chat stays lean and never crowds out macOS memory headroom.
        let physRAM = ProcessInfo.processInfo.physicalMemory
        let ramTier = physRAM < (12 << 30) ? 64 : (physRAM < (24 << 30) ? 96 : 128)
        Memory.cacheLimit = ramTier * 1024 * 1024

        let tokenizerLoader = CloakTokenizerLoader(inner: #huggingFaceTokenizerLoader())

        // Fast-path: SyzygyResearch/Majorana-1 (`inkling_packed_v1` 1.716 bpw trellis bundle)
        if MajoranaWorker.isPackedBundle(at: directory) {
            let memMode: MajoranaMemoryMode = physRAM < (12 << 30) ? .flashSplitOuter : .allInRAM
            do {
                let tokenizer = try await tokenizerLoader.load(from: directory)
                let model = try MajoranaModel(weightsDirectory: directory, mode: .hybridQ8, memoryMode: memMode)
                let worker = MajoranaWorker(pin: pin, model: model, tokenizer: tokenizer)
                log.info(
                    "loaded majorana1 \(name, privacy: .public) in \(String(format: "%.2f", model.loadSeconds), privacy: .public)s (memoryMode=\(memMode.rawValue, privacy: .public)); active \(Memory.activeMemory) bytes, peak \(Memory.peakMemory) bytes"
                )
                await WorkerBootstrap.runLoop(
                    receive: { try worker.receive($0) },
                    finish: { await worker.finish() }
                )
                return
            } catch {
                stop("cannot load majorana1 \(name): \(error)", status: modelUnreadable)
            }
        }

        let (modelType, isVisionBundle, hasVisionProcessor): (String?, Bool, Bool) = {
            let configURL = directory.appending(path: "config.json")
            guard let data = try? Data(contentsOf: configURL),
                let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            else { return (nil, false, false) }
            let modelType = root["model_type"] as? String
            let hasVision = modelType == "qwen4_exp"
                || (modelType == "muse_glimmer" && root["vision_config"] != nil)
                || root["vision_config"] != nil
                || root["visual"] != nil
            let hasProcessor = FileManager.default.fileExists(atPath: directory.appending(path: "preprocessor_config.json").path)
                || FileManager.default.fileExists(atPath: directory.appending(path: "processor_config.json").path)
            return (modelType, hasVision, hasProcessor)
        }()
        let appliedTurboFlags = Qwen4TurboProfile.applyDefaultEnvironment(
            modelType: modelType,
            modelName: name
        )
        if !appliedTurboFlags.isEmpty {
            log.info(
                "applied Qwen4 Metal/MTP runtime optimizations: \(appliedTurboFlags.joined(separator: ", "), privacy: .public)"
            )
        }
        let requiresVLMFactory = modelType == "qwen4_exp"
        // The vision loader takes a bundle only when it builds that model type. Inkling 2 Mini
        // (`inkling2_loop`) carries a `vision_config` and a processor file, yet only the text
        // loader builds it, so it answers text and the worker refuses attached images.
        let visionModelTypes = await VLMModelFactory.shared.typeRegistry.registeredModelTypes
        let visionLoaderBuildsType = modelType.map(visionModelTypes.contains) ?? false

        let useVLM = requiresVLMFactory || (isVisionBundle && hasVisionProcessor && visionLoaderBuildsType)
        let container: ModelContainer
        let supportsImages = useVLM && hasVisionProcessor
        do {
            // Qwen3.8-Flash-Next (`qwen4_exp`) uses VLMModelFactory; vision bundles fail closed on projector load.
            container = if useVLM {
                try await VLMModelFactory.shared.loadContainer(from: directory, using: tokenizerLoader)
            } else {
                try await LLMModelFactory.shared.loadContainer(from: directory, using: tokenizerLoader)
            }
        } catch {
            stop("cannot load \(name): \(error)", status: modelUnreadable)
        }

        // Enable strictly in-memory (RAM-only, zero SSD writes) paged KV prefix caching
        // so multi-turn conversations and coding-agent loops reuse prompt prefixes ~12-15x faster
        // without ever persisting prompts or KV tensors to disk.
        let cacheConfig = CacheCoordinatorConfig(
            usePagedCache: true,
            enableDiskCache: false,
            pagedBlockSize: 64,
            maxCacheBlocks: ramTier,
            modelKey: name)
        await container.enableCachingAsync(config: cacheConfig)
        let maxBatchSize = physRAM >= (16 << 30) ? 4 : 1
        let batchEngine = await container.makeBatchEngine(maxBatchSize: maxBatchSize)

        let worker = VmlxWorker(
            pin: pin, directory: directory, container: container, batchEngine: batchEngine,
            supportsImages: supportsImages)
        log.info(
            "loaded vmlx \(name, privacy: .public); active \(Memory.activeMemory) bytes, peak \(Memory.peakMemory) bytes, draft=\(worker.draftStrategyLabel, privacy: .public), vision=\(supportsImages), pagedKV=true, maxBatch=\(maxBatchSize)"
        )
        await WorkerBootstrap.runLoop(
            receive: { try worker.receive($0) },
            finish: { await worker.finish() }
        )
    }
}

/// Bridges newer Hugging Face `tokenizer_class` names (e.g. `Qwen3_5Tokenizer` on
/// Qwen3.8-27B / DaisyRose-27B MLX bundles) to swift-transformers' `Qwen2Tokenizer`
/// via a temporary symlink shim, leaving the SHA-256-pinned model folder untouched.
private struct CloakTokenizerLoader: TokenizerLoader {
    let inner: any TokenizerLoader

    func load(from directory: URL) async throws -> any MLXLMCommon.Tokenizer {
        let overrideClass = Self.neededOverride(in: directory)
        let resolved = JangLoader.resolveTokenizerClassSubstitution(
            for: directory, overrideClass: overrideClass)
        defer {
            if resolved != directory {
                try? FileManager.default.removeItem(at: resolved)
            }
        }
        return try await inner.load(from: resolved)
    }

    private static func neededOverride(in directory: URL) -> String? {
        let configURL = directory.appending(path: "tokenizer_config.json")
        guard let data = try? Data(contentsOf: configURL),
            let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let raw = root["tokenizer_class"] as? String
        else { return nil }
        let trimmed = raw.replacingOccurrences(of: "Fast", with: "")
        switch trimmed {
        case "Qwen3_5Tokenizer", "Qwen3Tokenizer", "Qwen2VLTokenizer":
            return "Qwen2Tokenizer"
        default:
            return nil
        }
    }
}
