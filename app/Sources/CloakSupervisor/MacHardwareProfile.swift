import Foundation
import Metal

public struct MacHardwareProfile: Sendable, Equatable {
    public enum ChipTier: String, Sendable, Equatable { case base = "", pro = "Pro", max = "Max", ultra = "Ultra" }

    public struct RecommendedSmallQuant: Identifiable, Sendable, Equatable {
        public let id, title, engine, repo: String
        public let sizeGB: Double
        public let minRAMGiB: Int
        public let highlight: String
        public var url: URL { URL(string: "https://huggingface.co/\(repo)")! }
    }

    public struct ModelGuidance: Sendable, Equatable {
        public let headline, detail: String
        public let prefersInkling2Small: Bool
        public let recommendedBuiltInID: String
        public let recommendedSmallQuant: RecommendedSmallQuant?
    }

    public let brandString: String
    public let generation: Int?
    public let tier: ChipTier
    public let memoryBytes: UInt64
    public let graphicsLimitBytes: UInt64?

    public init(brandString: String, memoryBytes: UInt64, graphicsLimitBytes: UInt64? = nil) {
        self.brandString = brandString
        let parsed = Self.parseAppleSilicon(brandString)
        self.generation = parsed.generation; self.tier = parsed.tier
        self.memoryBytes = memoryBytes; self.graphicsLimitBytes = graphicsLimitBytes
    }

    public static let current = MacHardwareProfile(
        brandString: readSysctlString("machdep.cpu.brand_string") ?? "Apple Silicon",
        memoryBytes: ProcessInfo.processInfo.physicalMemory,
        graphicsLimitBytes: MTLCreateSystemDefaultDevice()?.recommendedMaxWorkingSetSize)

    public var memoryGiB: Int { Int((Double(memoryBytes) / Double(1 << 30)).rounded()) }
    public var isM5OrNewer: Bool { (generation ?? 0) >= 5 }
    public var isM5OrM5Max: Bool { generation == 5 && (tier == .base || tier == .max) }
    public var summaryBadge: String { "\(brandString) · \(memoryGiB) GB RAM" }

    public func summaryBadge(freeDiskBytes: UInt64?) -> String {
        guard let freeDiskBytes else { return summaryBadge }
        let freeGB = Int((Double(freeDiskBytes) / 1_000_000_000.0).rounded())
        return "\(brandString) · \(memoryGiB) GB RAM · \(freeGB) GB Disk Free"
    }

