import CloakFFI
import Foundation

public enum LocalModelRole: String, CaseIterable, Identifiable, Codable, Sendable {
    case everyday, fastSmall, codingTools, science, specialist
    public var id: Self { self }
    public init(from decoder: any Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        if raw == "moreModels" {
            self = .specialist
            return
        }
        guard let matched = Self(rawValue: raw) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unknown LocalModelRole '\(raw)'"))
        }
        self = matched
    }
    public var title: String { meta.0 }
    public var subtitle: String { meta.1 }
    public var symbol: String { meta.2 }

    private var meta: (String, String, String) {
        switch self {
        case .everyday: ("Everyday", "Daily chat, writing, summaries, and local document assistance", "sparkles")
        case .fastSmall: ("Fast & small", "Quick replies, extraction, and tight-memory Macs (8–16 GB)", "bolt")
        case .codingTools: ("Coding & tools", "Multi-step coding, debugging, and Connected Apps (Cloak Incognito)", "chevron.left.forwardslash.chevron.right")
        case .science: ("Science", "Metal-accelerated local scientific inference keeping sequences & data on your Mac", "atom")
        case .specialist: ("More models…", "Community variants, high-RAM specialists, and experimental engines", "flask")
        }
    }
}

public enum LocalModelCategory: String, CaseIterable, Identifiable, Codable, Sendable {
    case fastDecisions, everydayAgentic, smarterSlower, scientific, uncensoredAbliterated
    public var id: Self { self }
    public var title: String {
        switch self {
        case .fastDecisions: "Fast Decisions"
        case .everydayAgentic: "Everyday, Agentic"
        case .smarterSlower: "Smarter, Slower"
        case .scientific: "Scientific"
        case .uncensoredAbliterated: "Uncensored / Abliterated"
        }
    }
    public var subtitle: String {
        switch self {
        case .fastDecisions: "Fast routing, tool selection, triage, decision models, and compact helpers."
        case .everydayAgentic: "Daily-driver chat, coding, tool calling, multimodal vision, and specialist models."
        case .smarterSlower: "Frontier high-memory reasoning and large coding models that trade speed for depth."
        case .scientific: "Local biology, protein dynamics, sequence embeddings, and biomedical literature models."
        case .uncensoredAbliterated:
            "Opt-in refusal-removed and abliterated models (plus built-in models with an optional "
                + "Unfiltered LoRA) for research and red-teaming."
        }
    }
    public var symbol: String {
        switch self {
        case .fastDecisions: "bolt"
        case .everydayAgentic: "sparkles"
        case .smarterSlower: "brain.head.profile"
        case .scientific: "atom"
        case .uncensoredAbliterated: "shield.slash"
        }
    }
}

public struct LocalModelCapabilities: Equatable, Hashable, Codable, Sendable {
    public let images: Bool, video: Bool, tools: Bool, streaming: Bool, reasoningEffort: Bool, decision: Bool
    public init(
        images: Bool = false, video: Bool = false, tools: Bool = false,
        streaming: Bool = true, reasoningEffort: Bool = false, decision: Bool = false
    ) {
        self.images = images
        self.video = video
        self.tools = tools
        self.streaming = streaming
        self.reasoningEffort = reasoningEffort
        self.decision = decision
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        images = try c.decodeIfPresent(Bool.self, forKey: .images) ?? false
        video = try c.decodeIfPresent(Bool.self, forKey: .video) ?? false
        tools = try c.decodeIfPresent(Bool.self, forKey: .tools) ?? false
        streaming = try c.decodeIfPresent(Bool.self, forKey: .streaming) ?? false
        reasoningEffort = try c.decodeIfPresent(Bool.self, forKey: .reasoningEffort) ?? false
        decision = try c.decodeIfPresent(Bool.self, forKey: .decision) ?? false
    }
    public var badges: [String] {
        [
            images ? "Photos" : nil,
            video ? "Video" : nil,
            tools ? "Coding tools" : nil,
            reasoningEffort ? "Thinking depth" : nil,
            decision ? "Fast Decisions" : nil,
        ].compactMap { $0 }
    }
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

