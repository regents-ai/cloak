import Foundation
import Metal

/// Hardware-aware Apple Silicon chip & unified memory profile used to right-size
/// Local models (`Inkling 2 Mini` vs `Inkling 2 Small`) and Darkbloom Serving
/// recommendations across M1–M5+ Base, Pro, Max, and Ultra Macs.
public struct MacHardwareProfile: Sendable, Equatable {
    public enum ChipTier: String, Sendable, Equatable {
        case base = ""
        case pro = "Pro"
        case max = "Max"
        case ultra = "Ultra"
    }

    public struct RecommendedSmallQuant: Identifiable, Sendable, Equatable {
        public let id: String
        public let title: String
        public let engine: String
        public let repo: String
        public let sizeGB: Double
        public let minRAMGiB: Int
        public let highlight: String

        public var url: URL {
            // Every repo is a literal Hugging Face name from this file, so the address always parses.
            URL(string: "https://huggingface.co/\(repo)")!
        }
    }

    public struct ModelGuidance: Sendable, Equatable {
        public let headline: String
        public let detail: String
        public let prefersInkling2Small: Bool
        public let recommendedBuiltInID: String
        public let recommendedSmallQuant: RecommendedSmallQuant?
    }

    public let brandString: String
    /// Apple Silicon generation number (e.g. `4` for M4, `5` for M5, `nil` if unknown).
    public let generation: Int?
    public let tier: ChipTier
    public let memoryBytes: UInt64
    public let graphicsLimitBytes: UInt64?

    public init(
        brandString: String,
        memoryBytes: UInt64,
        graphicsLimitBytes: UInt64? = nil
    ) {
        self.brandString = brandString
        let parsed = Self.parseAppleSilicon(brandString)
        self.generation = parsed.generation
        self.tier = parsed.tier
        self.memoryBytes = memoryBytes
        self.graphicsLimitBytes = graphicsLimitBytes
    }

    /// Cached live Mac `machdep.cpu.brand_string`, physical memory, and Metal working set.
    /// Hardware characteristics never change at runtime, so caching avoids repeating
    /// `sysctl` + `MTLCreateSystemDefaultDevice()` on main-thread SwiftUI renders.
    public static let current: MacHardwareProfile = {
        let brand = readSysctlString("machdep.cpu.brand_string") ?? "Apple Silicon"
        return MacHardwareProfile(
            brandString: brand,
            memoryBytes: ProcessInfo.processInfo.physicalMemory,
            graphicsLimitBytes: MTLCreateSystemDefaultDevice()?.recommendedMaxWorkingSetSize
        )
    }()

    /// Rounded unified memory size in GiB (e.g. `16`, `32`, `64`, `128`, `192`, `256`, `512`).
    public var memoryGiB: Int {
        Int((Double(memoryBytes) / Double(1 << 30)).rounded())
    }

    /// True on Apple M5, M5 Pro, M5 Max, M5 Ultra, and newer M-series generations.
    public var isM5OrNewer: Bool {
        (generation ?? 0) >= 5
    }

    /// True on Apple M5 or M5 Max specifically (highlighted for M5 right-sizing guidance).
    public var isM5OrM5Max: Bool {
        generation == 5 && (tier == .base || tier == .max)
    }

    /// Clean display badge such as `"Apple M5 Max · 128 GB"`.
    public var summaryBadge: String {
        "\(brandString) · \(memoryGiB) GB"
    }

