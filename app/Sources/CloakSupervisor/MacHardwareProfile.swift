import CloakFFI
import Darwin
import Foundation
import IOKit.ps
import Metal

public enum LocalSpeculativeStrategy: String, CaseIterable, Identifiable, Codable, Sendable {
    case dflashMtp = "dflash_mtp"
    case adaptiveNgram = "adaptive_ngram"
    case externalDraft = "external_draft"
    case off = "off"

    public static let selectableCases: [LocalSpeculativeStrategy] = [.dflashMtp, .off]

    public var id: Self { self }
    public var normalized: Self { self == .off ? .off : .dflashMtp }
    public var title: String {
        switch self {
        case .dflashMtp, .adaptiveNgram, .externalDraft: "Auto (DFlash 2 / MTP)"
        case .off: "Off"
        }
    }
    public var summary: String {
        switch self {
        case .dflashMtp, .adaptiveNgram, .externalDraft:
            "Uses built-in DFlash 2 / MTP speculative decoding when supported by the model."
        case .off: "Disables local speculative decoding."
        }
    }
}

public enum MacPowerSource: String, Codable, Equatable, Sendable {
    case ac, battery, unknown
    public var onBatteryBool: Bool? {
        switch self {
        case .ac: false
        case .battery: true
        case .unknown: nil
        }
    }
    public var label: String {
        switch self {
        case .ac: "AC Power"
        case .battery: "Battery"
        case .unknown: "Power unknown"
        }
    }
}

public struct MacKvSpillSnapshot: Equatable, Sendable {
    public let mode: String
    public let modeLabel: String
    public let reason: String
    public let powerSource: MacPowerSource
    public let ssdReadMbS: UInt32?
    public let memoryPressureLevel: UInt8
    public let thermalThrottled: Bool
    public let unsavedRamOnly: Bool

