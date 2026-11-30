import Foundation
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
// Sandboxed pure-Swift vMLX worker (osaurus-ai/vmlx-swift, MIT) for fast Local
// Chat models such as OsaurusAI/Inkling-2-Mini-JANGH2 (10.2 GB, 60+ tok/s, fits
// 16 GB+ Apple silicon Macs). Speaks the exact same RewriterKit.Frames stdin /
// stdout protocol as cloak-rewriter-llama.

@main
struct CloakVmlxWorkerMain {
    static func main() async {
        Frames.claimOutput()
        signal(SIGPIPE, SIG_IGN)

        var arguments = [String: String]()
        var rest = CommandLine.arguments.dropFirst()
        while let flag = rest.popFirst() {
            guard ["--name", "--dir"].contains(flag), arguments[flag] == nil, let value = rest.popFirst() else {
                stop("usage: cloak-worker-vmlx --name <model> --dir <model directory>")
            }
            arguments[flag] = value
        }
        guard let name = arguments["--name"], let dir = arguments["--dir"] else {
            stop("usage: cloak-worker-vmlx --name <model> --dir <model directory>")
        }
        let directory = URL(filePath: dir, directoryHint: .isDirectory)

        let pin: ModelPin
        do {
            pin = try ModelPin.load(name: name)
        } catch {
            stop("cannot load \(name): \(error)")
        }
        guard pin.engine == .vmlx, pin.answers != nil else {
            stop("\(name) is not a vMLX answer model")
        }
        do {
            try pin.verify(directory: directory)
        } catch {
            stop("cannot load \(name): \(error)", status: 3)
        }

        // Scale MLX buffer cache and RAM-only paged KV block pool conservatively to this Mac's RAM
        // so 8 GB and 16 GB Macs stay well below macOS memory pressure limits.
        let physRAM = ProcessInfo.processInfo.physicalMemory
        if physRAM < (12 << 30) {
            Memory.cacheLimit = 256 * 1024 * 1024
        } else if physRAM < (24 << 30) {
            Memory.cacheLimit = 384 * 1024 * 1024
        } else {
            Memory.cacheLimit = 512 * 1024 * 1024
        }

        let (isVisionBundle, requiresVLMFactory, hasVisionProcessor): (Bool, Bool, Bool) = {
            let configURL = directory.appending(path: "config.json")
            guard let data = try? Data(contentsOf: configURL),
                let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            else { return (false, false, false) }
            let modelType = root["model_type"] as? String
            let qwen4Exp = modelType == "qwen4_exp"
            let hasVision = qwen4Exp || root["vision_config"] != nil || root["visual"] != nil
            let hasProcessor = FileManager.default.fileExists(atPath: directory.appending(path: "preprocessor_config.json").path)
                || FileManager.default.fileExists(atPath: directory.appending(path: "processor_config.json").path)
            return (hasVision, qwen4Exp, hasProcessor)
        }()

        let tokenizerLoader = CloakTokenizerLoader(inner: #huggingFaceTokenizerLoader())
        let container: ModelContainer
        let supportsImages: Bool
        do {
            if requiresVLMFactory {
                // Qwen3.8-Flash-Next (`qwen4_exp`) is registered exclusively in VLMModelFactory
                // (which also configures the read-only file-backed PLE n-gram table and vision tower).
                container = try await VLMModelFactory.shared.loadContainer(
                    from: directory, using: tokenizerLoader)
                supportsImages = hasVisionProcessor
            } else if isVisionBundle {
                do {
                    container = try await VLMModelFactory.shared.loadContainer(
                        from: directory, using: tokenizerLoader)
                    supportsImages = true
                } catch {
                    // Some bundles carry a `vision_config` block in config.json without shipping
                    // vision weights (e.g. text-only JANGH2 conversions) — fall back cleanly to LLM.
                    container = try await LLMModelFactory.shared.loadContainer(
                        from: directory, using: tokenizerLoader)
                    supportsImages = false
                }
            } else {
                container = try await LLMModelFactory.shared.loadContainer(
                    from: directory, using: tokenizerLoader)
                supportsImages = false
            }
        } catch {
            stop("cannot load \(name): \(error)")
        }

        // Enable strictly in-memory (RAM-only, zero SSD writes) paged KV prefix caching
        // so multi-turn conversations and coding-agent loops reuse prompt prefixes ~12-15x faster
        // without ever persisting prompts or KV tensors to disk.
        let maxCacheBlocks: Int
        if physRAM < (12 << 30) {
            maxCacheBlocks = 128
        } else if physRAM < (24 << 30) {
            maxCacheBlocks = 256
        } else {
            maxCacheBlocks = 512
        }
        let cacheConfig = CacheCoordinatorConfig(
            usePagedCache: true,
            enableDiskCache: false,
            pagedBlockSize: 64,
            maxCacheBlocks: maxCacheBlocks,
            modelKey: name)
        await container.enableCachingAsync(config: cacheConfig)
        let batchEngine = await container.makeBatchEngine(maxBatchSize: 1)

        let worker = VmlxWorker(
            pin: pin, directory: directory, container: container, batchEngine: batchEngine,
            supportsImages: supportsImages)
        log.info(
            "loaded vmlx \(name, privacy: .public); active \(Memory.activeMemory) bytes, peak \(Memory.peakMemory) bytes, draft=\(worker.draftStrategyLabel, privacy: .public), vision=\(supportsImages), pagedKV=true"
        )
        guard Frames.ready() else {
            stop("supervisor channel closed")
        }

        do {
            for try await frame in Frames.incoming() {
                try worker.receive(frame)
            }
            await worker.finish()
        } catch {
            await worker.finish()
            stop("\(error)")
        }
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
