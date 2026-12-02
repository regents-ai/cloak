import Foundation

/// Plain-English everyday job role used to organize Cloak's local model picker.
/// Users pick by what they want to do; quantization and runtime sit underneath.
public enum LocalModelRole: String, CaseIterable, Identifiable, Codable, Sendable {
    case everyday
    case fastSmall
    case codingTools
    case specialist

    public var id: Self { self }

    public var title: String {
        switch self {
        case .everyday: "Everyday"
        case .fastSmall: "Fast & small"
        case .codingTools: "Coding & tools"
        case .specialist: "More models…"
        }
    }

    public var subtitle: String {
        switch self {
        case .everyday: "Daily chat, writing, summaries, and local document assistance"
        case .fastSmall: "Quick replies, extraction, and tight-memory Macs (8–16 GB)"
        case .codingTools: "Multi-step coding, debugging, and Connected Apps (CloakDoor)"
        case .specialist: "Community variants, high-RAM specialists, and experimental engines"
        }
    }

    public var symbol: String {
        switch self {
        case .everyday: "sparkles"
        case .fastSmall: "bolt"
        case .codingTools: "chevron.left.forwardslash.chevron.right"
        case .specialist: "flask"
        }
    }
}

/// Verified end-to-end capabilities through the *complete* Cloak integration path.
/// A `Photos` or `Coding tools` badge is only shown when the active engine actually
/// delivers raw image bytes or structured tool calls end-to-end.
public struct LocalModelCapabilities: Equatable, Hashable, Codable, Sendable {
    public let images: Bool
    public let tools: Bool
    public let streaming: Bool
    public let reasoningEffort: Bool

    public init(
        images: Bool = false,
        tools: Bool = false,
        streaming: Bool = true,
        reasoningEffort: Bool = false
    ) {
        self.images = images
        self.tools = tools
        self.streaming = streaming
        self.reasoningEffort = reasoningEffort
    }

    /// Plain-English capability pills derived strictly from verified booleans.
    public var badges: [String] {
        var out: [String] = []
        if images { out.append("Photos") }
        if tools { out.append("Coding tools") }
        if reasoningEffort { out.append("Thinking depth") }
        return out
    }
}

/// Apple Silicon memory-bandwidth tier used to avoid recommending bandwidth-bound
/// dense 27B+ checkpoints on Base/Pro chips when a sparse MoE or ternary model runs 3–5× faster.
public enum LocalChipTier: Int, Comparable, Codable, Sendable {
    case base = 0
    case pro = 1
    case max = 2
    case ultra = 3

    public static func < (lhs: Self, rhs: Self) -> Bool {
        lhs.rawValue < rhs.rawValue
    }
}

/// Structured, evidence-backed record for a local model package in Cloak's catalog.
/// Keeps download size, working memory, and tested context strictly separate so users
/// never mistake a checkpoint file size for total RAM usage or advertised max context.
public struct TestedModelRecord: Identifiable, Equatable, Codable, Sendable {
    public enum QualificationStatus: String, Equatable, Codable, Sendable {
        case verifiedDefault
        case verifiedAlternative
        case evaluationCandidate
        case experimentalEngine

        public var badge: String {
            switch self {
            case .verifiedDefault: "Recommended"
            case .verifiedAlternative: "Verified"
            case .evaluationCandidate: "Eval candidate"
            case .experimentalEngine: "Experimental"
            }
        }
    }

    public let id: String
    /// Matches `Manifest.Model.name` when directly downloadable inside Cloak today.
    public let builtInModelName: String?
    public let name: String
    public let role: LocalModelRole
    public let usedFor: String
    public let repo: String
    public let revision: String
    public let license: String
    public let engine: String
    public let status: QualificationStatus
    /// On-disk weight download size in GB.
    public let downloadGB: Double
    /// Expected working memory in GB (weights + KV cache + runtime buffers at `testedContextTokens`).
    public let workingMemoryGB: Double
    /// Context length actually allocated and tested inside Cloak (not the paper's max window).
    public let testedContextTokens: Int
    /// Conservative minimum unified memory tier in GiB for comfortable macOS coexistence.
    public let minMacRAMGiB: Int
    /// Minimum Apple Silicon bandwidth tier for responsive decode (e.g. `.max` for dense 27B+).
    public let recommendedMinChipTier: LocalChipTier
    public let capabilities: LocalModelCapabilities
    /// Optional standout highlight pill shown in Local Models and Chat pickers (e.g. "Best local coding model").
    public let highlightBadge: String?
    /// Concise evidence summary or the exact runtime/qualification gate before promotion.
    public let evidence: String

