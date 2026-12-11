import CloakFFI
import Foundation

public enum LocalModelRole: String, CaseIterable, Identifiable, Codable, Sendable {
    case everyday, fastSmall, codingTools, specialist
    public var id: Self { self }
    public var title: String { meta.0 }
    public var subtitle: String { meta.1 }
    public var symbol: String { meta.2 }

    private var meta: (String, String, String) {
        switch self {
        case .everyday: ("Everyday", "Daily chat, writing, summaries, and local document assistance", "sparkles")
        case .fastSmall: ("Fast & small", "Quick replies, extraction, and tight-memory Macs (8–16 GB)", "bolt")
        case .codingTools: ("Coding & tools", "Multi-step coding, debugging, and Connected Apps (Cloak Incognito)", "chevron.left.forwardslash.chevron.right")
        case .specialist: ("More models…", "Community variants, high-RAM specialists, and experimental engines", "flask")
        }
    }
}

public struct LocalModelCapabilities: Equatable, Hashable, Codable, Sendable {
    public let images: Bool, tools: Bool, streaming: Bool, reasoningEffort: Bool
    public init(images: Bool = false, tools: Bool = false, streaming: Bool = true, reasoningEffort: Bool = false) {
        self.images = images; self.tools = tools; self.streaming = streaming; self.reasoningEffort = reasoningEffort
    }
    public var badges: [String] { [images ? "Photos" : nil, tools ? "Coding tools" : nil, reasoningEffort ? "Thinking depth" : nil].compactMap { $0 } }
}

public enum LocalChipTier: Int, Comparable, Codable, Sendable {
    case base = 0, pro = 1, max = 2, ultra = 3
    public static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }
}

public struct TestedModelRecord: Identifiable, Equatable, Codable, Sendable {
    public enum QualificationStatus: String, Equatable, Codable, Sendable {
        case verifiedDefault, verifiedAlternative, evaluationCandidate, experimentalEngine
        public var badge: String { switch self { case .verifiedDefault: "Recommended"; case .verifiedAlternative: "Verified"; case .evaluationCandidate: "In testing"; case .experimentalEngine: "Experimental" } }
    }

    public let id: String, builtInModelName: String?, name: String, role: LocalModelRole, usedFor: String
    public let repo: String, revision: String, license: String, engine: String, status: QualificationStatus
    public let downloadGB: Double, workingMemoryGB: Double, testedContextTokens: Int, minMacRAMGiB: Int
    public let recommendedMinChipTier: LocalChipTier, capabilities: LocalModelCapabilities, highlightBadge: String?, evidence: String

    public init(
        id: String, builtInModelName: String?, name: String, role: LocalModelRole, usedFor: String, repo: String, revision: String, license: String,
        engine: String, status: QualificationStatus, downloadGB: Double, workingMemoryGB: Double, testedContextTokens: Int, minMacRAMGiB: Int,
        recommendedMinChipTier: LocalChipTier = .base, capabilities: LocalModelCapabilities, highlightBadge: String? = nil, evidence: String
    ) {
        self.id = id; self.builtInModelName = builtInModelName; self.name = name; self.role = role; self.usedFor = usedFor; self.repo = repo
        self.revision = revision; self.license = license; self.engine = engine; self.status = status; self.downloadGB = downloadGB
        self.workingMemoryGB = workingMemoryGB; self.testedContextTokens = testedContextTokens; self.minMacRAMGiB = minMacRAMGiB
        self.recommendedMinChipTier = recommendedMinChipTier; self.capabilities = capabilities; self.highlightBadge = highlightBadge; self.evidence = evidence
    }