    public var pressureLabel: String {
        switch memoryPressureLevel {
        case 2...: "Memory: Critical"
        case 1: "Memory: Elevated"
        default: "Memory: Normal"
        }
    }
}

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

    /// Authoritative usable physical memory ceiling:
    /// `min(MTLDevice.recommendedMaxWorkingSetSize, physicalRAM - max(4 GiB, ceil(15%)))`.
    public var authoritativeUsableMemoryBytes: UInt64 {
        let fifteenPct = (memoryBytes / 100) * 15 + ((memoryBytes % 100) * 15 + 99) / 100
        let reserve = max(UInt64(4) << 30, fifteenPct)
        let ramCap = memoryBytes > reserve ? (memoryBytes - reserve) : 0
        if let limit = graphicsLimitBytes, limit > 0 { return min(limit, ramCap) }
        return ramCap
    }

    public var mlxServeGpuCeilingGiB: Int {
        max(4, min(4096, Int(authoritativeUsableMemoryBytes >> 30)))
    }

    /// Upstream `mlx-serve` v26.12.4+ macOS binaries require Apple Silicon (`arm64`) and macOS 26.2+
    /// (NAX Metal deployment target); macOS 15–26.1 stay on `vmlx-worker` / `llama-server`.
    public static func supportsManagedMlxServe(isArm64: Bool, osVersion: OperatingSystemVersion) -> Bool {
        guard isArm64 else { return false }
        if osVersion.majorVersion != 26 { return osVersion.majorVersion > 26 }
        return osVersion.minorVersion >= 2
    }

    public static var supportsManagedMlxServe: Bool {
        #if arch(arm64)
        let isArm64 = true
        #else
        let isArm64 = false
        #endif
        return supportsManagedMlxServe(isArm64: isArm64, osVersion: ProcessInfo.processInfo.operatingSystemVersion)
    }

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
    public var canRunDeepSeekV41AbliteratedMLX: Bool { memoryGiB >= 256 }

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

    public static let verifiedDeepSeekV41AbliteratedMLXQuants: [RecommendedSmallQuant] = [
        .init(id: "orcarouter-deepseek-v41-abliterated-4bit",
              title: "DeepSeek V4.1 Flash 1214 Abliterated · 4-bit (MLX)",
              engine: "mlx-vlm (deepseek_v41 fork)",
              repo: "orcarouter/DeepSeek-V4.1-Flash-1214-abliterated-MLX",
              sizeGB: 458.7, minRAMGiB: 512,
              highlight: "Recommended 4-bit OrcaSAQ mixed-precision (MIT, gated HF) for 512 GB Macs; "
                + "8-bit attention, higher-bit w2, BF16 embeddings."),
        .init(id: "orcarouter-deepseek-v41-abliterated-3bit",
              title: "DeepSeek V4.1 Flash 1214 Abliterated · 3-bit (MLX)",
              engine: "mlx-vlm (deepseek_v41 fork)",
              repo: "orcarouter/DeepSeek-V4.1-Flash-1214-abliterated-MLX",
              sizeGB: 364.3, minRAMGiB: 512,
              highlight: "Balanced 3-bit OrcaSAQ mixed-precision (MIT, gated HF) leaving extra KV-cache headroom on 512 GB Macs."),
        .init(id: "orcarouter-deepseek-v41-abliterated-2bit",
              title: "DeepSeek V4.1 Flash 1214 Abliterated · 2-bit (MLX)",
              engine: "mlx-vlm (deepseek_v41 fork)",
              repo: "orcarouter/DeepSeek-V4.1-Flash-1214-abliterated-MLX",
              sizeGB: 212.2, minRAMGiB: 256,
              highlight: "2-bit g128 format floor (MIT, gated HF, DSpark dropped) that fits 256 GB Macs — pick for fit, not quality."),
    ]

    private static func quant(_ id: String) -> RecommendedSmallQuant? { verifiedInkling2SmallQuants.first { $0.id == id } }
    private static func deepSeekAbliteratedQuant(_ id: String) -> RecommendedSmallQuant? {
        verifiedDeepSeekV41AbliteratedMLXQuants.first { $0.id == id }
    }

    public var bestFittingInkling2SmallQuant: RecommendedSmallQuant? {
        if memoryGiB >= 448 { return Self.quant("mlx-oq4e") }
        if memoryGiB >= 384 { return Self.quant("hygaard-oqe-307") }
        if memoryGiB >= 256 { return Self.quant("hygaard-oq2e") }
        if memoryGiB >= 192 { return Self.quant("peasantsmith-iq2-xxs-mix") }
        return nil
    }

    public var bestFittingDeepSeekV41AbliteratedMLXQuant: RecommendedSmallQuant? {
        if memoryGiB >= 512 { return Self.deepSeekAbliteratedQuant("orcarouter-deepseek-v41-abliterated-4bit") }
        if memoryGiB >= 256 { return Self.deepSeekAbliteratedQuant("orcarouter-deepseek-v41-abliterated-2bit") }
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

    /// Side-effect-free macOS AC vs Battery check via IOKit Power Sources.
    public static func currentPowerSource() -> MacPowerSource {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let type = IOPSGetProvidingPowerSourceType(info)?.takeUnretainedValue() as String?
        else { return .unknown }
        if type == kIOPSACPowerValue { return .ac }
        if type == kIOPSBatteryPowerValue { return .battery }
        return .unknown
    }

    /// Side-effect-free macOS kernel VM memory pressure level (`0` = normal, `1` = warning, `2` = critical).
    public static func currentMemoryPressureLevel() -> UInt8 {
        var raw: Int32 = 0
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname("kern.memorystatus_vm_pressure_level", &raw, &size, nil, 0) == 0 else { return 0 }
        switch raw {
        case 4...: return 2
        case 2...3: return 1
        default: return 0
        }
    }

    public static func isThermalThrottled() -> Bool {
        let st = ProcessInfo.processInfo.thermalState
        return st == .serious || st == .critical
    }

    /// Bounded off-main-actor sequential SSD read probe (16 MiB) with immediate temp-file cleanup.
    public static func measureStorageReadMbS(in directory: URL) -> UInt32? {
        let fm = FileManager.default
        try? fm.createDirectory(at: directory, withIntermediateDirectories: true)
        let probeURL = directory.appending(path: ".cloak-disk-probe-\(UUID().uuidString.prefix(8)).tmp")
        defer { try? fm.removeItem(at: probeURL) }
        let chunkBytes = 1 << 20
        let totalChunks = 16
        let block = Data(repeating: 0x5A, count: chunkBytes)
        guard fm.createFile(atPath: probeURL.path, contents: nil),
              let writer = try? FileHandle(forWritingTo: probeURL)
        else { return nil }
        _ = fcntl(writer.fileDescriptor, F_NOCACHE, 1)
        for _ in 0..<totalChunks {
            try? writer.write(contentsOf: block)
        }
        try? writer.synchronize()
        try? writer.close()
        guard let reader = try? FileHandle(forReadingFrom: probeURL) else { return nil }
        defer { try? reader.close() }
        _ = fcntl(reader.fileDescriptor, F_NOCACHE, 1)
        let started = ContinuousClock.now
        var readTotal = 0
        while let data = try? reader.read(upToCount: chunkBytes), !data.isEmpty {
            readTotal += data.count
        }
        let dur = started.duration(to: .now)
        let secs = Double(dur.components.seconds) + Double(dur.components.attoseconds) / 1e18
        guard readTotal >= (4 << 20), secs > 0.0005 else { return nil }
        let mbS = (Double(readTotal) / 1_048_576.0) / secs
        guard mbS.isFinite, mbS > 0 else { return nil }
        return UInt32(min(mbS.rounded(), 50_000))
    }

    public static func evaluateKvSpill(
        ssdReadMbS: UInt32?,
        unsavedRamOnly: Bool
    ) -> MacKvSpillSnapshot {
        let power = currentPowerSource()
        let pressure = currentMemoryPressureLevel()
        let thermal = isThermalThrottled()
        let dec = try? CloakFFI.evaluateKvSpillPolicy(
            onBattery: power.onBatteryBool,
            ssdReadMbS: ssdReadMbS,
            memoryPressureLevel: pressure,
            thermalThrottled: thermal,
            unsavedRamOnly: unsavedRamOnly
        )
        return MacKvSpillSnapshot(
            mode: dec?.mode ?? "ram_only",
            modeLabel: dec?.label ?? "RAM Only",
            reason: dec?.reason ?? "Using RAM-only KV posture.",
            powerSource: power,
            ssdReadMbS: ssdReadMbS,
            memoryPressureLevel: pressure,
            thermalThrottled: thermal,
            unsavedRamOnly: unsavedRamOnly
        )
    }
}