    public init(
        id: String,
        builtInModelName: String?,
        name: String,
        role: LocalModelRole,
        usedFor: String,
        repo: String,
        revision: String,
        license: String,
        engine: String,
        status: QualificationStatus,
        downloadGB: Double,
        workingMemoryGB: Double,
        testedContextTokens: Int,
        minMacRAMGiB: Int,
        recommendedMinChipTier: LocalChipTier = .base,
        capabilities: LocalModelCapabilities,
        highlightBadge: String? = nil,
        evidence: String
    ) {
        self.id = id
        self.builtInModelName = builtInModelName
        self.name = name
        self.role = role
        self.usedFor = usedFor
        self.repo = repo
        self.revision = revision
        self.license = license
        self.engine = engine
        self.status = status
        self.downloadGB = downloadGB
        self.workingMemoryGB = workingMemoryGB
        self.testedContextTokens = testedContextTokens
        self.minMacRAMGiB = minMacRAMGiB
        self.recommendedMinChipTier = recommendedMinChipTier
        self.capabilities = capabilities
        self.highlightBadge = highlightBadge
        self.evidence = evidence
    }

    public var repositoryURL: URL? {
        URL(string: "https://huggingface.co/\(repo)")
    }

    /// Formatted resource line separating download size, working memory, and tested context.
    public var resourceSummary: String {
        let dl = downloadGB < 1.0
            ? String(format: "%.0f MB", downloadGB * 1000)
            : String(format: "%.1f GB", downloadGB)
        let ram = workingMemoryGB < downloadGB
            ? String(format: "%.1f GB RAM (SSD n-gram)", workingMemoryGB)
            : String(format: "%.1f GB RAM", workingMemoryGB)
        let ctx = testedContextTokens >= 1000
            ? "\(testedContextTokens / 1000)K ctx"
            : "\(testedContextTokens) ctx"
        return "\(dl) download · ~\(ram) · \(ctx)"
    }

    public func fits(memoryGiB: Int) -> Bool {
        memoryGiB >= minMacRAMGiB
    }

    public func runsComfortably(memoryGiB: Int, chipTier: LocalChipTier) -> Bool {
        fits(memoryGiB: memoryGiB) && chipTier >= recommendedMinChipTier
    }

    public func bandwidthNote(chipTier: LocalChipTier) -> String? {
        guard chipTier < recommendedMinChipTier else { return nil }
        switch recommendedMinChipTier {
        case .max: return "Best on Max/Ultra"
        case .ultra: return "Best on Ultra"
        case .pro: return "Best on Pro+"
        case .base: return nil
        }
    }
}

/// Curated, role-based catalog of verified Cloak built-ins and queued evaluation candidates,
/// paired with honest capability detection for external loopback local servers.
public enum LocalModelCatalog {
    /// Honest privacy disclosure shown whenever an external localhost server is selected.
    public static let externalServerBoundaryNote =
        "Detecting a localhost server establishes a local 127.0.0.1 connection, not independent verification of how that external process handles data."

