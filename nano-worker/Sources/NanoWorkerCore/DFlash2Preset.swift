import Foundation

/// Model-family preset and DFlash 2 companion-drafter selection for `cloak-worker-nano`.
public enum NanoModelFamily: String, Sendable, Equatable {
    case inkling2Mini = "inkling-2-mini"
    case qwen4_35b = "qwen4-35b"
    case museGlimmer15 = "muse-glimmer-1.5"

    public static func detect(modelName: String) -> NanoModelFamily {
        let low = modelName.lowercased()
        if low.contains("qwen4") {
            return .qwen4_35b
        }
        if low.contains("glimmer") || low.contains("muse-glimmer") {
            return .museGlimmer15
        }
        return .inkling2Mini
    }

    public var presetFilename: String {
        switch self {
        case .inkling2Mini:
            return "inkling-safe.json"
        case .qwen4_35b:
            return "qwen4-35b-dflash2.json"
        case .museGlimmer15:
            return "muse-glimmer-1.5-dflash2.json"
        }
    }

    /// Optimal verified DFlash 2 draft-token clamp per verification step.
    /// Qwen4-35B (256-expert MoE) clamps to 4 to avoid excessive routed-expert fanout;
    /// dense Muse Glimmer 1.5 and Inkling 2 Mini use full block_size - 1 = 7.
    public var maxDraftTokens: Int {
        switch self {
        case .qwen4_35b:
            return 4
        case .inkling2Mini, .museGlimmer15:
            return 7
        }
    }
}

public struct NanoDFlash2Preset: Sendable, Equatable {
    public let family: NanoModelFamily
    public let presetURL: URL
    public let draftPath: URL?
    public let maxDraftTokens: Int

    public init(
        family: NanoModelFamily,
        presetURL: URL,
        draftPath: URL?,
        maxDraftTokens: Int
    ) {
        self.family = family
        self.presetURL = presetURL
        self.draftPath = draftPath
        self.maxDraftTokens = maxDraftTokens
    }

    /// Resolves the best available preset JSON in `workerDir` (falling back to `inkling-safe.json`)
    /// and detects any verified sibling DFlash 2 drafter under `modelDirectory/dflash2/`.
    public static func resolve(
        modelName: String,
        modelDirectory: URL,
        workerDirectory: URL
    ) -> NanoDFlash2Preset {
        let fm = FileManager.default
        let family = NanoModelFamily.detect(modelName: modelName)
        let preferred = workerDirectory.appending(path: family.presetFilename)
        let fallback = workerDirectory.appending(path: "inkling-safe.json")
        let presetURL = fm.isReadableFile(atPath: preferred.path) ? preferred : fallback
        let draftPath = detectDraftPath(in: modelDirectory)
        return NanoDFlash2Preset(
            family: family,
            presetURL: presetURL,
            draftPath: draftPath,
            maxDraftTokens: family.maxDraftTokens
        )
    }

    /// Detects either a safetensors DFlash 2 bundle (`dflash2/config.json` + `dflash2/model.safetensors`)
    /// or a pinned GGUF DFlash 2 sidecar (`dflash*.gguf`) inside `modelDirectory`.
    public static func detectDraftPath(in modelDirectory: URL) -> URL? {
        let fm = FileManager.default
        let draftDir = modelDirectory.appending(path: "dflash2", directoryHint: .isDirectory)
        let hasSafetensors = fm.fileExists(atPath: draftDir.appending(path: "model.safetensors").path)
            && fm.fileExists(atPath: draftDir.appending(path: "config.json").path)
        if hasSafetensors {
            return draftDir
        }
        let candidates = (try? fm.contentsOfDirectory(
            at: modelDirectory,
            includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles]
        )) ?? []
        let sorted = candidates.sorted { $0.lastPathComponent < $1.lastPathComponent }
        return sorted.first { url in
            let name = url.lastPathComponent.lowercased()
            return name.hasSuffix(".gguf") && name.contains("dflash")
        }
    }

    /// Extra CLI `--knob` arguments enforcing Cloak's memory-capped safe defaults plus
    /// model-appropriate DFlash 2 draft clamping.
    public var extraKnobArguments: [String] {
        var args = [
            "--knob", "batch=256",
            "--knob", "expert_tile_rows=256",
            "--knob", "d2_gate=false",
            "--knob", "tail_trim=128",
        ]
        if draftPath != nil {
            args += [
                "--knob", "dflash_dcut=true",
                "--knob", "dflash_quant=1",
                "--knob", "dflash_max_draft_tokens=\(maxDraftTokens)",
            ]
        }
        return args
    }
}