    public var repositoryURL: URL? { URL(string: "https://huggingface.co/\(repo)") }
    public var resourceSummary: String {
        let dl = downloadGB < 1.0 ? String(format: "%.0f MB", downloadGB * 1000) : String(format: "%.1f GB", downloadGB)
        let ram = workingMemoryGB < downloadGB ? String(format: "%.1f GB RAM (SSD n-gram)", workingMemoryGB) : String(format: "%.1f GB RAM", workingMemoryGB)
        let ctx = testedContextTokens >= 1000 ? "\(testedContextTokens / 1000)K ctx" : "\(testedContextTokens) ctx"
        return "\(dl) download · ~\(ram) · \(ctx)"
    }
    public func fits(memoryGiB: Int) -> Bool { memoryGiB >= minMacRAMGiB }
    public func runsComfortably(memoryGiB: Int, chipTier: LocalChipTier) -> Bool { fits(memoryGiB: memoryGiB) && chipTier >= recommendedMinChipTier }
    public func bandwidthNote(chipTier: LocalChipTier) -> String? {
        guard chipTier < recommendedMinChipTier else { return nil }
        return switch recommendedMinChipTier { case .max: "Best on Max/Ultra"; case .ultra: "Best on Ultra"; case .pro: "Best on Pro+"; case .base: nil }
    }
}

public enum LocalModelCatalog {
    public static let records: [TestedModelRecord] = {
        guard let data = try? CloakFFI.invokeRawJSONData("models.tested_local_catalog"),
              let decoded = try? JSONDecoder().decode([TestedModelRecord].self, from: data) else { return [] }
        return decoded
    }()

    private static let recordsByBuiltInName = Dictionary(records.compactMap { r in r.builtInModelName.map { ($0, r) } }, uniquingKeysWith: { first, _ in first })
    public static func builtInRecord(for modelName: String?) -> TestedModelRecord? { modelName.flatMap { recordsByBuiltInName[$0] } }