    /// Full evaluation & verified catalog ordered by primary user role.
    public static let records: [TestedModelRecord] = [
        // MARK: Everyday
        TestedModelRecord(
            id: "inkling-mini-jangh2",
            builtInModelName: "inkling-mini-jangh2",
            name: "Inkling 2 Mini (Fast · JANGH2)",
            role: .everyday,
            usedFor: "Everyday chat, writing, summaries, and local document assistance",
            repo: "OsaurusAI/Inkling-2-Mini-JANGH2",
            revision: "4bed4746061177a898320525f4da9aa1a53cde8c",
            license: "Apache-2.0",
            engine: "vmlx-swift (52fdb628)",
            status: .verifiedDefault,
            downloadGB: 10.2,
            workingMemoryGB: 12.9,
            testedContextTokens: 19_456,
            minMacRAMGiB: 16,
            capabilities: LocalModelCapabilities(images: false, tools: true, streaming: true, reasoningEffort: true),
            evidence: "Batch #1 + Tool Calling verified on M4 Max 48 GB: 6/6 suites PASS (tool_calling_roundtrip 2.60 s), 0 loops, 12.91 GB measured peak unified footprint with DSpark MTP (~10.3 GB lean without MTP), RAM-only KV prefix cache. Text-only in current JANGH2 MLX bundle."
        ),
        TestedModelRecord(
            id: "inkling-mini-nano",
            builtInModelName: "inkling-mini-nano",
            name: "Inkling 2 Mini (Full Quality + Vision · DFlash 2)",
            role: .everyday,
            usedFor: "Full-quality NVFP4 chat, native Metal Photos Q&A, CloakDoor tools, and Single-Sync DFlash 2 speed on ≥32 GB Macs",
            repo: "thinkingmachines/Inkling-2-Mini",
            revision: "c9d028302cd0f035fdf8e7e91f089a4ce94d2195",
            license: "Apache-2.0",
            engine: "nanoattention v0.3.4 (Zig + Metal · DFlash 2)",
            status: .verifiedAlternative,
            downloadGB: 20.5,
            workingMemoryGB: 22.0,
            testedContextTokens: 19_456,
            minMacRAMGiB: 32,
            capabilities: LocalModelCapabilities(images: true, tools: true, streaming: true, reasoningEffort: true),
            evidence: "Verified on M4 Max 48 GB with Cloak safe preset (batch=256, d2_gate=false): 127.6 tok/s coding (2.44x DFlash 2, 512/512 greedy parity), 151.2 tok/s JSON, 105.1 tok/s native Metal Photos Q&A (0.34 s TTFT), 125 ms Turn-2 KV-cached TTFT at 8K context, 166-184 tok/s multi-turn tool calling, 4.05 GB peak private footprint (+18 GiB clean mmap cache)."
        ),
        TestedModelRecord(
            id: "inkling-mini-ora-2.6bpw",
            builtInModelName: "inkling-mini-ora-2.6bpw",
            name: "Inkling 2 Mini (Compact + Vision · Ora 2.6bpw)",
            role: .everyday,
            usedFor: "High-accuracy 9.1 GB vision GGUF on ≥16 GB Macs with bundled llama.cpp (native Photos Q&A, no MLX pack) and optional Unfiltered LoRA",
            repo: "oracomputing/Inkling-2-Mini-Ora-GGUF",
            revision: "bb3f8842fbaa865e000796de404d737b604b2728",
            license: "Apache-2.0",
            engine: "llama.cpp (b12858 + libmtmd)",
            status: .verifiedAlternative,
            downloadGB: 9.09,
            workingMemoryGB: 10.2,
            testedContextTokens: 19_456,
            minMacRAMGiB: 16,
            capabilities: LocalModelCapabilities(images: true, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Ora Computing mixed-sensitivity 2.6bpw GGUF (8.45 GB) + BF16 vision projector (642 MB mmproj, 9.09 GB total; 97.9% benchmark accuracy retention vs 95.2% Unsloth UD-IQ2_XXS; +5.8 pp BFCL multi-turn). Runs on Cloak's bundled sandboxed llama.cpp b12858 + libmtmd worker (native Metal NVFP4 + Q2_0 + inkling2v Photos Q&A) with optional 44 MB Unfiltered LoRA."
        ),
        TestedModelRecord(
            id: "inkling-mini-ora-2.4bpw",
            builtInModelName: "inkling-mini-ora-2.4bpw",
            name: "Inkling 2 Mini (Ultra-Compact + Vision · Ora 2.4bpw)",
            role: .everyday,
            usedFor: "Smallest 8.4 GB vision Inkling 2 Mini GGUF for tight 16 GB Macs keeping maximum RAM headroom with native Photos Q&A",
            repo: "oracomputing/Inkling-2-Mini-Ora-GGUF",
            revision: "bb3f8842fbaa865e000796de404d737b604b2728",
            license: "Apache-2.0",
            engine: "llama.cpp (b12858 + libmtmd)",
            status: .verifiedAlternative,
            downloadGB: 8.41,
            workingMemoryGB: 9.5,
            testedContextTokens: 19_456,
            minMacRAMGiB: 16,
            capabilities: LocalModelCapabilities(images: true, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Ora Computing 2.4bpw GGUF (7.76 GB) + BF16 vision projector (642 MB mmproj, 8.41 GB total; 96.3% benchmark accuracy retention vs 93.2% Unsloth UD-IQ1_S). Runs on Cloak's bundled sandboxed llama.cpp b12858 + libmtmd worker with native Metal Photos Q&A and optional 44 MB Unfiltered LoRA."
        ),
        TestedModelRecord(
            id: "inkling-mini-ud-q3-gguf",
            builtInModelName: "inkling-mini-ud-q3-gguf",
            name: "Inkling 2 Mini (24 GB · GGUF)",
            role: .everyday,
            usedFor: "Mid-tier llama.cpp fallback with optional Unfiltered LoRA support",
            repo: "unsloth/Inkling-2-Mini-GGUF",
            revision: "45fd08764f2b0bf16b03a5483a80e5c7aaec8772",
            license: "Apache-2.0",
            engine: "llama.cpp (b12858)",
            status: .verifiedAlternative,
            downloadGB: 13.6,
            workingMemoryGB: 15.2,
            testedContextTokens: 19_456,
            minMacRAMGiB: 24,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Dynamic UD-Q3_K_XL GGUF on Cloak's sandboxed llama.cpp worker (PR #32704 loop-pass scale fix). Supports optional 44 MB Unfiltered LoRA."
        ),
        TestedModelRecord(
            id: "inkling-mini-prime",
            builtInModelName: nil,
            name: "Inkling 2 Mini Prime",
            role: .everyday,
            usedFor: "First Everyday upgrade candidate — shorter thinking with stock refusal behavior",
            repo: "nokeepai/Inkling-2-Mini-Prime",
            revision: "pending-pin-v1.1",
            license: "Apache-2.0",
            engine: "llama.cpp / vmlx-swift",
            status: .evaluationCandidate,
            downloadGB: 10.5,
            workingMemoryGB: 11.5,
            testedContextTokens: 19_456,
            minMacRAMGiB: 16,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Author SGLang eval cut median reasoning tokens 318 → 174 while preserving stock refusal behavior. Needs pinned macOS head-to-head eval inside Cloak; retains reasoning budgets and stall recovery."
        ),
        TestedModelRecord(
            id: "ternary-bonsai-2.5-27b",
            builtInModelName: nil,
            name: "Ternary Bonsai 2.5 27B",
            role: .everyday,
            usedFor: "Memory-efficient 27B assistant challenger for 16–24 GB Macs",
            repo: "prism-ml/Ternary-Bonsai-2.5-27B-GGUF",
            revision: "pending-q2-eval",
            license: "Apache-2.0",
            engine: "llama.cpp (Q2_0 + Hadamard)",
            status: .evaluationCandidate,
            downloadGB: 7.7,
            workingMemoryGB: 11.0,
            testedContextTokens: 16_384,
            minMacRAMGiB: 16,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: false),
            evidence: "7.67 GB GGUF / 8.86 GB multimodal MLX download (working RAM is higher). Evaluate on Cloak's llama.cpp path first after confirming Q2_0 Hadamard transform compatibility."
        ),

        // MARK: Fast & small
        TestedModelRecord(
            id: "qwen35-4b-vmlx",
            builtInModelName: "qwen35-4b-vmlx",
            name: "Qwen 3.5 4B (Fast + Vision)",
            role: .fastSmall,
            usedFor: "Quick replies, summaries, built-in Photos Q&A, and 8 GB+ Macs",
            repo: "mlx-community/Qwen3.5-4B-MLX-4bit",
            revision: "32f3e8ecf65426fc3306969496342d504bfa13f3",
            license: "Apache-2.0",
            engine: "vmlx-swift (52fdb628 · MLXVLM)",
            status: .verifiedDefault,
            downloadGB: 3.1,
            workingMemoryGB: 5.0,
            testedContextTokens: 32_768,
            minMacRAMGiB: 8,
            capabilities: LocalModelCapabilities(images: true, tools: true, streaming: true, reasoningEffort: true),
            evidence: "Verified on M4 Max 48 GB: 7/7 suites PASS (2.77 s cold load, 0.19–0.49 s TTFT, 68.9–71.5 tok/s, Photos Q&A 1.85 s, Tool Calling 2.62 s, 0 loops). Unlocks 8 GB Macs and 1-click offline Photos + CloakDoor tools."
        ),
        TestedModelRecord(
            id: "aion-1.0-instruct-2.3b",
            builtInModelName: nil,
            name: "Aion 1.0 Instruct 2.3B",
            role: .fastSmall,
            usedFor: "Ultra-lightweight 2.3B text challenger once runtime arch lands",
            repo: "microsoft/Aion-1.0-Instruct-2.3B",
            revision: "28902cbfd9f4",
            license: "MIT",
            engine: "llama.cpp / vmlx-swift (aion arch pending)",
            status: .evaluationCandidate,
            downloadGB: 1.6,
            workingMemoryGB: 2.8,
            testedContextTokens: 32_768,
            minMacRAMGiB: 8,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: false),
            evidence: "2.29B MIT-licensed text model with 32K context. Requires upstream `aion` / `aion_instruct` architecture support (not yet in llama.cpp b12858 or vmlx-swift 52fdb628)."
        ),

        // MARK: Coding & tools
        TestedModelRecord(
            id: "qwen38-flash-next-jang2l",
            builtInModelName: "qwen38-flash-next-jang2l",
            name: "Qwen 3.8 Flash Next (64 GB+)",
            role: .codingTools,
            usedFor: "Best local coding model — 181B MoE (6B active) with SSD-streamed n-gram table, Photos Q&A, native MTP, and CloakDoor tools on ≥64 GB Macs",
            repo: "OsaurusAI/Qwen3.8-Flash-Next-JANG_2L",
            revision: "c58e138449a3cd1afc3f5511e8a88f75ecb47040",
            license: "qwen-community-1.0",
            engine: "vmlx-swift (52fdb628 · MLXVLM + MTP)",
            status: .verifiedDefault,
            downloadGB: 70.5,
            workingMemoryGB: 48.0,
            testedContextTokens: 32_768,
            minMacRAMGiB: 64,
            recommendedMinChipTier: .base,
            capabilities: LocalModelCapabilities(images: true, tools: true, streaming: true, reasoningEffort: true),
            highlightBadge: "Best local coding model",
            evidence: "Best local coding model for ≥64 GB Macs: 181B MoE (6B active) + 51B file-backed PLE n-gram table opened read-only via pread. OsaurusAI JANG_2L (88.2% top-1, 70.5 GB on disk, ~48 GB resident RAM) with full vision tower (499 visual tensors), Qwen-XML tool calling, and bundled native MTP proposal head (depth 3)."
        ),
        TestedModelRecord(
            id: "qwen38-flash-next-jang4m",
            builtInModelName: "qwen38-flash-next-jang4m",
            name: "Qwen 3.8 Flash Next 4M (128 GB+)",
            role: .codingTools,
            usedFor: "Best local coding model (higher-precision 4M tier) — 181B MoE (6B active) with Photos Q&A, native MTP, and CloakDoor tools on ≥128 GB Macs",
            repo: "JANGQ-AI/Qwen3.8-Flash-Next-JANG_4M",
            revision: "94ce0e3e868dc8c54c9a0eeca435bea3889d9d0d",
            license: "qwen-community-1.0",
            engine: "vmlx-swift (52fdb628 · MLXVLM + MTP)",
            status: .verifiedDefault,
            downloadGB: 103.5,
            workingMemoryGB: 73.0,
            testedContextTokens: 32_768,
            minMacRAMGiB: 128,
            recommendedMinChipTier: .max,
            capabilities: LocalModelCapabilities(images: true, tools: true, streaming: true, reasoningEffort: true),
            highlightBadge: "Best local coding model",
            evidence: "Higher-precision 4M tier of the best local coding model for ≥128 GB Max/Ultra Macs: 181B MoE (6B active) + 51B file-backed PLE n-gram table opened read-only via pread. JANGQ-AI JANG_4M (94.4% top-1, 103.5 GB on disk, ~73 GB resident RAM) with full vision tower (499 visual tensors), Qwen-XML tool calling, and bundled native MTP proposal head."
        ),
        TestedModelRecord(
            id: "qwen38-27b-vmlx",
            builtInModelName: "qwen38-27b-vmlx",
            name: "Qwen 3.8 27B (Coding + Vision)",
            role: .codingTools,
            usedFor: "Flagship built-in coding, tool calling, and Photos Q&A on ≥36 GB Max/Ultra Macs",
            repo: "lmstudio-community/Qwen3.8-27B-MLX-4bit",
            revision: "6067b15cf581666a4aecf6af3afaba4bb5efc20c",
            license: "Apache-2.0",
            engine: "vmlx-swift (52fdb628 · MLXVLM)",
            status: .verifiedDefault,
            downloadGB: 16.1,
            workingMemoryGB: 26.9,
            testedContextTokens: 32_768,
            minMacRAMGiB: 36,
            recommendedMinChipTier: .max,
            capabilities: LocalModelCapabilities(images: true, tools: true, streaming: true, reasoningEffort: true),
            evidence: "Head-to-head winner on M4 Max 48 GB (won 6/8 metrics vs DaisyRose-27B): 7/7 suites PASS (9.85 s cold load, 14.1–14.8 tok/s, 26.89 GB peak footprint, Photos Q&A 1.42 s, Tool Calling 14.72 s, 0 loops)."
        ),
        TestedModelRecord(
            id: "inkling-mini-nvfp4-gguf",
            builtInModelName: "inkling-mini-nvfp4-gguf",
            name: "Inkling 2 Mini (Full Quality · NVFP4)",
            role: .codingTools,
            usedFor: "Higher-precision built-in coding & reasoning on ≥32 GB Macs",
            repo: "Xylolabs/Inkling-2-Mini-GGUF",
            revision: "5535fb27f7d218d871095d344f144671ef9aa7db",
            license: "Apache-2.0",
            engine: "llama.cpp (b12858)",
            status: .verifiedAlternative,
            downloadGB: 17.6,
            workingMemoryGB: 19.4,
            testedContextTokens: 19_456,
            minMacRAMGiB: 32,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Native NVFP4-Q8_0 GGUF preserving native NVFP4 experts without double-quantization loss on ≥32 GB Macs."
        ),
        TestedModelRecord(
            id: "qwen3.6-35b-a3b",
            builtInModelName: nil,
            name: "Qwen3.6-35B-A3B (Fast MoE)",
            role: .codingTools,
            usedFor: "Ultra-fast sparse MoE (3B active) coding & vision for ≥32 GB Base/Pro/Max Macs",
            repo: "mlx-community/Qwen3.6-35B-A3B-4bit",
            revision: "pending-pin",
            license: "Apache-2.0",
            engine: "Splash / mlx-serve",
            status: .evaluationCandidate,
            downloadGB: 20.0,
            workingMemoryGB: 22.0,
            testedContextTokens: 32_768,
            minMacRAMGiB: 32,
            recommendedMinChipTier: .base,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Measured on M4 Max 48 GB: 180 tok/s on mlx-serve and 261 tok/s BS=1 / 519 tok/s BS=4 on Splash 1.7.3 (18.4 GB RSS). Sparse 3B-active MoE stays snappy even on 32 GB Base/Pro Macs."
        ),
        TestedModelRecord(
            id: "daisyrose-27b",
            builtInModelName: nil,
            name: "DaisyRose-27B",
            role: .codingTools,
            usedFor: "RL coding & multi-step agent alternative to Qwen 3.8 27B",
            repo: "mlx-community/DaisyRose-27B-4bit",
            revision: "895983ea8d4244e855f6fbde2c3fa8261af202ef",
            license: "Apache-2.0",
            engine: "vmlx-swift (52fdb628 · MLXVLM)",
            status: .evaluationCandidate,
            downloadGB: 16.1,
            workingMemoryGB: 26.7,
            testedContextTokens: 32_768,
            minMacRAMGiB: 36,
            recommendedMinChipTier: .max,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Measured on M4 Max 48 GB: 7/7 suites PASS (10.77 s load, 13.2–14.5 tok/s, 26.70 GB peak, Photos 1.65 s, Tools 15.04 s, 0 loops). Tighter coding answer (14.26 s vs 16.51 s), trailed Qwen 3.8 27B on 6/8 speed metrics."
        ),
        TestedModelRecord(
            id: "qwen3.8-27b-super-adapter",
            builtInModelName: nil,
            name: "Qwen3.8-27B Super-Adapter",
            role: .codingTools,
            usedFor: "App-specific adapter for pi, Hermes Agent, and OpenCode workflows",
            repo: "harness-hub/Qwen3.8-27B-super-adapter-GGUF",
            revision: "pending-gguf-eval",
            license: "Apache-2.0",
            engine: "llama.cpp (requires Qwen3.8-27B Q8 base)",
            status: .evaluationCandidate,
            downloadGB: 0.96,
            workingMemoryGB: 31.0,
            testedContextTokens: 32_768,
            minMacRAMGiB: 48,
            recommendedMinChipTier: .max,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: false),
            evidence: "956 MB adapter only (needs base model; authors recommend Q8). Published scores used BF16/vLLM — needs CloakDoor OpenCode/pi validation on llama.cpp."
        ),