    public static func availableDiskBytes(at url: URL = URL(fileURLWithPath: NSHomeDirectory())) -> UInt64? {
        let target = FileManager.default.fileExists(atPath: url.path) ? url : URL(fileURLWithPath: NSHomeDirectory())
        guard let vals = try? target.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey, .volumeAvailableCapacityKey]) else { return nil }
        if let important = vals.volumeAvailableCapacityForImportantUsage, important >= 0 { return UInt64(important) }
        if let avail = vals.volumeAvailableCapacity, avail >= 0 { return UInt64(avail) }
        return nil
    }
    public var canRunInkling2Small: Bool { memoryGiB >= 192 }

    public static let verifiedInkling2SmallQuants: [RecommendedSmallQuant] = [
        .init(id: "peasantsmith-iq2-xxs-mix", title: "Inkling 2 Small · IQ2_XXS-mix (GGUF)", engine: "llama.cpp (inkling2)",
              repo: "peasantsmith/Inkling-2-Small-GGUF", sizeGB: 150.0, minRAMGiB: 192,
              highlight: "Smallest standard llama.cpp quant (4 shards) with strong quality; fits 192 GB+ Macs."),
        .init(id: "hygaard-oq2e", title: "Inkling 2 Small · oQ2e (2.61 bpw MLX + MTP)", engine: "oMLX / mlx-lm",
              repo: "Hygaard/Inkling-2-Small-oQ2e", sizeGB: 194.8, minRAMGiB: 256,
              highlight: "Fastest MLX quant for 256 GB Macs; retains BF16 DSpark MTP speculative drafter."),
        .init(id: "hygaard-oqe-307", title: "Inkling 2 Small · oQe 3.07 bpw (MLX)", engine: "oMLX / mlx-lm",
              repo: "Hygaard/Inkling-2-Small-oQe-3.07bpw-MLX", sizeGB: 228.9, minRAMGiB: 256,
              highlight: "Higher-fidelity mixed 2/3-bit MLX quant preferred for 256–384 GB Apple Silicon."),
        .init(id: "mlx-oq4e", title: "Inkling 2 Small · oQ4e (4.55 bpw MLX + MTP)", engine: "oMLX / mlx-lm",
              repo: "mlx-community/Inkling-2-Small-oQ4e", sizeGB: 341.5, minRAMGiB: 512,
              highlight: "Near-lossless NVFP4 + 4-bit MLX flagship with DSpark MTP for 512 GB Mac Studio."),
    ]

    private static func quant(_ id: String) -> RecommendedSmallQuant? { verifiedInkling2SmallQuants.first { $0.id == id } }

    public var bestFittingInkling2SmallQuant: RecommendedSmallQuant? {
        if memoryGiB >= 448 { return Self.quant("mlx-oq4e") }
        if memoryGiB >= 384 { return Self.quant("hygaard-oqe-307") }
        if memoryGiB >= 256 { return Self.quant("hygaard-oq2e") }
        if memoryGiB >= 192 { return Self.quant("peasantsmith-iq2-xxs-mix") }
        return nil
    }

    public var localModelGuidance: ModelGuidance {
        if let q = bestFittingInkling2SmallQuant {
            return .init(headline: "Inkling 2 Small Ready (\(q.title))",
                         detail: "Your \(summaryBadge) fits 594B/17B-active Inkling 2 Small (\(String(format: "%.0f", q.sizeGB)) GB). Run \(q.repo) in \(q.engine) on this Mac and Cloak finds it below, or use built-in Inkling 2 Mini (Fast MLX for highest speed, or Full Quality NVFP4 for maximum precision).",
                         prefersInkling2Small: true, recommendedBuiltInID: "inkling-mini-jangh2", recommendedSmallQuant: q)
        }
        if isM5OrNewer {
            if memoryGiB >= 32 {
                return .init(headline: "Recommended: Inkling 2 Mini (Fast MLX / Full Quality)",
                             detail: "Inkling 2 Small is a 594B MoE (150 GB GGUF / 195 GB MLX oQ2e) requiring ≥192 GB unified memory, so it cannot fit in \(memoryGiB) GB RAM. Use Inkling 2 Mini (Fast MLX ~125+ tok/s or Full Quality NVFP4 17.6 GB) locally, and check Darkbloom Earn for M5 Neural Accelerator (mlx_nax) models.",
                             prefersInkling2Small: false, recommendedBuiltInID: "inkling-mini-jangh2", recommendedSmallQuant: Self.quant("hygaard-oq2e"))
            }
            return .init(headline: "Recommended: Inkling 2 Mini (Fast MLX)",
                         detail: "Inkling 2 Small (594B MoE) needs ≥192 GB RAM (150–195 GB weights). On \(memoryGiB) GB \(brandString), Inkling 2 Mini (Fast · 10.2 GB MLX) fits cleanly beside macOS with fast decode.",
                         prefersInkling2Small: false, recommendedBuiltInID: "inkling-mini-jangh2", recommendedSmallQuant: Self.quant("peasantsmith-iq2-xxs-mix"))
        }
        if memoryGiB >= 32 {
            return .init(headline: "Recommended: Inkling 2 Mini (Fast MLX or Full Quality)",
                         detail: "Inkling 2 Mini (Fast · 10.2 GB MLX) runs ~60–75 tok/s with RAM-only KV caching, or pick Full Quality (17.6 GB native NVFP4) for maximum precision.",
                         prefersInkling2Small: false, recommendedBuiltInID: "inkling-mini-jangh2", recommendedSmallQuant: nil)
        }
        if memoryGiB < 12 {
            return .init(headline: "Recommended: Qwen 3.5 4B (Fast + Vision)",
                         detail: "Qwen 3.5 4B (3.1 GB MLX) runs cleanly on \(memoryGiB) GB \(brandString) with built-in Photos Q&A and tool calling alongside macOS.",
                         prefersInkling2Small: false, recommendedBuiltInID: "qwen35-4b-vmlx", recommendedSmallQuant: nil)
        }
        return .init(headline: "Recommended: Inkling 2 Mini (Fast MLX)",
                     detail: "Inkling 2 Mini (Fast · 10.2 GB JANGH2 MLX) delivers the highest speed and quality within \(memoryGiB) GB unified memory.",
                     prefersInkling2Small: false, recommendedBuiltInID: "inkling-mini-jangh2", recommendedSmallQuant: nil)
    }

    public static func parseAppleSilicon(_ brand: String) -> (generation: Int?, tier: ChipTier) {
        let lower = brand.lowercased()
        let tier: ChipTier = lower.contains("ultra") ? .ultra : lower.contains("max") ? .max : lower.contains("pro") ? .pro : .base
        let gen = (try? NSRegularExpression(pattern: #"\bm(\d+)\b"#))
            .flatMap { $0.firstMatch(in: lower, range: NSRange(lower.startIndex..., in: lower)) }
            .flatMap { Range($0.range(at: 1), in: lower) }.flatMap { Int(lower[$0]) }
        return (gen, tier)
    }

    private static func readSysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 1 else { return nil }
        var buf = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buf, &size, nil, 0) == 0 else { return nil }
        return String(decoding: buf.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }
}