    public static func records(for role: LocalModelRole, memoryGiB: Int, chipTier: LocalChipTier = .pro) -> [TestedModelRecord] {
        records.filter { $0.role == role }.sorted { l, r in
            let lf = l.fits(memoryGiB: memoryGiB), rf = r.fits(memoryGiB: memoryGiB); if lf != rf { return lf }
            let lb = l.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier), rb = r.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier); if lb != rb { return lb }
            let lr = statusSortOrder(l.status), rr = statusSortOrder(r.status); if lr != rr { return lr < rr }
            let lh = l.highlightBadge != nil, rh = r.highlightBadge != nil; if lh != rh { return lh }
            return lh ? (l.workingMemoryGB > r.workingMemoryGB) : (l.workingMemoryGB < r.workingMemoryGB)
        }
    }

    public static func recommended(for role: LocalModelRole, memoryGiB: Int, chipTier: LocalChipTier = .pro, chipGeneration: Int? = nil) -> TestedModelRecord? {
        _ = chipGeneration
        let c = records(for: role, memoryGiB: memoryGiB, chipTier: chipTier)
        let verified = c.filter { $0.builtInModelName != nil }
        if let m = verified.first(where: { $0.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier) }) ?? verified.first(where: { $0.fits(memoryGiB: memoryGiB) }) { return m }
        let fast = records(for: .fastSmall, memoryGiB: memoryGiB, chipTier: chipTier).filter { $0.builtInModelName != nil }
        switch role {
        case .everyday: return fast.first(where: { $0.fits(memoryGiB: memoryGiB) }) ?? c.first
        case .codingTools:
            let ev = records(for: .everyday, memoryGiB: memoryGiB, chipTier: chipTier).filter { $0.builtInModelName != nil }
            return ev.first(where: { $0.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier) })
                ?? fast.first(where: { $0.fits(memoryGiB: memoryGiB) }) ?? c.first
        case .fastSmall, .specialist: return c.first
        }
    }

    public static func recommendedList(for role: LocalModelRole, memoryGiB: Int, chipTier: LocalChipTier = .pro, chipGeneration: Int? = nil) -> [TestedModelRecord] {
        guard let primary = recommended(for: role, memoryGiB: memoryGiB, chipTier: chipTier, chipGeneration: chipGeneration) else { return [] }
        guard role == .everyday else { return [primary] }
        let extras = records(for: .everyday, memoryGiB: memoryGiB, chipTier: chipTier).filter {
            $0.id != primary.id && $0.builtInModelName != nil && $0.status == .verifiedDefault && $0.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier)
        }
        return [primary] + extras
    }

    public static func hardwareGuidance(memoryGiB: Int, chipTier: LocalChipTier = .pro, chipGeneration: Int? = nil) -> String {
        switch memoryGiB {
        case ..<12: "8 GB tier: use built-in Qwen 3.5 4B (Fast + Vision) for chat & Photos Q&A plus Apple's on-device speech recognition and PDF reading; use Cloud when you need larger coding models."
        case 12..<20: "16 GB tier: Inkling 2 Mini (Fast) for Everyday and Qwen 3.5 4B for quick Photos Q&A\((chipGeneration ?? 99) <= 2 ? " (pure Swift vmlx-swift / llama.cpp on M1/M2)" : ""); Bonsai 2.5 is the top memory challenger."
        case 20..<30: "24 GB tier: Inkling 2 Mini (Fast) runs comfortably with DSpark headroom plus Qwen 3.5 4B for Photos Q&A; Bonsai 2.5 & Prime are top evaluation upgrades."
        case 30..<60: chipTier >= .max && memoryGiB >= 36
            ? "36–48 GB Max tier: Inkling 2 Mini (Fast) for Everyday, Qwen 3.5 4B for quick tasks, and built-in Qwen 3.8 27B (Coding + Vision) with Max memory bandwidth."
            : "32–48 GB Base/Pro tier: Inkling 2 Mini for Everyday, Qwen 3.5 4B for Photos Q&A, and sparse MoE models (Inkling NVFP4 / Qwen3.6-35B-A3B) so coding stays fast on Base/Pro bandwidth."
        case 60..<192: "64–128 GB tier: room for Everyday + \(memoryGiB >= 128 && chipTier >= .max ? "built-in Qwen 3.8 Flash Next 4M (best local coding model)" : "built-in Qwen 3.8 Flash Next (best local coding model)"), Qwen 3.8 27B, and Darkbloom concurrently\((chipGeneration ?? 0) >= 5 ? " with M5 Neural Accelerator fast prefill" : "")."
        default: "192 GB+ tier: fits built-in Qwen 3.8 Flash Next 4M (best local coding model) and 594B/17B-active Inkling 2 Small alongside Everyday models with generous context and Darkbloom headroom."
        }
    }

    public static func memoryTierGuidance(memoryGiB: Int) -> String { hardwareGuidance(memoryGiB: memoryGiB) }

    public static func externalCapabilities(server: DiscoveredLocalModel.ServerKind, modelID: String) -> LocalModelCapabilities {
        let l = modelID.lowercased(), textOnly = ["aion", "coder-only", "text-only", "embed", "rerank"].contains(where: l.contains)
        let vision = ["-vl", "_vl", "vision", "vlm", "gemma-4", "gemma4", "gemma-3", "qwen4", "qwen3.8", "qwen3.5", "qwen2.5-vl", "daisyrose", "pixtral", "fastvlm", "minicpm-v", "smolvlm", "llava", "internvl", "glm-4v"].contains(where: l.contains)
            || (l.contains("inkling-2") && [DiscoveredLocalModel.ServerKind.splash, .mlxServe, .lmStudio].contains(server))
        let tools = ["qwen", "daisyrose", "inkling", "llama3", "llama-3", "llama4", "mistral", "devstral", "codestral", "deepseek", "gemma-4", "gemma4", "glm", "nemotron", "gpt-oss", "command-r", "hermes", "kimi", "minimax", "bonsai", "kolibri"].contains(where: l.contains)
        return LocalModelCapabilities(images: !textOnly && vision, tools: !textOnly && tools, streaming: true, reasoningEffort: ["inkling", "qwen4", "qwen3", "deepseek-r1", "daisyrose", "gpt-oss"].contains(where: l.contains))
    }

    private static func statusSortOrder(_ s: TestedModelRecord.QualificationStatus) -> Int {
        switch s { case .verifiedDefault: 0; case .verifiedAlternative: 1; case .evaluationCandidate: 2; case .experimentalEngine: 3 }
    }
}