    /// Verified fast, high-quality community quantizations of `thinkingmachines/Inkling-2-Small`
    /// (594B total / 17B active MoE, 384 experts × top-8, Apache-2.0) ordered from smallest
    /// practical footprint to full-fidelity MLX.
    public static let verifiedInkling2SmallQuants: [RecommendedSmallQuant] = [
        RecommendedSmallQuant(
            id: "peasantsmith-iq2-xxs-mix",
            title: "Inkling 2 Small · IQ2_XXS-mix (GGUF)",
            engine: "llama.cpp (inkling2)",
            repo: "peasantsmith/Inkling-2-Small-GGUF",
            sizeGB: 150.0,
            minRAMGiB: 192,
            highlight: "Smallest standard llama.cpp quant (4 shards) with strong quality; fits 192 GB+ Macs."
        ),
        RecommendedSmallQuant(
            id: "hygaard-oq2e",
            title: "Inkling 2 Small · oQ2e (2.61 bpw MLX + MTP)",
            engine: "oMLX / mlx-lm",
            repo: "Hygaard/Inkling-2-Small-oQ2e",
            sizeGB: 194.8,
            minRAMGiB: 256,
            highlight: "Fastest MLX quant for 256 GB Macs; retains BF16 DSpark MTP speculative drafter."
        ),
        RecommendedSmallQuant(
            id: "hygaard-oqe-307",
            title: "Inkling 2 Small · oQe 3.07 bpw (MLX)",
            engine: "oMLX / mlx-lm",
            repo: "Hygaard/Inkling-2-Small-oQe-3.07bpw-MLX",
            sizeGB: 228.9,
            minRAMGiB: 256,
            highlight: "Higher-fidelity mixed 2/3-bit MLX quant preferred for 256–384 GB Apple Silicon."
        ),
        RecommendedSmallQuant(
            id: "mlx-oq4e",
            title: "Inkling 2 Small · oQ4e (4.55 bpw MLX + MTP)",
            engine: "oMLX / mlx-lm",
            repo: "mlx-community/Inkling-2-Small-oQ4e",
            sizeGB: 341.5,
            minRAMGiB: 512,
            highlight: "Near-lossless NVFP4 + 4-bit MLX flagship with DSpark MTP for 512 GB Mac Studio."
        ),
    ]

    /// True when this Mac has enough unified memory to run `Inkling-2-Small` (594B MoE) in RAM.
    public var canRunInkling2Small: Bool {
        memoryGiB >= 192
    }

    /// Best verified `Inkling-2-Small` quant that fits this Mac's unified memory, or `nil` when <192 GB.
    public var bestFittingInkling2SmallQuant: RecommendedSmallQuant? {
        if memoryGiB >= 448 {
            return Self.verifiedInkling2SmallQuants.first { $0.id == "mlx-oq4e" }
        }
        if memoryGiB >= 384 {
            return Self.verifiedInkling2SmallQuants.first { $0.id == "hygaard-oqe-307" }
        }
        if memoryGiB >= 256 {
            return Self.verifiedInkling2SmallQuants.first { $0.id == "hygaard-oq2e" }
        }
        if memoryGiB >= 192 {
            return Self.verifiedInkling2SmallQuants.first { $0.id == "peasantsmith-iq2-xxs-mix" }
        }
        return nil
    }