        // MARK: More models… (specialists, community variants, experimental acceleration)
        TestedModelRecord(
            id: "inkling-mini-cyber-iq4",
            builtInModelName: "inkling-mini-cyber-iq4",
            name: "Inkling 2 Mini Cyber (Security + Vision · IQ4_NL)",
            role: .specialist,
            usedFor: "Authorized cybersecurity research, vulnerability analysis, CVE→CWE triage, detection engineering, and Photos Q&A on ≥32 GB Macs",
            repo: "sergiogmn/Inkling-2-Mini-Cyber-GGUF",
            revision: "927509d8d084d9fd5db8fea347e66c67635c8ce5",
            license: "Apache-2.0",
            engine: "llama.cpp (b12858 + libmtmd)",
            status: .verifiedAlternative,
            downloadGB: 18.27,
            workingMemoryGB: 20.2,
            testedContextTokens: 19_456,
            minMacRAMGiB: 32,
            capabilities: LocalModelCapabilities(images: true, tools: false, streaming: true, reasoningEffort: true),
            highlightBadge: "Cybersecurity & CTI",
            evidence: "Opt-in authorized cybersecurity specialist (17.63 GB IQ4_NL + 639 MB F16 mmproj, 0.0065% surgical 20-tensor Q8_0 LoRA splice with zero runtime hooks). Benchmarked at 92.8% CyberMetric-500, 74.0% CTIBench MCQ, 66.0% CTIBench CVE→CWE, 0/104 harmless over-refusal, and 5/5 Pi Agentic Bench; thinking mode (medium) recommended."
        ),
        TestedModelRecord(
            id: "inkling-mini-cyber-q6k",
            builtInModelName: "inkling-mini-cyber-q6k",
            name: "Inkling 2 Mini Cyber (36 GB+ · Q6_K)",
            role: .specialist,
            usedFor: "Higher-precision authorized cybersecurity research, CTI analysis, and Photos Q&A on ≥36 GB Macs",
            repo: "sergiogmn/Inkling-2-Mini-Cyber-GGUF",
            revision: "927509d8d084d9fd5db8fea347e66c67635c8ce5",
            license: "Apache-2.0",
            engine: "llama.cpp (b12858 + libmtmd)",
            status: .verifiedAlternative,
            downloadGB: 25.34,
            workingMemoryGB: 27.5,
            testedContextTokens: 19_456,
            minMacRAMGiB: 36,
            capabilities: LocalModelCapabilities(images: true, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Higher-precision Q6_K tier (24.70 GB Q6_K + 639 MB F16 mmproj) sharing the exact same 20 spliced Q8_0 attention matrices as IQ4_NL with higher-precision MoE experts on Cloak's bundled sandboxed llama.cpp b12858 + libmtmd worker."
        ),
        TestedModelRecord(
            id: "inkling-mini-unbound",
            builtInModelName: nil,
            name: "Inkling 2 Mini Unbound",
            role: .specialist,
            usedFor: "Opt-in community variant with altered refusal behavior",
            repo: "nokeepai/Inkling-2-Mini-Unbound",
            revision: "pending-pin-v3.1",
            license: "Apache-2.0",
            engine: "llama.cpp",
            status: .evaluationCandidate,
            downloadGB: 10.5,
            workingMemoryGB: 11.5,
            testedContextTokens: 19_456,
            minMacRAMGiB: 16,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true),
            evidence: "Deliberately opt-in community variant kept separate from Prime so users get efficiency gains without mandatory behavioral changes."
        ),
        TestedModelRecord(
            id: "inkling-mini-exl3",
            builtInModelName: nil,
            name: "Inkling 2 Mini EXL3 (Experimental)",
            role: .specialist,
            usedFor: "Experimental high-speed acceleration with bundled DFlash2 drafter",
            repo: "grantoverton/Inkling-2-Mini-EXL3",
            revision: "522bdd770c0f152e89ef1f684b6a7936f9ac7890",
            license: "Apache-2.0",
            engine: "TensorFold (PR #5610 fork)",
            status: .experimentalEngine,
            downloadGB: 10.1,
            workingMemoryGB: 13.5,
            testedContextTokens: 19_456,
            minMacRAMGiB: 24,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true),
            evidence: "10.10 GB package + DFlash2 drafter (259.8 tok/s 1-stream code / 154.3 tok/s chat on 64-core M5 Ultra). Requires TensorFold PR #5610 fork; evaluate independently from Prime."
        ),
        TestedModelRecord(
            id: "kolibri-1.1",
            builtInModelName: nil,
            name: "Kolibri 1.1 (64 GB+ Specialist)",
            role: .specialist,
            usedFor: "Long documents and English/German reasoning on 64 GB+ Macs",
            repo: "Aleph-Alpha/Kolibri-1.1-GGUF",
            revision: "pending-llamacpp",
            license: "Aleph Alpha",
            engine: "llama.cpp (upstream pending)",
            status: .evaluationCandidate,
            downloadGB: 40.2,
            workingMemoryGB: 48.0,
            testedContextTokens: 32_768,
            minMacRAMGiB: 64,
            recommendedMinChipTier: .max,
            capabilities: LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: false),
            evidence: "40.2 GB IQ4_XS / 45.5 GB Q4_K_M weights before KV cache & buffers — starts at 64 GB tier once mainstream llama.cpp integration lands."
        ),
    ]

    /// Looks up the tested catalog record for a built-in `models.json` model name.
    public static func builtInRecord(for modelName: String?) -> TestedModelRecord? {
        guard let modelName else { return nil }
        return records.first { $0.builtInModelName == modelName }
    }

    /// Returns all records for a given plain-English role, ranked by:
    /// 1) fits unified RAM, 2) matches chip memory-bandwidth tier, 3) qualification status, 4) working RAM.
    public static func records(
        for role: LocalModelRole,
        memoryGiB: Int,
        chipTier: LocalChipTier = .pro
    ) -> [TestedModelRecord] {
        records
            .filter { $0.role == role }
            .sorted { lhs, rhs in
                let lFits = lhs.fits(memoryGiB: memoryGiB)
                let rFits = rhs.fits(memoryGiB: memoryGiB)
                if lFits != rFits { return lFits && !rFits }
                let lBand = lhs.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier)
                let rBand = rhs.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier)
                if lBand != rBand { return lBand && !rBand }
                let lRank = statusSortOrder(lhs.status)
                let rRank = statusSortOrder(rhs.status)
                if lRank != rRank { return lRank < rRank }
                let lHighlight = lhs.highlightBadge != nil
                let rHighlight = rhs.highlightBadge != nil
                if lHighlight != rHighlight { return lHighlight && !rHighlight }
                if lHighlight && rHighlight {
                    return lhs.workingMemoryGB > rhs.workingMemoryGB
                }
                return lhs.workingMemoryGB < rhs.workingMemoryGB
            }
    }

    /// Best right-sized recommendation for `role` on this Mac's `(memoryGiB, chipTier, chipGeneration)`.
    /// Never recommends an OOM model on 8–24 GB Macs: gracefully steps down to the best fitting tier.
    public static func recommended(
        for role: LocalModelRole,
        memoryGiB: Int,
        chipTier: LocalChipTier = .pro,
        chipGeneration: Int? = nil
    ) -> TestedModelRecord? {
        _ = chipGeneration
        let candidates = records(for: role, memoryGiB: memoryGiB, chipTier: chipTier)
        if let comfortable = candidates.first(where: { $0.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier) }) {
            return comfortable
        }
        if let fitting = candidates.first(where: { $0.fits(memoryGiB: memoryGiB) }) {
            return fitting
        }
        // Smart step-down so 8–24 GB Macs never get an unrunnable recommendation in Everyday or Coding.
        switch role {
        case .everyday:
            return records(for: .fastSmall, memoryGiB: memoryGiB, chipTier: chipTier)
                .first(where: { $0.fits(memoryGiB: memoryGiB) }) ?? candidates.first
        case .codingTools:
            return records(for: .everyday, memoryGiB: memoryGiB, chipTier: chipTier)
                .first(where: { $0.runsComfortably(memoryGiB: memoryGiB, chipTier: chipTier) })
                ?? records(for: .fastSmall, memoryGiB: memoryGiB, chipTier: chipTier)
                .first(where: { $0.fits(memoryGiB: memoryGiB) })
                ?? candidates.first
        case .fastSmall, .specialist:
            return candidates.first
        }
    }

    /// Plain-English hardware recommendation tailored to RAM, chip bandwidth tier, and M-series generation.
    public static func hardwareGuidance(
        memoryGiB: Int,
        chipTier: LocalChipTier = .pro,
        chipGeneration: Int? = nil
    ) -> String {
        let isM1M2 = (chipGeneration ?? 99) <= 2
        let isM5Plus = (chipGeneration ?? 0) >= 5
        switch memoryGiB {
        case ..<12:
            return "8 GB tier: use built-in Qwen 3.5 4B (Fast + Vision) for chat & Photos Q&A plus Apple's on-device speech recognition and PDF reading; use Cloud when you need larger coding models."
        case 12..<20:
            let chipNote = isM1M2 ? " (pure Swift vmlx-swift / llama.cpp on M1/M2)" : ""
            return "16 GB tier: Inkling 2 Mini (Fast) for Everyday and Qwen 3.5 4B for quick Photos Q&A\(chipNote); Bonsai 2.5 is the top memory challenger."
        case 20..<30:
            return "24 GB tier: Inkling 2 Mini (Fast) runs comfortably with DSpark headroom plus Qwen 3.5 4B for Photos Q&A; Bonsai 2.5 & Prime are top evaluation upgrades."
        case 30..<60:
            if chipTier >= .max, memoryGiB >= 36 {
                return "36–48 GB Max tier: Inkling 2 Mini (Fast) for Everyday, Qwen 3.5 4B for quick tasks, and built-in Qwen 3.8 27B (Coding + Vision) with Max memory bandwidth."
            }
            return "32–48 GB Base/Pro tier: Inkling 2 Mini for Everyday, Qwen 3.5 4B for Photos Q&A, and sparse MoE models (Inkling NVFP4 / Qwen3.6-35B-A3B) so coding stays fast on Base/Pro bandwidth."
        case 60..<192:
            let nax = isM5Plus ? " with M5 Neural Accelerator fast prefill" : ""
            let codingPick = memoryGiB >= 128 && chipTier >= .max
                ? "built-in Qwen 3.8 Flash Next 4M (best local coding model)"
                : "built-in Qwen 3.8 Flash Next (best local coding model)"
            return "64–128 GB tier: room for Everyday + \(codingPick), Qwen 3.8 27B, and Darkbloom concurrently\(nax)."
        default:
            return "192 GB+ tier: fits built-in Qwen 3.8 Flash Next 4M (best local coding model) and 594B/17B-active Inkling 2 Small alongside Everyday models with generous context and Darkbloom headroom."
        }
    }

    /// Backwards-compatible RAM-only wrapper for `hardwareGuidance`.
    public static func memoryTierGuidance(memoryGiB: Int) -> String {
        hardwareGuidance(memoryGiB: memoryGiB)
    }

    /// Honest end-to-end capability assessment for an external loopback server model.
    /// OpenAI-compatible loopback servers receive full `tools` JSON via CloakDoor, while
    /// `images` is reported true only for known multimodal architectures/engines (e.g. Splash 1.7.3+
    /// with Inkling/Qwen, or VL/Gemma4/Pixtral/FastVLM models on mlx-serve/LM Studio/Ollama).
    public static func externalCapabilities(
        server: DiscoveredLocalModel.ServerKind,
        modelID: String
    ) -> LocalModelCapabilities {
        let lower = modelID.lowercased()
        let explicitlyTextOnly = lower.contains("aion")
            || lower.contains("coder-only")
            || lower.contains("text-only")
            || lower.contains("embed")
            || lower.contains("rerank")

        let knownVisionFamily = lower.contains("-vl")
            || lower.contains("_vl")
            || lower.contains("vision")
            || lower.contains("vlm")
            || lower.contains("gemma-4")
            || lower.contains("gemma4")
            || lower.contains("gemma-3")
            || lower.contains("qwen3.8")
            || lower.contains("qwen3.5")
            || lower.contains("qwen2.5-vl")
            || lower.contains("daisyrose")
            || lower.contains("pixtral")
            || lower.contains("fastvlm")
            || lower.contains("minicpm-v")
            || lower.contains("smolvlm")
            || lower.contains("llava")
            || lower.contains("internvl")
            || lower.contains("glm-4v")
            || (lower.contains("inkling-2") && (server == .splash || server == .mlxServe || server == .lmStudio))

        let supportsImages = !explicitlyTextOnly && knownVisionFamily
        let knownToolFamily = lower.contains("qwen")
            || lower.contains("daisyrose")
            || lower.contains("inkling")
            || lower.contains("llama3")
            || lower.contains("llama-3")
            || lower.contains("llama4")
            || lower.contains("mistral")
            || lower.contains("devstral")
            || lower.contains("codestral")
            || lower.contains("deepseek")
            || lower.contains("gemma-4")
            || lower.contains("gemma4")
            || lower.contains("glm")
            || lower.contains("nemotron")
            || lower.contains("gpt-oss")
            || lower.contains("command-r")
            || lower.contains("hermes")
            || lower.contains("kimi")
            || lower.contains("minimax")
            || lower.contains("bonsai")
            || lower.contains("kolibri")
        let supportsTools = !explicitlyTextOnly && knownToolFamily
        let supportsReasoning = lower.contains("inkling")
            || lower.contains("qwen3")
            || lower.contains("deepseek-r1")
            || lower.contains("daisyrose")
            || lower.contains("gpt-oss")

        return LocalModelCapabilities(
            images: supportsImages,
            tools: supportsTools,
            streaming: true,
            reasoningEffort: supportsReasoning
        )
    }

    private static func statusSortOrder(_ status: TestedModelRecord.QualificationStatus) -> Int {
        switch status {
        case .verifiedDefault: 0
        case .verifiedAlternative: 1
        case .evaluationCandidate: 2
        case .experimentalEngine: 3
        }
    }
}