    public let id: String
    public let builtInModelName: String?
    public let name: String
    public let role: LocalModelRole
    public let catalogCategory: LocalModelCategory
    public let usedFor: String
    public let repo: String, revision: String, license: String, engine: String, status: QualificationStatus
    public let downloadGB: Double, workingMemoryGB: Double, testedContextTokens: Int, minMacRAMGiB: Int
    public var recommendedMinChipTier: LocalChipTier = .base
    public let capabilities: LocalModelCapabilities
    public var highlightBadge: String? = nil
    public let evidence: String

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        builtInModelName = try c.decodeIfPresent(String.self, forKey: .builtInModelName)
        name = try c.decode(String.self, forKey: .name)
        role = try c.decode(LocalModelRole.self, forKey: .role)
        let decodedCategory = try c.decodeIfPresent(LocalModelCategory.self, forKey: .catalogCategory)
        catalogCategory = decodedCategory ?? Self.inferredCategory(id: id, role: role)
        usedFor = try c.decode(String.self, forKey: .usedFor)
        repo = try c.decode(String.self, forKey: .repo)
        revision = try c.decode(String.self, forKey: .revision)
        license = try c.decode(String.self, forKey: .license)
        engine = try c.decode(String.self, forKey: .engine)
        status = try c.decode(QualificationStatus.self, forKey: .status)
        downloadGB = try c.decode(Double.self, forKey: .downloadGB)
        workingMemoryGB = try c.decode(Double.self, forKey: .workingMemoryGB)
        testedContextTokens = try c.decode(Int.self, forKey: .testedContextTokens)
        minMacRAMGiB = try c.decode(Int.self, forKey: .minMacRAMGiB)
        recommendedMinChipTier = try c.decodeIfPresent(LocalChipTier.self, forKey: .recommendedMinChipTier) ?? .base
        capabilities = try c.decode(LocalModelCapabilities.self, forKey: .capabilities)
        highlightBadge = try c.decodeIfPresent(String.self, forKey: .highlightBadge)
        evidence = try c.decode(String.self, forKey: .evidence)
    }

    private static func inferredCategory(id: String, role: LocalModelRole) -> LocalModelCategory {
        if role == .science { return .scientific }
        let low = id.lowercased()
        if low.contains("abliterated") || low.contains("uncensored") || low.contains("unbound") { return .uncensoredAbliterated }
        if role == .fastSmall || low.contains("nemotron-3.5-decision") { return .fastDecisions }
        if low.contains("deepseek-v41-flash") || low.contains("flash-next") || low.contains("kolibri") { return .smarterSlower }
        return .everydayAgentic
    }

    public var isExternalDecisionRuntime: Bool {
        id == "nvidia-nemotron-3.5-decision-8b-nvfp4"
            || engine.localizedCaseInsensitiveContains("vLLM")
            || engine.localizedCaseInsensitiveContains("SGLang")
    }

    public var repositoryURL: URL? { URL(string: "https://huggingface.co/\(repo)") }
    public var resourceSummary: String {
        let dl = downloadGB < 1.0 ? String(format: "%.0f MB", downloadGB * 1000) : String(format: "%.1f GB", downloadGB)
        let ram = workingMemoryGB < downloadGB ? String(format: "%.1f GB RAM (SSD n-gram)", workingMemoryGB) : String(format: "%.1f GB RAM", workingMemoryGB)
        if testedContextTokens > 0 {
            let ctx = testedContextTokens >= 1000 ? "\(testedContextTokens / 1000)K ctx" : "\(testedContextTokens) ctx"
            return "\(dl) download · ~\(ram) · \(ctx)"
        }
        return "\(dl) download · ~\(ram) · \(engine)"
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
    public static func category(forBuiltInModelName modelName: String) -> LocalModelCategory {
        builtInRecord(for: modelName)?.catalogCategory ?? .everydayAgentic
    }
    public static func records(for category: LocalModelCategory) -> [TestedModelRecord] {
        records.filter { $0.catalogCategory == category }
    }
    public static var externalDecisionRecord: TestedModelRecord? {
        records.first { $0.id == "nvidia-nemotron-3.5-decision-8b-nvfp4" }
    }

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
        case .fastSmall, .science, .specialist: return c.first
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
        case 192..<256:
            "192 GB tier: fits built-in Qwen 3.8 Flash Next 4M (best local coding model) and "
                + "594B/17B-active Inkling 2 Small alongside Everyday models with generous context "
                + "and Darkbloom headroom."
        default:
            "256 GB+ tier: fits built-in Qwen 3.8 Flash Next 4M (best local coding model) and "
                + "594B/17B-active Inkling 2 Small alongside Everyday models; opt-in OrcaRouter "
                + "DeepSeek V4.1 Flash 1214 Abliterated MLX (\(memoryGiB >= 512 ? "4-bit / 3-bit" : "2-bit")) "
                + "is listed under Uncensored / Abliterated."
        }
    }

    public static func externalCapabilities(
        server: DiscoveredLocalModel.ServerKind,
        modelID: String,
        discoveredSupportsVideo: Bool? = nil
    ) -> LocalModelCapabilities {
        if server == .mlxExl3 {
            // mlx-exl3 preview server is text-only (no vision, audio, tools, or response_format).
            return LocalModelCapabilities(images: false, video: false, tools: false, streaming: true, reasoningEffort: false)
        }
        if server == .museInference {
            return LocalModelCapabilities(images: true, video: true, tools: false, streaming: true, reasoningEffort: true)
        }
        let l = modelID.lowercased(), textOnly = ["aion", "coder-only", "text-only", "embed", "rerank"].contains(where: l.contains)
        let visionTokens = [
            "-vl", "_vl", "vision", "vlm", "gemma-4", "gemma4", "gemma-3", "qwen4", "qwen3.8",
            "qwen3.5", "qwen2.5-vl", "daisyrose", "pixtral", "fastvlm", "minicpm-v", "smolvlm",
            "llava", "internvl", "glm-4v", "muse-glimmer", "glimmer", "nemochonk",
        ]
        let vision = visionTokens.contains(where: l.contains)
            || (l.contains("inkling-2") && [DiscoveredLocalModel.ServerKind.splash, .mlxServe, .omlx, .lmStudio].contains(server))
        let video = server == .omlx && (discoveredSupportsVideo ?? false) && !textOnly
            && ["muse-glimmer", "glimmer", "qwen4", "qwen3.8", "qwen3.6", "qwen3.5"].contains(where: l.contains)
        let toolTokens = [
            "qwen", "daisyrose", "inkling", "llama3", "llama-3", "llama4", "mistral", "devstral",
            "codestral", "deepseek", "gemma-4", "gemma4", "glm", "nemotron", "gpt-oss",
            "command-r", "hermes", "kimi", "minimax", "bonsai", "kolibri", "nemochonk",
        ]
        let reasoningTokens = [
            "inkling", "qwen4", "qwen3", "deepseek-r1", "deepseek-v4", "deepseek_v4",
            "daisyrose", "gpt-oss", "glimmer", "nemochonk",
        ]
        let tools = toolTokens.contains(where: l.contains)
        return LocalModelCapabilities(
            images: !textOnly && vision,
            video: video,
            tools: !textOnly && tools,
            streaming: true,
            reasoningEffort: reasoningTokens.contains(where: l.contains)
        )
    }

    private static func statusSortOrder(_ s: TestedModelRecord.QualificationStatus) -> Int {
        switch s { case .verifiedDefault: 0; case .verifiedAlternative: 1; case .evaluationCandidate: 2; case .experimentalEngine: 3 }
    }
}