    /// Right-sized Local guidance tailored to this Mac's exact M-chip generation, tier, and RAM.
    public var localModelGuidance: ModelGuidance {
        if let smallQuant = bestFittingInkling2SmallQuant {
            return ModelGuidance(
                headline: "Inkling 2 Small Ready (\(smallQuant.title))",
                detail: "Your \(summaryBadge) fits 594B/17B-active Inkling 2 Small (\(String(format: "%.0f", smallQuant.sizeGB)) GB). Run \(smallQuant.repo) in \(smallQuant.engine) on this Mac and Cloak finds it below, or use built-in Inkling 2 Mini (Fast MLX for highest speed, or Full Quality NVFP4 for maximum precision).",
                prefersInkling2Small: true,
                recommendedBuiltInID: "inkling-mini-jangh2",
                recommendedSmallQuant: smallQuant
            )
        }
        if isM5OrNewer {
            if memoryGiB >= 32 {
                return ModelGuidance(
                    headline: "Recommended: Inkling 2 Mini (Fast MLX / Full Quality)",
                    detail: "Inkling 2 Small is a 594B MoE (150 GB GGUF / 195 GB MLX oQ2e) requiring ≥192 GB unified memory, so it cannot fit in \(memoryGiB) GB RAM. Use Inkling 2 Mini (Fast MLX ~125+ tok/s or Full Quality NVFP4 17.6 GB) locally, and check Darkbloom Earn for M5 Neural Accelerator (mlx_nax) models.",
                    prefersInkling2Small: false,
                    recommendedBuiltInID: "inkling-mini-jangh2",
                    recommendedSmallQuant: Self.verifiedInkling2SmallQuants.first { $0.id == "hygaard-oq2e" }
                )
            } else {
                return ModelGuidance(
                    headline: "Recommended: Inkling 2 Mini (Fast MLX)",
                    detail: "Inkling 2 Small (594B MoE) needs ≥192 GB RAM (150–195 GB weights). On \(memoryGiB) GB \(brandString), Inkling 2 Mini (Fast · 10.2 GB MLX) fits cleanly beside macOS with fast decode.",
                    prefersInkling2Small: false,
                    recommendedBuiltInID: "inkling-mini-jangh2",
                    recommendedSmallQuant: Self.verifiedInkling2SmallQuants.first { $0.id == "peasantsmith-iq2-xxs-mix" }
                )
            }
        }
        if memoryGiB >= 32 {
            return ModelGuidance(
                headline: "Recommended: Inkling 2 Mini (Fast MLX or Full Quality)",
                detail: "Inkling 2 Mini (Fast · 10.2 GB MLX) runs ~60–75 tok/s with RAM-only KV caching, or pick Full Quality (17.6 GB native NVFP4) for maximum precision.",
                prefersInkling2Small: false,
                recommendedBuiltInID: "inkling-mini-jangh2",
                recommendedSmallQuant: nil
            )
        }
        if memoryGiB < 12 {
            return ModelGuidance(
                headline: "Recommended: Qwen 3.5 4B (Fast + Vision)",
                detail: "Qwen 3.5 4B (3.1 GB MLX) runs cleanly on \(memoryGiB) GB \(brandString) with built-in Photos Q&A and tool calling alongside macOS.",
                prefersInkling2Small: false,
                recommendedBuiltInID: "qwen35-4b-vmlx",
                recommendedSmallQuant: nil
            )
        }
        return ModelGuidance(
            headline: "Recommended: Inkling 2 Mini (Fast MLX)",
            detail: "Inkling 2 Mini (Fast · 10.2 GB JANGH2 MLX) delivers the highest speed and quality within \(memoryGiB) GB unified memory.",
            prefersInkling2Small: false,
            recommendedBuiltInID: "inkling-mini-jangh2",
            recommendedSmallQuant: nil
        )
    }

    /// Parses `"Apple M5 Max"`, `"Apple M4 Pro"`, `"Apple M3 Ultra"`, etc.
    public static func parseAppleSilicon(_ brand: String) -> (generation: Int?, tier: ChipTier) {
        let lower = brand.lowercased()
        let tier: ChipTier
        if lower.contains("ultra") {
            tier = .ultra
        } else if lower.contains("max") {
            tier = .max
        } else if lower.contains("pro") {
            tier = .pro
        } else {
            tier = .base
        }
        // Match `m<digits>` word token (e.g. `m1`, `m4`, `m5`).
        if let regex = try? NSRegularExpression(pattern: #"\bm(\d+)\b"#),
            let match = regex.firstMatch(in: lower, range: NSRange(lower.startIndex..., in: lower)),
            let range = Range(match.range(at: 1), in: lower),
            let gen = Int(lower[range])
        {
            return (gen, tier)
        }
        return (nil, tier)
    }

    private static func readSysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 1 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else { return nil }
        let bytes = buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }
        return String(decoding: bytes, as: UTF8.self)
    }
}
