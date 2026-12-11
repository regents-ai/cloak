#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
import CloakChat; import CloakControl; import CloakDoor; import CloakFFI; import CloakSupervisor; import Foundation; import Observation; import SwiftUI

enum BreakUIDatasetMode: String, CaseIterable, Identifiable {
    case off = "Off", demo = "Demo", worst = "Worst case", empty = "Empty", one = "One", huge = "1,000 rows"
    var id: Self { self }
}
enum BreakUIDirection: String, CaseIterable, Identifiable { case ltr = "LTR", rtl = "RTL"; var id: Self { self } }

@MainActor @Observable
final class BreakUIStore {
    static let shared = BreakUIStore()
    private static let modeKey = "sh.regents.cloak.dev.breakUI.mode", dirKey = "sh.regents.cloak.dev.breakUI.dir"
    var mode: BreakUIDatasetMode { didSet { UserDefaults.standard.set(mode.rawValue, forKey: Self.modeKey) } }
    var direction: BreakUIDirection { didSet { UserDefaults.standard.set(direction.rawValue, forKey: Self.dirKey) } }
    var isActive: Bool { mode != .off }
    var layoutDirection: LayoutDirection { direction == .rtl ? .rightToLeft : .leftToRight }
    init() {
        mode = UserDefaults.standard.string(forKey: Self.modeKey).flatMap(BreakUIDatasetMode.init(rawValue:)) ?? .off
        direction = UserDefaults.standard.string(forKey: Self.dirKey).flatMap(BreakUIDirection.init(rawValue:)) ?? .ltr
    }
    private static func decode<T: Decodable>(_ raw: String) -> T? { try? JSONDecoder().decode(T.self, from: Data(raw.utf8)) }
    private static func enc(_ obj: Any) -> String { (try? String(data: JSONSerialization.data(withJSONObject: obj), encoding: .utf8)) ?? "{}" }

    var skills: [SkillCatalogEntryDTO] {
        switch mode {
        case .off, .empty: return []
        case .one: return Self.decode(#"[{"name":"rust-audit","description":"Audit Rust crates","source":"cloak","path":"~/.cloak/skills/rust-audit/SKILL.md","userInvocable":true,"disableModelInvocation":false,"byteLen":1024}]"#) ?? []
        case .demo: return Self.decode(#"[{"name":"rust-audit","description":"Audit Rust safety & clippy","source":"cloak","path":"~/.cloak/skills/rust-audit/SKILL.md","userInvocable":true,"disableModelInvocation":false,"byteLen":2048},{"name":"swift-ui","description":"Review SwiftUI layouts","source":"agents","path":"~/.agents/skills/swift-ui/SKILL.md","userInvocable":true,"disableModelInvocation":false,"byteLen":4096}]"#) ?? []
        case .worst: return Self.decode(#"[{"name":"benachrichtigungseinstellungen-aleksandra-wisniewska-kowalczyk","description":"<script>alert(1)</script> bartholomew.fitzgerald@northwind-industries-holdings.example.com & Đặng Thị Ngọc Hân","source":"hermes-workspace-custom","path":"/Users/bartholomew.fitzgerald/Q3 Board Deck — FINAL (revised) v12 [approved by legal]/SKILL.md","userInvocable":true,"disableModelInvocation":false,"byteLen":32768},{"name":"arabic-rtl-check","description":"نور الهدى عبد الرحمن · 👩🏽‍💻 Priya","source":"agents","path":"~/.agents/skills/arabic-rtl-check/SKILL.md","userInvocable":true,"disableModelInvocation":false,"byteLen":16384}]"#) ?? []
        case .huge: return Self.decode(Self.enc((1...1000).map { ["name": "skill-\($0)-audit", "description": "Skill #\($0)", "source": "cloak", "path": "~/.cloak/skills/s\($0)/SKILL.md", "userInvocable": true, "disableModelInvocation": false, "byteLen": 1024] })) ?? []
        }
    }
    var grounding: LocalGroundingResultDTO? {
        switch mode {
        case .off, .empty: return nil
        case .one: return Self.decode(#"{"injectedSystemBlock":"","loadedSkills":[{"name":"rust-audit","source":"cloak","status":"loaded","sha256Prefix":"a1b2c3d4e5f6","byteLen":1024,"detail":"Loaded 1024 B"}],"loadedAgentsFiles":[{"label":"~/repo/AGENTS.md","sha256Prefix":"9f8e7d6c5b4a","byteLen":2048,"truncated":false,"blockedSecrets":[]}],"estimatedTokens":800}"#)
        case .demo: return Self.decode(#"{"injectedSystemBlock":"","loadedSkills":[{"name":"rust-audit","source":"cloak","status":"loaded","sha256Prefix":"a1b2c3d4e5f6","byteLen":2048,"detail":"Loaded 2048 B"}],"loadedAgentsFiles":[{"label":"~/Documents/cloak/AGENTS.md","sha256Prefix":"112233445566","byteLen":4096,"truncated":false,"blockedSecrets":[]}],"estimatedTokens":1500}"#)
        case .worst, .huge: return Self.decode(#"{"injectedSystemBlock":"","loadedSkills":[{"name":"benachrichtigungseinstellungen-aleksandra-wisniewska-kowalczyk","source":"hermes","status":"loaded","sha256Prefix":"deadbeef0123","byteLen":32768,"detail":"Loaded 32768 B"},{"name":"leaky-prod-credentials-exporter","source":"agents","status":"blocked_secret","sha256Prefix":"cafebabe9876","byteLen":8192,"detail":"Blocked by Privacy Shield: AWS Key, OpenAI Key"},{"name":"over-budget-monorepo-playbook-2026","source":"cloak","status":"budget_exceeded","sha256Prefix":"0123456789ab","byteLen":65536,"detail":"Exceeds skill context budget"}],"loadedAgentsFiles":[{"label":"~/Q3 Board Deck — FINAL (revised) v12 [approved by legal] — Benachrichtigungseinstellungen.AGENTS.md","sha256Prefix":"fedcba987654","byteLen":32768,"truncated":true,"blockedSecrets":["Stripe Secret","Private Key"]}],"estimatedTokens":14200}"#)
        }
    }
    var contextBudget: ContextBudgetReportDTO? {
        switch mode {
        case .off: return nil
        case .empty: return Self.decode(#"{"systemTokens":0,"compactedSummaryTokens":0,"recentTurnsTokens":0,"totalTokens":0,"contextWindow":0,"utilizationPct":0,"shouldAutoCompact":false,"recommendedCompactTurnCount":0}"#)
        case .one: return Self.decode(#"{"systemTokens":200,"compactedSummaryTokens":0,"recentTurnsTokens":1000,"totalTokens":1200,"contextWindow":32768,"utilizationPct":4,"shouldAutoCompact":false,"recommendedCompactTurnCount":1}"#)
        case .demo: return Self.decode(#"{"systemTokens":1200,"compactedSummaryTokens":600,"recentTurnsTokens":24200,"totalTokens":26000,"contextWindow":32768,"utilizationPct":79,"shouldAutoCompact":true,"recommendedCompactTurnCount":6}"#)
        case .worst, .huge: return Self.decode(#"{"systemTokens":14200,"compactedSummaryTokens":9800,"recentTurnsTokens":1180000,"totalTokens":1204000,"contextWindow":1000000,"utilizationPct":142,"shouldAutoCompact":true,"recommendedCompactTurnCount":1284}"#)
        }
    }
    var compaction: (summary: String, count: Int)? {
        switch mode {
        case .off: return nil
        case .empty: return ("(Empty checkpoint)", 0)
        case .one: return ("**Decisions**: Kept Q4_K_M pinned.\n**Facts**: `ChatComposer.swift`", 1)
        case .demo: return ("**Decisions**: Use local MLX Qwen3.5 4B.\n**Files**: `local_ai_power.rs`.", 6)
        case .worst, .huge: return ("**Decisions**: Aleksandra Wiśniewska-Kowalczyk (bartholomew.fitzgerald@northwind-industries-holdings.example.com) · نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya.\nhttps://docs.example.com/a/very/long/unbreakable/url/path/without/any/spaces/at/all/2026/12/09/final-report.json <script>alert(1)</script>\n" + String(repeating: "Verified SHA-256 checkpoint entry. ", count: 24), mode == .huge ? 1000 : 1284)
        }
    }
    var streamingThinkPartial: String? {
        switch mode {
        case .off, .empty: return nil
        case .one: return "<think>\n1"
        case .demo: return "<think>\nChecking quantization fit and KV cache budget before answering..."
        case .worst, .huge: return "<think>\nInspecting bartholomew.fitzgerald@northwind-industries-holdings.example.com & https://docs.example.com/a/very/long/unbreakable/path/without/spaces/2026/12/09/artifact.gguf for نور الهدى عبد الرحمن & 👩🏽‍💻 Priya (<script>alert(1)</script>)..."
        }
    }
    var hardwareBadgeOverride: String? {
        switch mode {
        case .off: return nil
        case .empty: return "Mac · 0 GB RAM · 0 GB Disk Free"
        case .one: return "Apple M4 · 16 GB RAM · 1 GB Disk Free"
        case .demo: return "Apple M4 Max · 48 GB RAM · 128.4 GB Disk Free"
        case .worst, .huge: return "Apple M4 Ultra Workstation — Benachrichtigungseinstellungen · 512 GB RAM · 999,999.9 GB Disk Free"
        }
    }
    var matrixResolution: MachineMatrixResolutionDTO? {
        switch mode {
        case .off: return nil
        case .empty: return Self.decode(#"{"matrixRevision":"","matchedTierId":"","matchedTierLabel":"","platform":"macos","guidance":"","recommendedByRole":{},"recommendedModels":[],"allowedModels":[],"diskConstrainedIds":[]}"#)
        case .one: return Self.decode(#"{"matrixRevision":"2026-12-09.01","matchedTierId":"macos-16gb","matchedTierLabel":"Mac 16 GB","platform":"macos","guidance":"1 model recommended for this Mac.","recommendedByRole":{"everyday":"qwen35-4b"},"recommendedModels":[],"allowedModels":[],"diskConstrainedIds":["qwen38-27b"]}"#)
        case .demo: return Self.decode(#"{"matrixRevision":"2026-12-09.01","matchedTierId":"macos-48gb","matchedTierLabel":"Mac 48 GB Max","platform":"macos","guidance":"Your M4 Max 48 GB runs Inkling 2 Mini and Qwen 3.8 27B natively on Metal.","recommendedByRole":{},"recommendedModels":[],"allowedModels":[],"diskConstrainedIds":[]}"#)
        case .worst, .huge: return Self.decode(#"{"matrixRevision":"2026-12-09.99-rc12-verified-ed25519","matchedTierId":"macos-ultra-512gb","matchedTierLabel":"Mac Studio M4 Ultra 512 GB · Aleksandra Wiśniewska-Kowalczyk","platform":"macos","guidance":"Benachrichtigungseinstellungen — <script>alert(1)</script> نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya · 12 models disk-constrained at bartholomew.fitzgerald@northwind-industries-holdings.example.com across MLX and GGUF runtimes.","recommendedByRole":{},"recommendedModels":[],"allowedModels":[],"diskConstrainedIds":["a","b","c","d","e","f","g","h","i","j","k","l"]}"#)
        }
    }
    var hfSearch: HfSearchResponseDTO? {
        switch mode {
        case .off: return nil
        case .empty: return Self.decode(#"{"query":"qwen","hits":[],"privacyNotice":"Direct HTTPS."}"#)
        case .one: return Self.decode(#"{"query":"qwen","hits":[{"repoId":"unsloth/Qwen3-8B-GGUF","author":"unsloth","downloads":1,"likes":1,"gated":false,"tags":["gguf"],"browserUrl":"https://huggingface.co/unsloth/Qwen3-8B-GGUF"}],"privacyNotice":"Direct HTTPS."}"#)
        case .demo: return Self.decode(#"{"query":"qwen","hits":[{"repoId":"unsloth/Qwen3-8B-GGUF","author":"unsloth","downloads":128400,"likes":842,"gated":false,"tags":["gguf"],"browserUrl":"https://huggingface.co/unsloth/Qwen3-8B-GGUF"},{"repoId":"meta-llama/Llama-4-Scout-GGUF","author":"meta","downloads":94200,"likes":512,"gated":true,"tags":["gguf"],"browserUrl":"https://huggingface.co/meta-llama/Llama-4-Scout-GGUF"}],"privacyNotice":"Direct HTTPS."}"#)
        case .worst: return Self.decode(#"{"query":"qwen","hits":[{"repoId":"bartholomew-fitzgerald-northwind-industries/Qwen3.8-235B-A22B-Instruct-UD-Q4_K_XL-GGUF-FINAL-revised-v12-approved-by-legal","author":"bartholomew","downloads":999999999,"likes":128400,"gated":true,"tags":["gguf"],"browserUrl":"https://huggingface.co/unsloth/Qwen3-8B-GGUF"}],"privacyNotice":"Direct HTTPS."}"#)
        case .huge: return Self.decode(Self.enc(["query": "qwen", "privacyNotice": "Direct HTTPS.", "hits": (1...1000).map { ["repoId": "unsloth/Model-\($0)-GGUF", "author": "unsloth", "downloads": $0 * 1000, "likes": $0, "gated": $0 % 5 == 0, "tags": ["gguf"], "browserUrl": "https://huggingface.co/unsloth/Model-\($0)-GGUF"] }]))
        }
    }
    var hfInspection: (HfRepoInspectionDTO, [QuantParetoRankDTO])? {
        guard mode != .off && mode != .empty else { return nil }
        let isW = mode == .worst || mode == .huge
        let repo = isW ? "bartholomew-fitzgerald-northwind-industries/Qwen3.8-235B-A22B-Instruct-UD-Q4_K_XL-GGUF-FINAL-revised-v12" : "unsloth/Qwen3-8B-GGUF"
        let cands: [[String: Any]] = [
            ["id": "ud-q4", "filename": isW ? "Qwen3.8-235B-A22B-Instruct-UD-Q4_K_XL-00001-of-00016-approved-by-legal.gguf" : "Qwen3-8B-UD-Q4_K_XL.gguf", "quantLabel": "UD-Q4_K_XL", "files": [], "totalBytesKnown": isW ? 142_000_000_000 : 5_400_000_000, "hasMissingSizes": isW, "splitShardCount": isW ? 16 : 1, "hasMmprojSibling": true, "downloadSpecs": [["path": "m.gguf", "remotePath": "m.gguf", "sourceRepo": repo, "sourceRevision": "abc1234567", "size": 5_400_000_000, "sha256": "deadbeef"]]],
            ["id": "q4-km", "filename": "Qwen3-8B-Q4_K_M.gguf", "quantLabel": "Q4_K_M", "files": [], "totalBytesKnown": 4_900_000_000, "hasMissingSizes": false, "splitShardCount": 1, "hasMmprojSibling": false, "downloadSpecs": []]
        ]
        let art: [String: Any] = ["artifactId": "art-1", "displayName": isW ? "Aleksandra Wiśniewska-Kowalczyk · Qwen3.8 235B UD-Q4_K_XL [approved by legal]" : "Qwen3 8B UD-Q4_K_XL", "format": "gguf", "provenance": ["kind": "huggingface", "repoId": repo, "revision": "a1b2c3d4e5f67890"], "files": [], "splitShardCount": isW ? 16 : 1, "hasMmprojSibling": true, "compatibility": ["status": isW ? "experimental" : "supported", "reason": isW ? "Split 16-shard MoE archive exceeds 48 GB RAM (<script>alert(1)</script>)." : "Verified GGUF architecture."], "resourceEstimate": ["downloadBytesKnown": isW ? 142_000_000_000 : 5_400_000_000, "hasMissingFileSizes": isW, "minRamBytes": 8_000_000_000, "maxRamBytes": 16_000_000_000, "assumedContextTokens": 32768, "assumedKvQuant": "q8_0", "assumedBackend": "metal", "assumedConcurrency": 1, "hostRamBytes": 48_000_000_000, "fitsRamConservatively": !isW, "fitSummary": isW ? "Est. 142.0–168.5 GB working RAM (32k ctx, Metal) · Exceeds 48 GB host RAM" : "Est. 6.4–8.2 GB working RAM (32k ctx, Metal)", "performanceStatus": "Not measured on this device"], "filesVerified": false, "badgeText": "Candidate"]
        let inspObj: [String: Any] = ["repoId": repo, "commitSha": "a1b2c3d4e5f67890abcdef123456", "browserUrl": "https://huggingface.co/\(repo)", "gated": isW, "gatedNotice": isW ? "Gated repository: shares account identity (bartholomew.fitzgerald@northwind-industries-holdings.example.com) with author." : NSNull(), "candidates": mode == .one ? [cands[0]] : cands, "selectedCandidateId": "q4-km", "selectedArtifact": art, "inspectStats": ["requestsUsed": mode == .one ? 1 : 4, "bytesFetched": 262_144], "compatibility": art["compatibility"]!, "privacyNotice": "Direct HTTPS."]
        let ranksObj: [[String: Any]] = [["candidateId": "ud-q4", "quantLabel": "UD-Q4_K_XL", "badge": "Best Fit · Dynamic Quant", "rationale": isW ? "Unsloth Dynamic quant preserves MoE attention tensors across Benachrichtigungseinstellungen workloads." : "Unsloth Dynamic quant keeps sensitive layers at higher precision.", "isUnslothDynamic": true, "isImatrix": true, "fitsRam": true, "fitsDisk": true, "paretoScore": 96, "recommended": true], ["candidateId": "q4-km", "quantLabel": "Q4_K_M", "badge": "Standard · Fits", "rationale": "Standard 4-bit quant.", "isUnslothDynamic": false, "isImatrix": false, "fitsRam": true, "fitsDisk": true, "paretoScore": 82, "recommended": false]]
        guard let i: HfRepoInspectionDTO = Self.decode(Self.enc(inspObj)), let r: [QuantParetoRankDTO] = Self.decode(Self.enc(ranksObj)) else { return nil }
        return (i, r)
    }
    var pinnedStore: PinnedArtifactStoreDTO? {
        switch mode {
        case .off: return nil
        case .empty: return Self.decode(#"{"artifacts":[],"profiles":[],"evaluations":[]}"#)
        default:
            let count = mode == .huge ? 1000 : (mode == .one ? 1 : 2), isW = mode == .worst || mode == .huge
            let arts: [[String: Any]] = (0..<count).map { idx in ["artifactId": "pin-\(idx)", "displayName": isW ? "Aleksandra Wiśniewska-Kowalczyk · Qwen3.8-235B-UD-Q4_K_XL #\(idx + 1) [approved by legal]" : "Qwen3.5 4B MLX #\(idx + 1)", "format": "gguf", "provenance": ["kind": "local"], "files": [], "splitShardCount": 1, "hasMmprojSibling": false, "compatibility": ["status": idx == 0 ? "supported" : "metadataIncomplete"], "resourceEstimate": ["hasMissingFileSizes": false, "minRamBytes": 4_000_000_000, "maxRamBytes": 6_000_000_000, "assumedContextTokens": 32768, "assumedKvQuant": "q8_0", "assumedBackend": "metal", "assumedConcurrency": 1, "hostRamBytes": 48_000_000_000, "fitsRamConservatively": true, "fitSummary": "Est. 4.8–6.2 GB RAM · 32k ctx", "performanceStatus": "Measured"], "filesVerified": true, "badgeText": "Pinned model version · Files verified · Installed for offline use"] }
            let profs: [[String: Any]] = (0..<min(count, 2)).map { idx in ["profileId": "p-\(idx)", "artifactId": "pin-\(idx)", "engineName": "llama.cpp", "engineBuild": "b5120", "backend": "metal", "contextLength": 32768, "kvCacheTypeK": "q8_0", "kvCacheTypeV": "q8_0", "parallelSlots": 1, "adapterPaths": [], "fingerprint": "fp-\(idx)"] }
            let checks: [[String: Any]] = isW ? [["id": "c1", "title": "Smoke Load", "outcome": "passed", "durationMs": 420, "detail": "ok"], ["id": "c2", "title": "JSON Schema Strict", "outcome": "passed", "durationMs": 610, "detail": "ok"], ["id": "c3", "title": "Tool-Call Healing", "outcome": "failed", "durationMs": 1200, "detail": "err"], ["id": "c4", "title": "Long Context 128K", "outcome": "inconclusive", "durationMs": 9500, "detail": "timeout"], ["id": "c5", "title": "Vision Multimodal", "outcome": "skipped", "durationMs": 0, "detail": "no mmproj"], ["id": "c6", "title": "Benachrichtigungseinstellungen", "outcome": "passed", "durationMs": 330, "detail": "ok"]] : [["id": "c1", "title": "Smoke", "outcome": "passed", "durationMs": 350, "detail": "ok"]]
            return Self.decode(Self.enc(["artifacts": arts, "profiles": profs, "evaluations": [["runId": "r-0", "artifactId": "pin-0", "profileId": "p-0", "profileFingerprint": "fp-0", "suiteVersion": "1", "hardwareSummary": "M4 Max", "coldLoad": false, "recordedAt": "2026-12-09T12:00:00Z", "tokPerSec": isW ? 1284.5 : 74.1, "checks": checks]], "activeArtifactId": "pin-0"]))
        }
    }
    var dataRecipeOverlay: (report: DataRecipeBuildReportDTO?, badge: String?, convCount: Int, fileCount: Int)? {
        switch mode {
        case .off: return nil
        case .empty: return (Self.decode(#"{"format":"chatml","rowCount":0,"duplicateRowsDropped":0,"secretsRedactedCount":0,"piiEntitiesMaskedCount":0,"totalTokens":0,"p50Tokens":0,"p95Tokens":0,"datasetSha256":"","previewLines":[],"warnings":[],"mlxLoraCommand":"mlx_lm.lora --model <mlx-model-dir> --train --data \"./cloak-dataset\""}"#), nil, 0, 0)
        case .one: return (Self.decode(#"{"format":"chatml","rowCount":1,"duplicateRowsDropped":1,"secretsRedactedCount":1,"piiEntitiesMaskedCount":1,"totalTokens":256,"p50Tokens":256,"p95Tokens":256,"datasetSha256":"a1b2c3d4e5f60000","outputPath":"/Users/sean/cloak-chatml.jsonl","previewLines":[],"warnings":[{"code":"empty_turn_skipped","source":"1 thread","detail":"Skipped 1 unanswered turn."}],"mlxLoraCommand":"mlx_lm.lora --model mlx-community/Qwen3.5-4B-MLX-4bit --train --data /Users/sean/cloak-chatml.jsonl"}"#), LocalDataRecipeSheet.formatAgentImportBadge(threads: 1, secrets: 1, pii: 1), 1, 1)
        case .demo: return (Self.decode(#"{"format":"chatml","rowCount":42,"duplicateRowsDropped":3,"secretsRedactedCount":4,"piiEntitiesMaskedCount":11,"totalTokens":18420,"p50Tokens":380,"p95Tokens":1240,"datasetSha256":"9f8e7d6c5b4a3210","outputPath":"/Users/sean/Desktop/cloak-chatml-dataset.jsonl","previewLines":[],"warnings":[{"code":"source_file_skipped","source":".env","detail":"Skipped secret file (.env/.key/.pem)."}],"mlxLoraCommand":"mlx_lm.lora --model <mlx-model-dir> --train --data \"/Users/sean/Desktop/cloak-chatml-dataset.jsonl\" --batch-size 1 --num-layers 16 --iters 400 --max-seq-length 4096 --grad-checkpoint"}"#), "8 threads · 4 secrets / 11 PII scrubbed", 5, 3)
        case .worst, .huge:
            let warnings = (1...(mode == .huge ? 1000 : 12)).map { ["code": "warn_\($0)", "source": "Q3 Board Deck — FINAL (revised) v12 [approved by legal] #\($0).pdf", "detail": "Skipped bartholomew.fitzgerald@northwind-industries-holdings.example.com (<script>alert(1)</script>) نور الهدى عبد الرحمن"] }
            let obj: [String: Any] = ["format": "chatml", "rowCount": 1_000_000, "duplicateRowsDropped": 42_000, "secretsRedactedCount": 999_999, "piiEntitiesMaskedCount": 1_284_000, "totalTokens": 98_765_432, "p50Tokens": 12_345, "p95Tokens": 128_400, "datasetSha256": "deadbeefcafebabe0123456789abcdef", "outputPath": "/Users/bartholomew.fitzgerald@northwind-industries-holdings.example.com/Documents/Q3-Board-Deck-FINAL-revised-v12-approved-by-legal-Benachrichtigungseinstellungen/cloak-chatml-dataset-2026-12-09.jsonl", "previewLines": [], "warnings": warnings, "mlxLoraCommand": "mlx_lm.lora --model mlx-community/Qwen3.8-235B-A22B-MLX-4bit --train --data \"/Users/bartholomew.fitzgerald/Documents/Q3-Board-Deck-FINAL-revised-v12-approved-by-legal/cloak-chatml-dataset.jsonl\" --batch-size 1 --num-layers 16 --iters 1000 --max-seq-length 32768 --grad-checkpoint"]
            return (Self.decode(Self.enc(obj)), "1,284 threads · 999,999 secrets / 1,284,000 PII scrubbed (Claude Code, Codex, Hermes, Pi)", mode == .huge ? 1000 : 1284, mode == .huge ? 1000 : 99)
        }
    }
    var powerToolsOverlay: (adoptables: [AdoptableWeightCandidateDTO], loraMetrics: [LoraMetricsPointDTO], loraIters: Int, routines: [LocalRoutineSpecDTO], plan: RoutineExecutionPlanDTO?, spec: SpeculativeQualificationReportDTO?, discovered: [DiscoveredLocalModel])? {
        switch mode {
        case .off: return nil
        case .empty: return ([], [], 100, [], nil, nil, [])
        default:
            let isW = mode == .worst || mode == .huge, n = mode == .huge ? 1000 : (mode == .one ? 1 : (isW ? 18 : 3))
            let adoptArr: [[String: Any]] = (0..<n).map { i in ["id": "ad-\(i)", "source": i % 2 == 0 ? "ollama-local-cache" : "lmstudio", "displayName": isW ? "Aleksandra Wiśniewska-Kowalczyk · Q3 Board Deck — FINAL (revised) v12 [approved by legal] #\(i + 1).gguf" : "qwen3.5:4b-q4_K_M (#\(i + 1))", "format": i % 3 == 0 ? "mlx" : "gguf", "path": "/Users/bartholomew.fitzgerald/.lmstudio/models/very/deep/path/model-\(i).gguf", "sizeBytes": isW ? UInt64(148_000_000_000) : UInt64(4_800_000_000), "alreadyPinned": i == 1, "fitsRam": !isW || i == 0] }
            let metrics: [LoraMetricsPointDTO] = Self.decode(isW ? #"[{"iter":1000,"trainLoss":9999.987,"valLoss":8888.123,"tokensPerSec":12.3,"etaSeconds":86400}]"# : #"[{"iter":40,"trainLoss":0.842,"valLoss":0.911,"tokensPerSec":612.4,"etaSeconds":45}]"#) ?? []
            let routines: [LocalRoutineSpecDTO] = (0..<n).map { i in LocalRoutineSpecDTO(id: "rt-\(i)", title: isW ? "👩🏽‍💻 Priya — Benachrichtigungseinstellungen · نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân #\(i + 1)" : "Morning Local Digest #\(i + 1)", scheduleCron: isW ? "*/5 0-23 * * 1-5" : "0 8 * * *", prompt: "Summarize local notes (<script>alert(1)</script>)", allowWebResearch: i % 2 == 0, enabled: true) }
            let plan: RoutineExecutionPlanDTO? = Self.decode(isW ? #"{"routineId":"rt-0","networkMode":"tor_redacted_web","redactedQuery":"[REDACTED]","note":"Query scrubbed via Privacy Shield for bartholomew.fitzgerald@northwind-industries-holdings.example.com and routed over Tor (AnonCloud) with zero clearnet fallback.","webSearchAllowed":true,"routeViaTor":true,"redactedEntities":1}"# : #"{"routineId":"rt-0","networkMode":"local_only","redactedQuery":"Summarize","note":"Offline-only local routine ($0, zero egress).","webSearchAllowed":false,"routeViaTor":false,"redactedEntities":0}"#)
            let spec: SpeculativeQualificationReportDTO? = Self.decode(isW ? #"{"keepEnabled":true,"baselineTokPerSec":42.1,"draftTokPerSec":104.2,"speedupRatio":2.475,"summary":"Speculative draft verified across Benachrichtigungseinstellungen workload: 104.2 vs 42.1 tok/s (2.48x) — keeping enabled on bartholomew/Qwen3.8-235B-A22B-Instruct-UD-Q4_K_XL."}"# : #"{"keepEnabled":false,"baselineTokPerSec":52.0,"draftTokPerSec":51.2,"speedupRatio":0.98,"summary":"Draft did not beat baseline (51.2 vs 52.0 tok/s, 0.98x) — auto-disabled."}"#)
            let disc = [DiscoveredLocalModel(server: .lmStudio, baseURL: URL(string: "http://127.0.0.1:1234")!, modelID: isW ? "bartholomew-fitzgerald/Qwen3.8-235B-A22B-Instruct-UD-Q4_K_XL-FINAL-revised-v12" : "qwen3.5-4b-mlx", capabilities: ["chat", "tools"], evidenceSource: .providerDeclared, servingContextLimit: 131_072)]
            return (Self.decode(Self.enc(adoptArr)) ?? [], metrics, isW ? 100 : 200, routines, plan, spec, disc)
        }
    }
    var sampleApps: [AgentApp]? {
        switch mode {
        case .off: return nil
        case .empty: return []
        default:
            let isW = mode == .worst || mode == .huge, n = mode == .huge ? 100 : (mode == .one ? 1 : 2), now = Date().timeIntervalSinceReferenceDate
            let arr: [[String: Any]] = (0..<n).map { i in ["id": UUID().uuidString, "name": isW ? "Aleksandra Wiśniewska-Kowalczyk · 👩🏽‍💻 Priya — Hermes Benachrichtigungseinstellungen #\(i + 1)" : (i == 0 ? "Hermes Desktop" : "Claude Code"), "added": now - 86400, "fingerprint": Data([1, 2, 3, 4]).base64EncodedString(), "requests": mode == .one ? 1 : (isW ? 1_000_000 : 42), "lastUsed": now - 120, "policy": ["route": "local", "modelOverride": isW ? "bartholomew/Qwen3.8-235B-A22B-Instruct-UD-Q4_K_XL-FINAL-v12" : "qwen3.5-4b", "allowedAlternatives": isW ? ["near", "venice", "surplus", "tempo"] : ["near"], "isPaused": false, "pinnedToMenuBar": i == 0, "localOnly": true, "leanLocalMode": true, "thinkingBudgetTokens": 2048, "repetitionGuardEnabled": true]] }
            return Self.decode(Self.enc(arr))
        }
    }
    var sampleRequests: [AgentRequest]? {
        switch mode {
        case .off: return nil
        case .empty: return []
        default:
            let isW = mode == .worst || mode == .huge, count = mode == .huge ? 50 : (mode == .one ? 1 : 2)
            return (0..<count).map { i in AgentRequest.breakUIFixture(senderName: isW ? "Aleksandra Wiśniewska-Kowalczyk · 👩🏽‍💻 Priya — Hermes Desktop" : "Hermes Desktop", destination: isW ? "Local · bartholomew/Qwen3.8-235B-A22B-UD-Q4_K_XL-FINAL-v12" : "Local · Qwen3.5 4B", model: "qwen3.5-4b", leanTokensSaved: mode == .one ? 1 : (isW ? 128_400 : 2_840), healedToolCalls: mode == .one ? 1 : (isW ? 42 : 2), loopTrimmedTokens: mode == .one ? 1 : (isW ? 99_999 : 340), cachedPromptTokens: isW ? 128_400 : 4_200, cacheHitPercent: isW ? 100 : 88, shielded: isW ? 17 : 0, restored: isW ? 9 : 0, reworded: mode == .one ? 1 : (isW ? 12 : 0), projectName: isW ? "Q3 Board Deck — FINAL (revised) v12 [approved by legal] · نور الهدى عبد الرحمن" : (i == 0 ? "Cloak" : nil)) }
        }
    }
    var privateGuardrailReport: PoolAdviceReport? {
        switch mode {
        case .off: return nil
        case .empty: return ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: true, isDeposit: true, usesRelayerOrBroadcaster: true, tokenSymbol: "USDC", amountDecimal: "", poolSnapshot: nil, viaTor: true, aspLeafCount: 0)
        case .one:
            let now = Int64(Date().timeIntervalSince1970)
            let snap1 = PoolAnonymitySnapshot(chainId: 8453, asOfUnix: now, staleAfterSeconds: 3600, buckets: [.init(tokenSymbol: "USDC", bucketAmountDecimal: "1", depositCount: 1, exitCount: 1, windowDays: 30)], protocolName: "privacy_pools_v2", aspApprovedLeafCount: 1)
            return ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: true, isDeposit: false, usesRelayerOrBroadcaster: true, tokenSymbol: "USDC", amountDecimal: "1", availableBalanceDecimal: "1", poolSnapshot: snap1, ownDepositSignals: [OwnDepositSignal(amount: 1, timestampUnix: now - 120)], viaTor: true, aspLeafCount: 1, nowUnix: now)
        case .demo: return ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: true, isDeposit: false, usesRelayerOrBroadcaster: true, tokenSymbol: "USDC", amountDecimal: "100", availableBalanceDecimal: "250", poolSnapshot: nil, viaTor: true, aspLeafCount: 420)
        case .worst, .huge:
            let now = Int64(Date().timeIntervalSince1970)
            let personas = [KnownPersonaAddress(label: "Aleksandra Wiśniewska-Kowalczyk · Benachrichtigungseinstellungen · Đặng Thị Ngọc Hân · نور الهدى عبد الرحمن (<script>alert(1)</script>)", address: "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")]
            let deps = (0..<(mode == .huge ? 12 : 2)).map { i in OwnDepositSignal(amount: Decimal(string: i == 0 ? "6172839.45" : "6172839.45")!, timestampUnix: now - 300, depositorAddress: "0x\(i)aaa", poolLeavesAtDeposit: 418) }
            return ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: true, isDeposit: false, usesRelayerOrBroadcaster: false, tokenSymbol: "USDC", amountDecimal: "12345678.90", availableBalanceDecimal: "12345678.90", poolSnapshot: nil, ownDepositSignals: deps, recipientAddress: "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", ownDepositAddress: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", knownPersonas: personas, viaTor: false, aspLeafCount: 420, nowUnix: now)
        }
    }

    @ObservationIgnored private var cloudCacheKey: BreakUIDatasetMode?
    @ObservationIgnored private var cachedOrbio: OrbioMode?; @ObservationIgnored private var cachedOG: OpenGradientMode?
    @ObservationIgnored private var cachedSurplus: SurplusMode?; @ObservationIgnored private var cachedVenice: VeniceMode?; @ObservationIgnored private var cachedArc: ArcMode?; @ObservationIgnored private var cachedZcash: ZcashWallet?
    private func syncCloudCache() { if cloudCacheKey != mode { cloudCacheKey = mode; cachedOrbio = nil; cachedOG = nil; cachedSurplus = nil; cachedVenice = nil; cachedArc = nil; cachedZcash = nil } }

    fileprivate static func decodeZ<T: Decodable>(_ type: T.Type, _ dict: [String: Any]) -> T { try! JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: dict)) }

    var zcashWallet: ZcashWallet? {
        syncCloudCache(); guard mode != .off else { return nil }; if let c = cachedZcash { return c }
        let w = ZcashWallet(breakUIFixture: true)
        let demoUA = "utest1q9w8e7r6t5y4u3i2o1p0a9s8d7f6g5h4j3k2l1z0x9c8v7b6n5m4q3w2e1r0t9y8u7i6o5p4a3s2d1f0g9h8j7k6l5z4x3c2v1b0n9m8q7w6e5r4t3y2u1i0o9p8a7s6d5f4g3h2j"
        let worstUA = "utest1qyq9x2k3m4n5p6q7r8s9t0u2v3w4x5y6z7a8c9d0e2f3g4h5j6k7m8n9p0q2r3s4t5u6v7w8x9y0z2a3c4d5e6f7g8h9j0k2m3n4p5q6r7s8t9u0v2w3x4y5z6a7c8d9e0f2g3h4j5k6m7n8p9q0r2s3t4u5v6w7x8y9z0a2c3d4e5f6g7h8j9k0m2n3p4q5r6s7t8u9v0w2x3y4z5a6c7"
        let worstEp = ShieldedWalletEndpoint(host: "lightwalletd-archive-eu-central-01.northwind-industries-holdings.example.com", port: 9067)
        let mkTx: (Int, String, String, UInt64, UInt64?, UInt64?, String?, String?) -> ZcashHistoryItem = { i, dir, st, zats, fee, h, pool, memo in
            var d: [String: Any] = ["id": "ztx-\(i)", "txid": String(format: "%064x", i + 0x9f8e7d6c5b4a), "direction": dir, "status": st, "amountZatoshis": zats]
            if let fee { d["feeZatoshis"] = fee }; if let h { d["height"] = h }; if let pool { d["pool"] = pool }; if let memo { d["memoUntrusted"] = memo }
            return Self.decodeZ(ZcashHistoryItem.self, d)
        }
        switch mode {
        case .off: return nil
        case .empty: w.applyBreakUIFixture(hasWallet: false, state: .locked, opened: nil, balances: nil, syncState: nil, receiveAddress: nil, history: [], transport: .torRequired, hasHelper: false)
        case .one:
            let pTx = ["9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f"]
            w.applyBreakUIFixture(hasWallet: true, state: .outcomeUnknown(txids: pTx), opened: Self.decodeZ(ZcashWalletOpened.self, ["walletId": "w-1", "network": "testnet", "unifiedAddress": demoUA, "birthdayHeight": 0, "useQsk": true, "pendingTxids": pTx]), balances: Self.decodeZ(ZcashBalances.self, ["totalZatoshis": 1, "availableZatoshis": 1, "pendingZatoshis": 0, "lockedZatoshis": 0, "syncedHeight": 1, "chainTipHeight": 1]), syncState: Self.decodeZ(ZcashSyncState.self, ["status": "ready", "syncedHeight": 1, "chainTipHeight": 1]), receiveAddress: Self.decodeZ(ZcashReceiveAddress.self, ["unifiedAddress": demoUA, "shieldedOnly": true, "receivers": ["orchard"]]), history: [mkTx(1, "incoming", "confirmed", 1, 0, 1, "orchard", "Jo")], pendingTxids: pTx)
        case .demo:
            w.applyBreakUIFixture(hasWallet: true, state: .ready, opened: Self.decodeZ(ZcashWalletOpened.self, ["walletId": "w-d", "network": "testnet", "unifiedAddress": demoUA, "birthdayHeight": 2_845_000, "useQsk": true, "pendingTxids": [String]()]), balances: Self.decodeZ(ZcashBalances.self, ["totalZatoshis": 150_000_000, "availableZatoshis": 142_500_000, "pendingZatoshis": 7_500_000, "lockedZatoshis": 0, "syncedHeight": 2_899_420, "chainTipHeight": 2_900_000]), syncState: Self.decodeZ(ZcashSyncState.self, ["status": "ready", "syncedHeight": 2_899_420, "chainTipHeight": 2_900_000]), receiveAddress: Self.decodeZ(ZcashReceiveAddress.self, ["unifiedAddress": demoUA, "shieldedOnly": true, "receivers": ["orchard"]]), history: [mkTx(1, "incoming", "confirmed", 150_000_000, nil, 2_899_100, "orchard", "Testnet faucet grant"), mkTx(2, "outgoing", "confirmed", 7_500_000, 10_000, 2_899_410, "orchard", nil)])
        case .worst, .huge:
            let txids = (0..<(mode == .huge ? 25 : 8)).map { String(format: "%064x", 0xabc123000 + $0) }
            let m1 = "<script>alert(1)</script> &amp; **bold** https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a?tab=comments&filter=unresolved bartholomew.fitzgerald@northwind-industries-holdings.example.com Benachrichtigungseinstellungen Aleksandra Wiśniewska-Kowalczyk Q3 Board Deck — FINAL (revised) v12 [approved by legal].pdf"
            var hist: [ZcashHistoryItem] = [mkTx(1, "incoming", "confirmed", 2_099_999_999_999_999, 15_000, 12_345_678, "orchard-nu7-ironwood", m1), mkTx(2, "outgoing", "pending_confirmation", 1, 10_000, nil, "orchard", "نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya · 🦊 Fox — Seán O'Brien-Ó Súilleabháin"), mkTx(3, "received", "unconfirmed_mempool_expiry_risk", 128_450_000_000, 10_000, 12_345_670, nil, "Aleksandra Wiśniewska-Kowalczyk — Senior Product Design Engineer, Platform Infra"), mkTx(4, "sent", "confirmed", 50_000_000, 10_000, 12_345_600, "orchard", "   \t  "), mkTx(5, "incoming", "confirmed", 42_500_000, 0, nil, nil, nil), mkTx(6, "outgoing", "expired", 100_000_000, 10_000, 12_345_500, "sapling", "Line one\nLine two\nLine three\nLine four\nLine five")]
            if mode == .huge { for n in 7...1000 { hist.append(mkTx(n, n % 2 == 0 ? "incoming" : "outgoing", n % 5 == 0 ? "pending" : "confirmed", UInt64(n) * 100_000, 10_000, UInt64(12_345_000 + n), "orchard", nil)) } }
            w.applyBreakUIFixture(hasWallet: true, state: .outcomeUnknown(txids: txids), opened: Self.decodeZ(ZcashWalletOpened.self, ["walletId": "w-w", "network": "testnet", "unifiedAddress": worstUA, "birthdayHeight": 12_345_678, "useQsk": true, "pendingTxids": txids]), balances: Self.decodeZ(ZcashBalances.self, ["totalZatoshis": UInt64(2_100_000_000_000_000), "availableZatoshis": UInt64(2_099_999_999_999_999), "pendingZatoshis": UInt64(1_234_567_812_345_678), "lockedZatoshis": UInt64(987_654_387_654_321), "syncedHeight": 12_345_678, "chainTipHeight": 12_890_000]), syncState: Self.decodeZ(ZcashSyncState.self, ["status": "syncing", "syncedHeight": 12_345_678, "chainTipHeight": 12_890_000]), receiveAddress: Self.decodeZ(ZcashReceiveAddress.self, ["unifiedAddress": worstUA, "shieldedOnly": true, "receivers": ["orchard", "sapling", "p2sh-shielded-compat-benachrichtigungseinstellungen"]]), history: hist, pendingTxids: txids, transport: .directClearnetOptIn, endpoint: worstEp, torBootstrapping: false, lastError: "gRPC stream failed against https://lightwalletd-archive-eu-central-01.northwind-industries-holdings.example.com:9067/cash.z.wallet.sdk.rpc.CompactTxStreamer/GetTreeState (<script>alert(1)</script>) over Tor exit 185.220.101.42 — Benachrichtigungseinstellungen.", lastBroadcastNotice: "Broadcast submitted (1 tx). Awaiting shielded confirmations on lightwalletd-archive-eu-central-01.northwind-industries-holdings.example.com:9067.")
        }
        cachedZcash = w; return w
    }

    var cloudUnifiedSummary: UnifiedBalanceSummary? {
        switch mode {
        case .off: return nil
        case .empty: return UnifiedBalanceSummary(inputs: .init(profile: .privateCloud))
        case .one: return UnifiedBalanceSummary(inputs: .init(profile: .privateCloud, boundlessWalletMicroUSD: 1_000_000, veniceWalletMicroUSD: 1_000_000, nearKeySaved: true, zkAPIPrivateGwei: 1_000_000))
        case .demo: return UnifiedBalanceSummary(inputs: .init(profile: .privateCloud, boundlessDepositMicroUSD: 12_500_000, boundlessWalletMicroUSD: 8_000_000, veniceCreditMicroUSD: 10_000_000, veniceWalletMicroUSD: 12_000_000, surplusWalletMicroUSD: 5_000_000, arcBridgeMicroUSD: 15_000_000, nearKeySaved: true, zkAPIPrivateGwei: 25_000_000))
        case .worst, .huge: return UnifiedBalanceSummary(inputs: .init(profile: .privateCloud, boundlessDepositMicroUSD: 4_000_000_000_000, boundlessWalletMicroUSD: 1_234_567_890_000, veniceCreditMicroUSD: 3_111_111_010_000, veniceWalletMicroUSD: 2_000_000_000_000, surplusWalletMicroUSD: 1_000_000_000_000, arcBridgeMicroUSD: 1_000_000_000_000, nearKeySaved: true, zkAPIPrivateGwei: 1_234_567_890_000, zkAPIFundingGwei: 500_000_000_000))
        }
    }

    func cloudCardOverride(for p: SettingsView.CloudProviderTab) -> (rail: String, amount: String?, pill: (String, Tone)?)? {
        switch mode {
        case .off: return nil
        case .empty: return ("No active rail configured yet", nil, ("Not created", .off))
        case .one: return (p == .venice ? "1 DIEM · Base USDC" : "Ready on 1 rail", p == .venice ? "$1.00 credit" : nil, p == .venice ? nil : ("Ready", .ready))
        case .demo: return (p == .venice ? "DIEM / credits · TEE & ZDR" : "Verified cloud rail", p == .venice ? "24.50 DIEM · $10.00" : (p == .zkapi ? "0.0250 ETH deposit" : "$12.50 Tempo"), nil)
        case .worst, .huge:
            let longRail = "Benachrichtigungseinstellungen · Aleksandra Wiśniewska-Kowalczyk · نور الهدى عبد الرحمن · 👩🏽‍💻 Priya (<script>alert(1)</script>)"
            switch p {
            case .venice: return (longRail, "99,999.99 DIEM · $12,345,678.90", nil)
            case .zkapi: return (longRail, "1,234.5678 ETH · deposit needed", nil)
            case .surplus: return (longRail, "API key · $12,345,678.90", nil)
            case .orbio: return (longRail, "$12,345,678.90 Orbio", nil)
            case .boundless: return (longRail, "12,345,678.90 USDC.e active", nil)
            case .openGradient: return (longRail, nil, ("Paused by Profile", .blocked))
            default: return (longRail, nil, ("Reconnect Needed", .attention))
            }
        }
    }

    var cloudOrbioReceipt: OrbioVerificationReceiptDTO {
        let isW = mode == .worst || mode == .huge
        return OrbioVerificationReceiptDTO(
            operationId: "op-\(isW ? "9f8e7d6c5b4a3210deadbeefcafebabe0123456789abcdef" : "1")", receiptId: "rcpt-01",
            servingProvider: isW ? "orbio-private-enclave-eu-central-benachrichtigungseinstellungen" : "near",
            model: isW ? "bartholomew-fitzgerald/DeepSeek-V4.1-Flash-Uncensored-FP8-2026-12-09-FINAL-revised-v12" : "deepseek/deepseek-v3.2",
            protocolName: "e2ee-v3-tdx-nvidia", outcome: isW ? "uncertain" : "evidenceVerified",
            scope: OrbioEvidenceScopeDTO(provider: "near", softwareTrust: "attested-enclave", keySource: isW ? "https://attestation.orbio.example.com/v3/enclaves/0xdeadbeefcafebabe0123456789abcdef0123456789abcdef/pubkeys/ed25519" : "enclave-ephemeral-ed25519", upstreamEvidence: isW ? "tdx_quote_sha256=0x9f8e7d6c5b4a3210deadbeefcafebabe0123456789abcdef0123456789abcdef" : "tdx+nvtrust-ok", composePinned: !isW, keyCustodyAppraised: false, honestyNote: isW ? "Aleksandra Wiśniewska-Kowalczyk · نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya · <script>alert(1)</script> — keyCustodyAppraised remains false." : "Attestation verified locally."),
            attestationChecks: isW ? (1...12).map { "check_\($0)_pcr_measurement_0xdeadbeefcafebabe0123456789abcdef_\($0)" } : ["tdx_quote_ok"],
            receiptChecks: isW ? ["ed25519_sig_verified", "nonce_bound_to_request_sha256_0x0123456789abcdef"] : ["sig_ok"],
            promptTokens: isW ? 128_400 : 42, completionTokens: isW ? 32_768 : 18, costStatus: isW ? "charge_uncertain_pending_reconcile" : "settled",
            chargeNotice: isW ? "Response timed out after OAuth bearer dispatch for bartholomew.fitzgerald@northwind-industries-holdings.example.com; reconcile balance before retrying." : nil,
            recordedAt: "2026-12-10T20:15:00Z"
        )
    }

    var cloudOrbioMode: OrbioMode? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedOrbio { return c }
        let m = OrbioMode(), isW = mode == .worst || mode == .huge, n = mode == .huge ? 1000 : (mode == .one ? 1 : (mode == .empty ? 0 : (isW ? 25 : 3)))
        let scopes = mode == .empty ? [] : (mode == .one ? ["incognito"] : (isW ? ["incognito", "gateway:openai", "gateway:anthropic", "tools", "social", "infra", "billing:read", "enclave:attestation:verify", "organization:benachrichtigungseinstellungen:admin", "audit:export:v2", "mcp:hosted:execute", "webhooks:manage"] : ["incognito", "gateway", "tools"]))
        let receipts = (0..<n).map { i in let r = cloudOrbioReceipt; return OrbioVerificationReceiptDTO(operationId: "op-\(i)", receiptId: r.receiptId, servingProvider: r.servingProvider, model: "\(r.model)-\(i)", protocolName: r.protocolName, outcome: r.outcome, scope: r.scope, attestationChecks: r.attestationChecks, receiptChecks: r.receiptChecks, promptTokens: r.promptTokens, completionTokens: r.completionTokens, costStatus: r.costStatus, chargeNotice: r.chargeNotice, recordedAt: r.recordedAt) }
        m.status = OrbioSuiteStatusDTO(
            connection: OrbioConnectionStatusDTO(state: mode == .empty ? "disconnected" : (isW ? "connected" : "connected"), allowedInCurrentProfile: true, profileNotice: nil, clientId: "orbio_app_5lT7ZcfV-CrUUIpb8hw2-w", grantedScopes: scopes, expiresAtUnix: 1_900_000_000, keyInfo: mode == .empty ? nil : OrbioAccountKeyInfoDTO(balanceUsd: mode == .one ? 1.0 : (isW ? 12_345_678.90 : 42.50), usageUsd: isW ? 987_654.32 : 1.25, limitUsd: 20_000_000, appFeeBps: isW ? 250 : 50, label: "Cloak", scopes: scopes, checkedAt: "2026-12-10T20:15:00Z"), uncertainReason: isW ? "Previous rotating refresh token timed out over Tor for bartholomew.fitzgerald@northwind-industries-holdings.example.com." : nil),
            incognitoWorkerReady: mode != .empty, incognitoWorkerDetail: "sandbox-exec", torQualified: true, recentReceipts: receipts, unresolvedOperations: isW ? 12 : 0
        )
        m.privateModels = (0..<min(n, 20)).map { i in OrbioPrivateModelDTO(provider: "phala", id: isW ? "bartholomew-fitzgerald/DeepSeek-V4.1-Flash-Uncensored-FINAL-v12-\(i)" : "deepseek/deepseek-v3.2", name: "DeepSeek #\(i)", contextLength: 131_072, maxOutputTokens: 16_384, inputUsdPerMtok: 0.25, outputUsdPerMtok: 0.75) }
        m.gatewayModels = (0..<n).map { i in OrbioGatewayModelDTO(id: isW ? "northwind-industries/claude-opus-4-6-benachrichtigungseinstellungen-20261209-\(i)" : "anthropic/claude-sonnet-4-5-\(i)", name: "Model \(i)", contextLength: 200_000, supportsTools: true, supportsVision: i % 2 == 0, inputUsdPerMtok: 3, outputUsdPerMtok: 15) }
        m.tools = (0..<min(n, 250)).map { i in OrbioToolSpecDTO(name: isW ? "social.publish.benachrichtigungseinstellungen.workflow_\(i)" : "web.search_\(i)", description: isW ? "Publishes output to https://api.northwind-industries-holdings.example.com/v2/webhooks/unbreakable-endpoint-path-without-spaces (<script>alert(1)</script>) for نور الهدى عبد الرحمن." : "Search the web.", category: "web", requiresSocialScope: true, requiresPublishConsent: true, estimatedCostMicroUsd: 50_000) }
        m.infraTools = (0..<min(n, 250)).map { i in OrbioInfraToolSpecDTO(name: isW ? "infra.e2b.sandbox.provision_gpu_cluster_\(i)" : "infra.status_\(i)", description: isW ? "Provisions funded E2B workspace for Aleksandra Wiśniewska-Kowalczyk · 👩🏽‍💻 Priya." : "Check status.", mutatesRemoteState: true, requiresExpiryConsent: true) }
        if isW {
            m.errorMessage = "Orbio gateway returned HTTP 429 rate_limit_exceeded on exit node 185.220.101.42 for https://api.orbio.ai/v1/incognito/completions/very-long-unbreakable-trace-id-0xdeadbeefcafebabe0123456789abcdef."
            m.doctorSummary = "Attestation doctor succeeded for phala (128 fields verified) — PCR0 pinned."
            m.lastPrivateResult = OrbioPrivateTextResultDTO(operationId: "op-0", provider: "orbio-private-eu-central", model: "deepseek/v4.1", text: "Verified reply for Aleksandra Wiśniewska-Kowalczyk · نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya (<script>alert(1)</script>).", reasoning: nil, receipt: cloudOrbioReceipt)
            m.activeOperationId = "op-active"
        }
        cachedOrbio = m; return m
    }

    var cloudOpenGradientMode: OpenGradientMode? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedOG { return c }
        let m = OpenGradientMode(), isW = mode == .worst || mode == .huge, n = mode == .huge ? 1000 : (mode == .one ? 1 : (mode == .empty ? 0 : (isW ? 25 : 3)))
        let pcr = "0x9f8e7d6c5b4a3210deadbeefcafebabe0123456789abcdef0123456789abcdef"
        let addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let receipts = (0..<n).map { i in OpenGradientProofReceiptDTO(operationId: "og-\(i)", mode: i % 2 == 0 ? "x402_verified" : "ohttp_private", model: isW ? "anthropic/claude-opus-4-6-benachrichtigungseinstellungen-\(i)" : "anthropic/claude-haiku-4-5", upstreamProvider: "Anthropic", teeId: "tee-nitro-enclave-us-east-1-0xdeadbeef\(i)", teeEndpoint: "https://enclave-\(i).opengradient-nitro-production-us-east-1.example.com:8443", pcrHash: pcr, requestHash: pcr, outputHash: pcr, signatureB64: "sig==", costStatus: "settled", disclosure: "Verified", recordedAt: "2026-12-10T20:15:00Z", timestamp: 1_796_935_000, verifiedLocally: i % 3 != 2, tlsCertPinned: true, relaySawPlaintext: false, enclaveSawClientIp: false, upstreamProviderReceivedPlaintext: true, settlementMode: "private", paymentTxHash: pcr, processingHash: pcr, settlementTxHash: pcr, settlementBlobId: nil, costOpgWei: "1000000000000000000", chargeNotice: nil, costUsd: 0.012) }
        m.walletAddress = mode == .empty ? nil : addr; m.presence = mode == .empty ? .absent : .held(address: addr)
        m.status = OpenGradientSuiteStatusDTO(allowedInCurrentProfile: true, profileNotice: isW ? "Tor routing active; enclave direct TLS pin verified via Tor SOCKS5h circuit." : nil, accountEmail: mode == .empty ? nil : (isW ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "sean@regents.sh"), expectedPcrHash: isW ? pcr : nil, walletAddress: m.walletAddress, authKind: mode == .empty ? "none" : "developerApiKey", relayUrl: isW ? "https://chat-api.memchat-northwind-production-cluster.example.com/api/v1/developer/ohttp/v2/sealed-relay" : "https://chat-api.memchat.io/api/v1/developer/ohttp", registryRpcUrl: "https://mainnet.base.org", registryAddress: addr, settlementMode: "private", sendModelHint: true, verifyBeforeRelease: true, torQualified: true, paymentUncertainPending: isW, unresolvedOperations: isW ? 4 : 0, recentReceipts: receipts)
        m.opgWallet = mode == .empty ? nil : OpenGradientOpgWalletStatusDTO(address: addr, opgBalanceWei: "12345678901234567890000000", opgBalanceDisplay: isW ? "12,345,678.901234567890 OPG" : "42.50 OPG", permit2AllowanceWei: "1000000000000000000000", permit2AllowanceDisplay: isW ? "999,999,999,999,999,999,999 OPG" : "25.00 OPG", ethBalanceWei: "10000000000000000", hasMinimumGas: !isW)
        m.models = (0..<n).map { i in OpenGradientModelInfoDTO(id: "anthropic/claude-haiku-4-5-\(i)", name: isW ? "Claude Opus 4.6 · Aleksandra Wiśniewska-Kowalczyk #\(i)" : "Claude Haiku 4.5 #\(i)", upstreamProvider: "Anthropic", contextLength: 200_000, supportsTools: true, supportsStructuredOutputs: true, ohttpSupported: true, x402Supported: true) }
        m.activeTees = (0..<n).map { i in OpenGradientTeeSummaryDTO(teeId: "tee-nitro-\(i)-0xdeadbeefcafebabe", endpoint: isW ? "https://nitro-enclave-benachrichtigungseinstellungen-\(i).northwind-industries.example.com:8443" : "https://tee-\(i).opengradient.network", paymentAddress: addr, pcrHash: pcr, ohttpKeyId: 1, hasOhttp: true, hasTlsPin: true) }
        if isW { m.errorMessage = "TLS pin mismatch on enclave https://nitro-enclave-0.northwind-industries.example.com:8443 — expected PCR \(pcr)."; m.lastResult = OpenGradientChatResultDTO(operationId: "og-0", text: "RSA-PSS verified response for نور الهدى عبد الرحمن · 👩🏽‍💻 Priya (<script>alert(1)</script>).", receipt: receipts[0]) }
        cachedOG = m; return m
    }

    func cloudSurplusMode(supervisor: Supervisor, settings: AppSettings) -> SurplusMode? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedSurplus { return c }
        let m = SurplusMode(supervisor: supervisor, settings: settings), isW = mode == .worst || mode == .huge
        let addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let modelsCount = mode == .empty ? 0 : (mode == .one ? 1 : (isW ? 1284 : 18))
        let models = (0..<modelsCount).map { i in SurplusModel(id: i == 0 && isW ? "anthropic/claude-opus-4-6-benachrichtigungseinstellungen-2026-12-09" : "m-\(i)", name: i == 0 && isW ? "Claude Opus 4.6 · Aleksandra Wiśniewska-Kowalczyk [approved by legal]" : "Claude Sonnet 4.5 #\(i)", provider: "Anthropic", context: 200_000, inputPerMillion: 3, outputPerMillion: 15, bestDiscountPct: 24) }
        let probe = isW ? SurplusProbeResult(modelRequested: "anthropic/claude-opus-4-6", echoedModel: "anthropic/claude-sonnet-4-5-fallback", modelMatched: false, answerSnippet: "OK", receipt: SurplusTurnReceipt(requestID: "req_019b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e7f", servedBy: "northwind-seller-eu", providerFamily: "Anthropic-Verified-ZDR-Cluster", privacyLevel: "zero_retention", attempts: 3, routingDecisionMs: 1284, buyerCostMicro: 42_500, listCostMicro: 120_000, adaptedParams: nil, paymentTxHash: nil, modelRequested: "anthropic/claude-opus-4-6")) : nil
        let guardRec = isW ? SurplusPaymentGuard(address: addr, amount: Amount(units: 250_000), beforeUsdc: Amount(units: 12_345_678_900_000), submittedAt: .now, timeoutSeconds: 120) : nil
        m.applyBreakUIFixture(presence: mode == .empty ? .absent : .held(address: addr), hasKey: mode != .empty, models: models.isEmpty ? nil : models, providerCatalog: mode == .empty ? nil : SurplusProviderCatalog(zdrRoutingAvailable: !isW, minPrivacyAvailable: !isW), keyAccount: mode == .empty ? nil : SurplusAccount(usd: isW ? Decimal(string: "12345678.90") : Decimal(42.5), canSpend: true), funds: mode == .empty ? nil : Amount(units: isW ? 12_345_678_900_000 : 25_000_000), permit2Allowance: mode == .empty ? nil : Amount(units: isW ? 100_000_000_000 : 25_000_000), hasPermit2Gas: !isW, probeResult: probe, uncertain: guardRec, walletStop: isW ? RemoteStop(code: .torExitBlocked, detail: "Cloudflare challenged Tor exit 185.220.101.42 while checking Surplus order book.") : nil)
        cachedSurplus = m; return m
    }

    func cloudVeniceMode(supervisor: Supervisor, settings: AppSettings) -> VeniceMode? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedVenice { return c }
        let m = VeniceMode(supervisor: supervisor, settings: settings), isW = mode == .worst || mode == .huge
        let addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let limits = (0..<(isW ? 24 : 2)).map { i in VeniceAccount.ModelRateLimit(model: isW ? "venice/qwen3.8-235b-a22b-benachrichtigungseinstellungen-\(i)" : "llama-3.3-70b-\(i)", requestsPerMinute: isW ? 12_840 : 60, requestsPerDay: isW ? 1_284_000 : 1000, tokensPerMinute: isW ? 9_999_999 : 250_000, tokensPerDay: isW ? 999_999_999 : 10_000_000) }
        let acct = mode == .empty ? nil : VeniceAccount(usd: isW ? Decimal(string: "12345678.90") : Decimal(42.50), diem: isW ? Decimal(string: "99999.9999") : Decimal(string: "12.50"), canSpend: true, bundledCredits: isW ? Decimal(string: "50000.00") : Decimal(10), nextEpochBegins: Date().addingTimeInterval(3600 * 29), keyExpiration: Date().addingTimeInterval(isW ? 86400 * 2 : 86400 * 90), rateLimits: limits, checkedAt: Date().addingTimeInterval(isW ? -86400 * 12 : -180))
        let hold = isW ? VeniceOnChainHoldings(address: addr, vvvWei: "123456789000000000000000", svvvWei: "98765432100000000000000", diemWei: "99999999900000000000000", checkedAt: Date().addingTimeInterval(-600), viaTor: true) : nil
        m.applyBreakUIFixture(presence: mode == .empty ? .absent : .held(address: addr), hasKey: mode != .empty, keyAccount: acct, keyAccountStop: isW ? VeniceStop(.torExitBlocked, sent: false, "Cloudflare challenged Tor exit while checking Venice daily DIEM epoch.") : nil, credit: acct, funds: mode == .empty ? nil : Amount(units: isW ? 12_345_678_900_000 : 25_000_000), onChainHoldings: hold)
        cachedVenice = m; return m
    }

    func cloudArcMode(supervisor: Supervisor, settings: AppSettings) -> ArcMode? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedArc { return c }
        let m = ArcMode(supervisor: supervisor, settings: settings), isW = mode == .worst || mode == .huge
        let addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let st: ArcStatus? = mode == .empty ? nil : Self.decode(isW ? #"{"chainId":5042,"blockNumber":98765432,"nativeWei":"12345678900000000000000000","erc20Units":"12345678900000","gatewayArcUnits":"5000000000000","gatewayBaseUnits":"4000000000000","gatewayEthUnits":"3345678900000","cctpArcToBaseFastFeeBps":12,"gatewayBalancesAvailable":true}"# : #"{"chainId":5042,"blockNumber":123456,"nativeWei":"15000000000000000000","erc20Units":"15000000","gatewayArcUnits":"10000000","gatewayBaseUnits":"5000000","gatewayEthUnits":"0","cctpArcToBaseFastFeeBps":5,"gatewayBalancesAvailable":true}"#)
        let burns = isW ? (0..<4).map { i in ArcBridgeJournal.PendingCCTPBurn(burnTxHash: "0xdeadbeefcafebabe0123456789abcdef0123456789abcdef0123456789abcd0\(i)", recipient: addr, amountMicroUnits: 1_234_567_890_000) } : []
        let gws = isW ? (0..<3).map { i in ArcBridgeJournal.GatewayTransferRecord(transferId: "gw_transfer_019b8c7d6e5f4a3b2c1d0e9f_\(i)", recipient: addr, amountMicroUnits: 500_000_000_000, status: "pending_attestation") } : []
        m.applyBreakUIFixture(presence: mode == .empty ? .absent : .held(address: addr), status: st, queuedCCTPBurns: burns, recentGatewayTransfers: gws, lastNotice: isW ? "Circle IRIS v2 attestation ready for 4 burns — select a Base ETH gas wallet." : nil, stop: isW ? RemoteStop(code: .torDown, detail: "Arc Mainnet RPC timed out over Tor circuit #12.") : nil)
        cachedArc = m; return m
    }

    var cloudSpendReceipts: [SpendReceipt]? {
        switch mode {
        case .off: return nil
        case .empty: return []
        case .one: return [SpendReceipt(id: UUID(), idempotencyKey: "k1", appID: nil, timestamp: .now, service: "Cloak Chat", provider: "venice", recipient: nil, network: nil, chainID: nil, asset: "DIEM", authorizedMaxMicroUSD: 50_000, actualChargeMicroUSD: 12_500, networkFeeMicroUSD: nil, txHash: nil, status: .settled, leavesThisMac: "prompt", fundingKind: .accountCredit, costSource: .reported, diemCreditsMicroUSD: 12_500, usdCreditsMicroUSD: nil)]
        default:
            let isW = mode == .worst || mode == .huge, n = mode == .huge ? 1000 : (isW ? 12 : 4), provs = ["venice", "boundless", "surplus", "near"]
            return (0..<n).map { i in
                let p = provs[i % provs.count]
                return SpendReceipt(id: UUID(), idempotencyKey: "k-\(i)", appID: i % 2 == 0 ? UUID() : nil, timestamp: Date().addingTimeInterval(Double(-i * 3600)), service: isW ? "Aleksandra Wiśniewska-Kowalczyk · 👩🏽‍💻 Priya — Hermes Benachrichtigungseinstellungen #\(i)" : "Hermes Desktop", provider: p, recipient: nil, network: p == "boundless" ? .tempo : (p == "surplus" ? .base : nil), chainID: nil, asset: p == "venice" ? "DIEM" : "USDC", authorizedMaxMicroUSD: isW ? 999_999_990_000 : 250_000, actualChargeMicroUSD: isW ? 123_456_780_000 : 18_500, networkFeeMicroUSD: nil, txHash: nil, status: i % 4 == 3 ? .ambiguous : .settled, leavesThisMac: "prompt", fundingKind: p == "boundless" || p == "surplus" ? .walletPayment : .accountCredit, costSource: i % 4 == 3 ? .unknown : .reported, diemCreditsMicroUSD: p == "venice" ? (isW ? 99_999_990_000 : 250_000) : nil, usdCreditsMicroUSD: p == "near" ? (isW ? 12_345_670_000 : 85_000) : nil)
            }
        }
    }
}

struct BreakUIToggleChrome: ViewModifier {
    @State private var store = BreakUIStore.shared
    func body(content: Content) -> some View {
        content.environment(\.layoutDirection, store.layoutDirection).overlay(alignment: .bottom) {
            HStack(spacing: 6) {
                Image(systemName: "ladybug.fill").font(.caption2).foregroundStyle(.orange)
                Picker("Break UI", selection: $store.mode) { ForEach(BreakUIDatasetMode.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.segmented).labelsHidden().controlSize(.mini).fixedSize()
                Picker("Dir", selection: $store.direction) { ForEach(BreakUIDirection.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.segmented).labelsHidden().controlSize(.mini).fixedSize()
            }.padding(.horizontal, 10).padding(.vertical, 5).background(.ultraThinMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(Color.orange.opacity(store.isActive ? 0.65 : 0.25), lineWidth: 1))
                .shadow(color: .black.opacity(0.18), radius: 6, y: 2).padding(.bottom, 10)
        }
    }
}

@MainActor
enum BreakUISnapshotRunner {
    private static func scrollBottom(_ v: NSView) { if let s = v as? NSScrollView, let d = s.documentView { d.scroll(NSPoint(x: 0, y: max(0, d.bounds.height - s.contentView.bounds.height))) }; for c in v.subviews { scrollBottom(c) } }
    private static func snap<V: View>(_ name: String, _ out: URL, w: CGFloat, h: CGFloat, dir: LayoutDirection = .leftToRight, ts: DynamicTypeSize = .medium, scheme: ColorScheme = .dark, scrollEnd: Bool = false, _ view: V) {
        let prevDir = BreakUIStore.shared.direction; BreakUIStore.shared.direction = dir == .rightToLeft ? .rtl : .ltr; defer { BreakUIStore.shared.direction = prevDir }
        let host = NSHostingView(rootView: view.environment(\.layoutDirection, dir).environment(\.dynamicTypeSize, ts).environment(\.colorScheme, scheme).frame(width: w, height: h).background(Color(nsColor: .windowBackgroundColor)))
        let win = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: w, height: h), styleMask: [.borderless], backing: .buffered, defer: false)
        win.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua); win.contentView = host; host.frame = NSRect(x: 0, y: 0, width: w, height: h)
        win.displayIfNeeded(); host.layoutSubtreeIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.08))
        if scrollEnd { scrollBottom(host); RunLoop.main.run(until: Date().addingTimeInterval(0.05)) }
        host.layoutSubtreeIfNeeded()
        if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) { host.cacheDisplay(in: host.bounds, to: rep); try? rep.representation(using: .png, properties: [:])?.write(to: out.appending(path: "\(name).png")) }
        win.orderOut(nil)
    }
    static func run(outDir: String, app: AppDelegate) {
        if AppDelegate.current == nil { AppDelegate.current = app }
        let out = URL(filePath: outDir); try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let s = BreakUIStore.shared, pm = s.mode, pd = s.direction; defer { s.mode = pm; s.direction = pd }
        if CommandLine.arguments.contains("--only-zcash") { runZcashBreakUISnapshots(out: out, store: s); return }
        if CommandLine.arguments.contains("--only-model-share") { runModelShareBreakUISnapshots(out: out, set: AppSettings.standard); return }
        let chat = app.conversations, set = AppSettings.standard
        var conv = Conversation(turns: [Turn(original: "Audit Qwen3.8 quant fit with @benachrichtigungseinstellungen-aleksandra-wisniewska-kowalczyk", reworded: nil, answer: "Verified.")]); conv.llama = true
        chat.conversations.insert(conv, at: 0); chat.selection = conv.id; chat.kind = .llama
        let mkComp = { Compose(chat: chat, fixedConversationID: conv.id, showDetails: {}, showNearSettings: {}, showLlamaSettings: {}, showLocalAccessSettings: {}) }
        let mkTurns = { Turns(chat: chat, conversation: conv, showAgents: {}, showNearSettings: {}, showLlamaSettings: {}) }
        let mkStudio = { Form { LocalModelStudioSection(settings: set, discovered: [], freeDiskBytes: 100_000_000_000) }.formStyle(.grouped) }
        let mkPane = { LlamaPane(settings: set, downloads: app.downloads, adapterDownloads: app.adapterDownloads, rewording: app.download.model).formStyle(.grouped) }
        let mkData = { LocalDataRecipeSheet(settings: set, initialConversations: [], onClose: {}) }
        let mkPower = { (t: LocalPowerToolsSheet.Tab) in LocalPowerToolsSheet(settings: set, discovered: [], freeDiskBytes: 100_000_000_000, onAdopted: {}, onClose: {}, initialTab: t) }
        s.mode = .worst; s.direction = .ltr
        chat.draft = "Check @"; snap("01_composer_skills_worst_560", out, w: 560, h: 200, mkComp())
        chat.draft = "Check grounding"; snap("01_composer_grounding_worst_560", out, w: 560, h: 200, mkComp()); snap("01_composer_grounding_worst_320", out, w: 320, h: 220, mkComp())
        snap("02_transcript_worst_320", out, w: 320, h: 480, mkTurns()); snap("02_transcript_worst_560_xxl", out, w: 560, h: 520, ts: .accessibility3, mkTurns()); snap("02_transcript_worst_rtl", out, w: 560, h: 440, dir: .rightToLeft, mkTurns())
        snap("04_llamapane_worst_560", out, w: 560, h: 720, mkPane()); snap("04_llamapane_worst_320", out, w: 320, h: 720, mkPane())
        snap("04_studio_worst_560", out, w: 560, h: 980, mkStudio()); snap("04_studio_worst_320", out, w: 320, h: 980, mkStudio()); snap("04_studio_worst_960", out, w: 960, h: 860, mkStudio()); snap("04_studio_worst_rtl", out, w: 560, h: 900, dir: .rightToLeft, mkStudio())
        snap("05_datarecipe_worst_560", out, w: 560, h: 540, mkData()); snap("05_datarecipe_report_worst_560", out, w: 560, h: 540, scrollEnd: true, mkData()); snap("05_datarecipe_worst_rtl", out, w: 560, h: 540, dir: .rightToLeft, mkData())
        for (k, t) in [("adopt", LocalPowerToolsSheet.Tab.adopt), ("lora", .lora), ("draft", .draft), ("routines", .routines)] { snap("06_powertools_\(k)_worst", out, w: 560, h: 480, mkPower(t)) }
        snap("06_powertools_routines_rtl", out, w: 560, h: 480, dir: .rightToLeft, mkPower(.routines))
        if let a = s.sampleApps?.first, let r = s.sampleRequests?.first {
            snap("07_apppolicy_worst_520", out, w: 520, h: 560, AppPolicySheet(app: a, door: app.door, settings: set, spendSummary: .empty, onClose: {}))
            let rows = Form { AppRow(app: a, state: ("Local", .ready), effectiveRoute: .local, usesDefaultRoute: false, spendSummary: .empty, effectiveDailyLimit: nil, projectName: "Q3 Board Deck — FINAL (revised) v12", onConfigure: {}, onTogglePin: {}, onTogglePause: {}, onRemove: {}); RequestRow(request: r, sender: r.senderName ?? "Hermes", hasCloudReceipt: true, open: {}) }.formStyle(.grouped)
            snap("07_rows_worst_560", out, w: 560, h: 300, rows); snap("07_rows_worst_320", out, w: 320, h: 360, rows); snap("07_rows_worst_rtl", out, w: 560, h: 300, dir: .rightToLeft, rows)
        }
        s.mode = .one; snap("01_composer_one_560", out, w: 560, h: 190, mkComp()); snap("02_transcript_one_560", out, w: 560, h: 360, mkTurns()); snap("05_datarecipe_report_one_560", out, w: 560, h: 540, scrollEnd: true, mkData())
        if let r1 = s.sampleRequests?.first { snap("07_requestrow_one_560", out, w: 560, h: 160, Form { RequestRow(request: r1, sender: r1.senderName ?? "Hermes", hasCloudReceipt: false, open: {}) }.formStyle(.grouped)) }
        s.mode = .empty; snap("05_datarecipe_empty_560", out, w: 560, h: 540, scrollEnd: true, mkData()); snap("06_powertools_routines_empty", out, w: 560, h: 480, mkPower(.routines))
        s.mode = .demo; snap("04_studio_demo_560", out, w: 560, h: 820, mkStudio()); snap("05_datarecipe_demo_560", out, w: 560, h: 560, scrollEnd: true, mkData()); snap("06_powertools_routines_demo", out, w: 560, h: 520, mkPower(.routines))
        s.mode = .huge
        let t0 = Date(); snap("06_powertools_routines_1000", out, w: 560, h: 520, mkPower(.routines)); let dtR = Int(Date().timeIntervalSince(t0) * 1000)
        let t1 = Date(); snap("04_studio_pinned_1000", out, w: 560, h: 980, mkStudio()); let dtS = Int(Date().timeIntervalSince(t1) * 1000)
        try? "routines_1000_ms=\(dtR)\nstudio_1000_ms=\(dtS)\n".write(to: out.appending(path: "timings.txt"), atomically: true, encoding: .utf8)
        s.mode = .off
        chat.openWithoutKeychain()
        let cloudConv = Conversation(turns: [Turn(original: "Testing out my macos app", reworded: nil, answer: "OK.")])
        chat.conversations.insert(cloudConv, at: 0); chat.selection = cloudConv.id; chat.kind = .token
        let prevProjs = set.projectProfiles, prevProjID = set.activeProjectProfileID
        let demoProj = ProjectProfile(name: "regents/")
        set.projectProfiles = [demoProj] + prevProjs; set.activeProjectProfileID = demoProj.id
        defer { set.projectProfiles = prevProjs; set.activeProjectProfileID = prevProjID }
        let sel = MainWindowSelection(); sel.chatDrawerOpen = false; sel.poppedOutConversationID = nil
        let mkChat = { ChatView(chat: chat, selection: sel, showDetails: {}, showAgents: {}, showNearSettings: {}, showLlamaSettings: {}, showLocalAccessSettings: {}) }
        let mkPop = { PopoutConversationView(chat: chat, selection: sel, showDetails: {}, showAgents: {}, showNearSettings: {}, showLlamaSettings: {}, showLocalAccessSettings: {}) }
        snap("08_chat_header_900", out, w: 900, h: 120, mkChat()); snap("08_chat_header_620", out, w: 620, h: 120, mkChat()); snap("08_chat_header_480", out, w: 480, h: 480, mkChat())
        sel.poppedOutConversationID = cloudConv.id
        snap("08_chat_popout_640", out, w: 640, h: 480, mkPop()); snap("08_chat_popout_480", out, w: 480, h: 480, mkPop())
        let prevOrbioTor = set.orbioTor; defer { set.orbioTor = prevOrbioTor }
        set.orbioTor = false; snap("08_orbio_pane_560", out, w: 560, h: 420, Form { OrbioPane(orbio: app.orbioMode, settings: set, supervisor: Launch.supervisor) }.formStyle(.grouped))
        set.orbioTor = true; snap("09_orbio_tor_560", out, w: 560, h: 460, Form { OrbioPane(orbio: app.orbioMode, settings: set, supervisor: Launch.supervisor) }.formStyle(.grouped))
        set.orbioTor = prevOrbioTor
        snap("08_paste_key_560", out, w: 560, h: 420, Form { PrivateCloudPane(selectedProvider: .constant(.primeInference), settings: set, wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, payer: chat.payer, nearMode: chat.nearMode, supervisor: Launch.supervisor, download: app.download, showFunds: {}, showGeneral: {}, showStatus: {}) }.formStyle(.grouped))
        let mkLlamaPrev = { (p: LlamaPane.PreviewState) in LlamaPane(settings: set, downloads: app.downloads, adapterDownloads: app.adapterDownloads, rewording: app.download.model, preview: p).formStyle(.grouped) }
        snap("09_llamapane_spinners_780", out, w: 780, h: 1120, mkLlamaPrev(.init(checkingUpdates: true, refreshingList: true)))
        snap("09_llamapane_uptodate_780", out, w: 780, h: 1120, mkLlamaPrev(.init(updateState: .upToDate, listRefreshState: .upToDate)))
        snap("09_llamapane_new_updates_780", out, w: 780, h: 1120, mkLlamaPrev(.init(updateState: .updatesAvailable(1), listRefreshState: .added(1), newModelIDs: ["qwen4-35b-a3b-ud-q3"])))
        let baseNet = Launch.networkMonitor.snapshot
        snap("09_tor_popover_off_360", out, w: 360, h: 310, NetworkTrafficInspectorPopover(snapshot: baseNet, onOpenSecuritySettings: {}, overrideTorRunning: false, overrideLocalOnly: false))
        snap("09_tor_popover_on_360", out, w: 360, h: 310, NetworkTrafficInspectorPopover(snapshot: baseNet, onOpenSecuritySettings: {}, overrideTorRunning: true, overrideLocalOnly: false))
        snap("09_tor_popover_localonly_360", out, w: 360, h: 310, NetworkTrafficInspectorPopover(snapshot: baseNet, onOpenSecuritySettings: {}, overrideTorRunning: false, overrideLocalOnly: true))
        let prevDoorPaused = set.doorPaused; defer { set.doorPaused = prevDoorPaused }
        #if DARKBLOOM
        let menuActions = MenuPanelController.Actions(
            showChat: {}, showLocalWork: {}, showConnectedApps: {}, showLocalWorkspace: {}, showShieldedWallet: {},
            inspectDoorRequest: { _ in }, showFunds: {}, showTour: {}, showDetails: {}, showSettings: {}, showCommandWheel: {},
            checkForUpdates: {}, refreshUpdateAvailability: {}, submitPrompt: { _ in }, selectMode: { _ in }, activeMode: { .llama },
            lastChat: { nil }, continueLastChat: {}, fundsBadge: { nil }, cloudCreditGlance: { nil },
            menuStatusSnapshot: { CloakMenuStatus.Snapshot() }, showDarkbloom: {}
        )
        #else
        let menuActions = MenuPanelController.Actions(
            showChat: {}, showLocalWork: {}, showConnectedApps: {}, showLocalWorkspace: {}, showShieldedWallet: {},
            inspectDoorRequest: { _ in }, showFunds: {}, showTour: {}, showDetails: {}, showSettings: {}, showCommandWheel: {},
            checkForUpdates: {}, refreshUpdateAvailability: {}, submitPrompt: { _ in }, selectMode: { _ in }, activeMode: { .llama },
            lastChat: { nil }, continueLastChat: {}, fundsBadge: { nil }, cloudCreditGlance: { nil },
            menuStatusSnapshot: { CloakMenuStatus.Snapshot() }
        )
        #endif
        let mkMenu = { (expanded: Bool, paused: Bool) -> MenuPanelView in
            set.doorPaused = paused
            let st = MenuPanelController.PanelState(); st.showEndpoints = expanded; st.selectedMode = .llama
            return MenuPanelView(supervisor: Launch.supervisor, download: app.download, settings: set, door: app.door, indicator: app.menuBarIndicator, updateAvailability: UpdateAvailability(), state: st, actions: menuActions, dismiss: {})
        }
        snap("10_menupanel_collapsed_320", out, w: 320, h: 520, mkMenu(false, false))
        snap("10_menupanel_expanded_320", out, w: 320, h: 660, mkMenu(true, false))
        snap("10_menupanel_paused_320", out, w: 320, h: 520, mkMenu(false, true))
        set.doorPaused = prevDoorPaused
        let pausedT3: AgentApp? = try? JSONDecoder().decode(AgentApp.self, from: Data(#"{"id":"00000000-0000-0000-0000-000000000099","name":"T3","added":0,"fingerprint":"AQIDBA==","requests":0,"policy":{"route":"local","allowedAlternatives":[],"isPaused":true,"pinnedToMenuBar":false,"localOnly":true}}"#.utf8))
        let grokApp: AgentApp? = try? JSONDecoder().decode(AgentApp.self, from: Data(#"{"id":"00000000-0000-0000-0000-000000000097","name":"Grok Build","added":0,"fingerprint":"AQIDBA==","requests":12,"policy":{"route":"local","allowedAlternatives":[],"isPaused":false,"pinnedToMenuBar":false,"localOnly":false}}"#.utf8))
        let claudeApp: AgentApp? = try? JSONDecoder().decode(AgentApp.self, from: Data(#"{"id":"00000000-0000-0000-0000-000000000098","name":"Claude Code","added":0,"fingerprint":"AQIDBA==","requests":42,"policy":{"route":"local","allowedAlternatives":[],"isPaused":false,"pinnedToMenuBar":true,"localOnly":false}}"#.utf8))
        if let grokApp, let claudeApp, let pausedT3 {
            let grokTool = DetectedCodingTool(id: "grok-build", name: "Grok Build", path: "/Applications/Grok Build.app")
            let claudeTool = DetectedCodingTool(id: "claude-code", name: "Claude Code", path: "/opt/homebrew/bin/claude")
            let okCheck = Door.ConnectionCheck(ok: true, summary: "Connected", modelCount: 1, latencyMs: 26)
            let unifiedView = Form {
                Section {
                    VStack(spacing: 8) {
                        AppRow(app: grokApp, state: ("Connected", .ready), effectiveRoute: .local, usesDefaultRoute: true, spendSummary: .empty, effectiveDailyLimit: nil, projectName: nil, detectedTool: grokTool, healthCheck: okCheck, firewallEnabled: true, isMCPWired: true, activeGrantCount: 1, onConfigure: {}, onTogglePin: {}, onTogglePause: {}, onRemove: {}, onToggleMCP: {}, onRetest: {}, onDisconnect: {}, onOpenPermissions: {})
                        AppRow(app: claudeApp, state: ("Connected", .ready), effectiveRoute: .local, usesDefaultRoute: true, spendSummary: .empty, effectiveDailyLimit: nil, projectName: "Cloak", detectedTool: claudeTool, healthCheck: okCheck, firewallEnabled: true, isMCPWired: false, onConfigure: {}, onTogglePin: {}, onTogglePause: {}, onRemove: {}, onToggleMCP: {}, onRetest: {}, onDisconnect: {}, onOpenPermissions: {})
                        AppRow(app: pausedT3, state: ("Paused", .attention), effectiveRoute: .local, usesDefaultRoute: true, spendSummary: .empty, effectiveDailyLimit: nil, projectName: nil, firewallEnabled: true, pausedGrantCount: 2, onConfigure: {}, onTogglePin: {}, onTogglePause: {}, onRemove: {}, onOpenPermissions: {})
                    }.padding(.vertical, 2)
                } header: { HStack(spacing: 8) { Text("Apps"); StatusPill("Ready", .ready) } }
            }.formStyle(.grouped)
            snap("10_connected_apps_unified_720", out, w: 720, h: 480, unifiedView)
        }
        s.mode = .worst; if let rep = s.privateGuardrailReport {
            let card = Form { Section("Privacy checks") { ShieldedPrivacyChecksCard(report: rep) { _ in } } }.formStyle(.grouped)
            snap("10_guardrails_worst_560", out, w: 560, h: 360, card); snap("10_guardrails_worst_320", out, w: 320, h: 460, card)
            snap("10_guardrails_worst_rtl", out, w: 560, h: 360, dir: .rightToLeft, card); snap("10_guardrails_worst_xxl", out, w: 560, h: 520, ts: .accessibility3, card)
        }
        s.mode = .one; if let rep1 = s.privateGuardrailReport { snap("10_guardrails_one_560", out, w: 560, h: 200, Form { Section("Privacy checks") { ShieldedPrivacyChecksCard(report: rep1) { _ in } } }.formStyle(.grouped)) }
        s.mode = .demo; if let repD = s.privateGuardrailReport { snap("10_guardrails_demo_560", out, w: 560, h: 220, Form { Section("Privacy checks") { ShieldedPrivacyChecksCard(report: repD) { _ in } } }.formStyle(.grouped)) }
        let opened = ShieldedWalletOpened(walletID: "w1", privateAddress: "0zk1qyq9x2k3m4n5p6q7r8s9t0u2v3w4x5y6z7a8c9d0e2f3g4h5j6k7m8n9p0q2r3s4", publicAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", canSend: true, snapshot: nil, artifacts: .init(ready: true, cachedCircuits: ["deposit"], missingCircuits: [], pinnedCommit: "0000000"), poiPosture: "verified", rpcQuorumCount: 3, syncedBlock: 21_480_999, pendingRecoveryKeys: nil)
        let funder = ShieldedPPv2CloudWorkFunderView(wallet: .shared, opened: opened)
        snap("11_ppv2_funder_560", out, w: 560, h: 680, funder); snap("11_ppv2_funder_320", out, w: 320, h: 740, funder); snap("11_ppv2_funder_rtl", out, w: 560, h: 680, dir: .rightToLeft, funder); snap("11_ppv2_funder_xxl", out, w: 560, h: 760, ts: .accessibility3, funder)
        snap("12_send_private_600", out, w: 600, h: 710, SendToPrivateWalletSheet(initialSourceKind: .darkbloom)); snap("12_send_private_320", out, w: 320, h: 710, SendToPrivateWalletSheet(initialSourceKind: .taskmarket))
        s.mode = .off
        snap("13_secrets_broker_720", out, w: 720, h: 980, SecretsBrokerPane(settings: set, service: .shared).formStyle(.grouped))
        snap("14_cloud_gallery_960", out, w: 960, h: 880, WalletsPane(wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: set, nearMode: chat.nearMode, supervisor: Launch.supervisor, download: app.download, showFunds: {}, showGeneral: {}, showStatus: {}, openCloudProvider: { _ in }, previewHoveredProvider: .venice, previewBypassTerms: true))
        snap("14_cloud_gallery_filtered_960", out, w: 960, h: 660, WalletsPane(wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: set, nearMode: chat.nearMode, supervisor: Launch.supervisor, download: app.download, showFunds: {}, showGeneral: {}, showStatus: {}, openCloudProvider: { _ in }, previewHoveredProvider: .near, previewSelectedTypes: [.e2ee, .zdr], previewBypassTerms: true))
        snap("14_cloud_gallery_anonnet_960", out, w: 960, h: 660, WalletsPane(wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: set, nearMode: chat.nearMode, supervisor: Launch.supervisor, download: app.download, showFunds: {}, showGeneral: {}, showStatus: {}, openCloudProvider: { _ in }, previewHoveredProvider: .openGradient, previewSelectedTypes: [.anonNet], previewBypassTerms: true))
        runCloudBreakUISnapshots(out: out, app: app, set: set, store: s)
        runZcashBreakUISnapshots(out: out, store: s)
        runModelShareBreakUISnapshots(out: out, set: set)
    }

    private static func runModelShareBreakUISnapshots(out: URL, set: AppSettings) {
        let prevProf = set.securityProfile, prevOff = set.offlineSessionEnforced
        defer { set.securityProfile = prevProf; set.offlineSessionEnforced = prevOff }
        set.securityProfile = .privateCloud; set.offlineSessionEnforced = false
        let mk = { (m: BreakUIFixtureMode) in Form { ModelSharingSection(settings: set, initialExpanded: true, initialBreakUIMode: m) }.formStyle(.grouped) }
        snap("17_model_share_worst_680", out, w: 680, h: 1220, mk(.worst))
        snap("17_model_share_worst_360", out, w: 360, h: 1460, mk(.worst))
        snap("17_model_share_worst_xxl_680", out, w: 680, h: 1520, ts: .accessibility3, mk(.worst))
        snap("17_model_share_worst_rtl_680", out, w: 680, h: 1220, dir: .rightToLeft, mk(.worst))
        snap("17_model_share_worst_light_680", out, w: 680, h: 1220, scheme: .light, mk(.worst))
        snap("17_model_share_empty_680", out, w: 680, h: 620, mk(.empty))
        snap("17_model_share_one_680", out, w: 680, h: 780, mk(.one))
        let t0 = Date()
        snap("17_model_share_100plus_680", out, w: 680, h: 1220, mk(.many))
        try? "model_share_100plus_ms=\(Int(Date().timeIntervalSince(t0) * 1000))\n".write(to: out.appending(path: "model_share_timings.txt"), atomically: true, encoding: .utf8)
    }

    private static func runZcashBreakUISnapshots(out: URL, store s: BreakUIStore) {
        let mkZ = { (w: ZcashWallet) in ZcashWalletView(previewWallet: w) }
        s.mode = .demo; if let w = s.zcashWallet { snap("16_zcash_demo_680", out, w: 680, h: 1020, mkZ(w)) }
        s.mode = .empty; if let w = s.zcashWallet { snap("16_zcash_empty_680", out, w: 680, h: 680, mkZ(w)); snap("16_zcash_empty_320", out, w: 320, h: 720, mkZ(w)) }
        s.mode = .one; if let w = s.zcashWallet { snap("16_zcash_one_680", out, w: 680, h: 1080, mkZ(w)) }
        s.mode = .worst
        if let w = s.zcashWallet {
            snap("16_zcash_worst_680", out, w: 680, h: 1420, mkZ(w)); snap("16_zcash_worst_320", out, w: 320, h: 1680, mkZ(w)); snap("16_zcash_worst_960", out, w: 960, h: 1320, mkZ(w))
            snap("16_zcash_worst_xxl_680", out, w: 680, h: 1680, ts: .accessibility3, mkZ(w)); snap("16_zcash_worst_rtl_680", out, w: 680, h: 1420, dir: .rightToLeft, mkZ(w)); snap("16_zcash_worst_light_680", out, w: 680, h: 1420, scheme: .light, mkZ(w)); snap("16_zcash_worst_bottom_680", out, w: 680, h: 980, scrollEnd: true, mkZ(w))
            let seed24 = "abstract accident acoustic addition daughter elephant exercise football hospital kangaroo language mountain neighbor remember shoulder squirrel strategy tomorrow umbrella universe vacation violence wireless zebra"
            let created = BreakUIStore.decodeZ(ZcashCreatedWallet.self, ["walletId": "w-c", "mnemonic24": seed24, "unifiedAddress": w.opened?.unifiedAddress ?? "", "birthdayHeight": 12_345_678, "useQsk": true])
            let rec = try! ZcashSeedRecord.normalized(phrase: seed24, metadata: ZcashRecoveryMetadata(network: .testnet, useQsk: true, birthdayHeight: 12_345_678))
            let longMemo520 = String(repeating: "https://example.com/unbreakable-memo-segment-northwind-holdings-9f8e7d6c5b4a/", count: 7)
            let prep = BreakUIStore.decodeZ(ZcashPreparedPayment.self, ["reviewId": "rev-w1", "recipient": w.opened?.unifiedAddress ?? "", "poolEffect": "Orchard shielded → Orchard shielded (zero transparent disclosure · NU7 Ironwood · Benachrichtigungseinstellungen)", "consensusBranchId": "0xc8e71055", "routeEpoch": "ep-1", "amountZatoshis": UInt64(2_099_999_999_990_000), "feeZatoshis": 10_000, "totalZatoshis": UInt64(2_100_000_000_000_000), "expiryHeight": 12_345_678, "memo": String(longMemo520.prefix(470)) + " نور الهدى <script>alert(1)</script>", "expectedConfirmations": 1])
            let wProv = ZcashWallet(breakUIFixture: true); wProv.applyBreakUIFixture(hasWallet: true, state: .pendingOutgoing, opened: w.opened, balances: w.balances, syncState: w.syncState, receiveAddress: w.receiveAddress, history: [], transport: .directClearnetOptIn, proving: true)
            snap("16_zcash_sheet_create_580", out, w: 580, h: 560, ZcashWalletView.breakUICreateSheet(wallet: w, created: created, answers: ["abstract", "wrong", "zebra"])); snap("16_zcash_sheet_create_xxl_580", out, w: 580, h: 680, ts: .accessibility3, ZcashWalletView.breakUICreateSheet(wallet: w, created: created, answers: ["abstract", "mountain", "zebra"]))
            let wNoPack = ZcashWallet(breakUIFixture: true); wNoPack.applyBreakUIFixture(hasWallet: false, state: .locked, opened: nil, balances: nil, syncState: nil, receiveAddress: nil, history: [], transport: .torRequired, hasHelper: false)
            let zPack = Manifest.RuntimePack(id: .zcash, title: "Zcash Shielded Wallet Runtime", summary: "Isolated Rust Zcash shielded wallet worker.", archiveURL: URL(string: "https://github.com/regents-ai/cloak/releases/download/v0.10.4/anon_funds_zcash-v0.10.4-arm64.tar.gz")!, archiveSize: 28_400_000, archiveSHA256: String(repeating: "a", count: 64), parts: [.zcashWallet])
            snap("16_zcash_sheet_create_download_580", out, w: 580, h: 340, ZcashWalletView.breakUICreateSheet(wallet: wNoPack, pack: zPack, packState: .downloading(bytesDone: 16_200_000, totalBytes: 28_400_000)))
            snap("16_zcash_sheet_create_ready_dl_580", out, w: 580, h: 340, ZcashWalletView.breakUICreateSheet(wallet: wNoPack, pack: zPack, packState: .notInstalled))
            struct BreakTab: Hashable, Identifiable { let id: String }
            snap("16_private_funds_header_960", out, w: 960, h: 240, VStack(spacing: 0) { HStack(spacing: 12) { Picker("Private Funds Wallet Rail", selection: .constant("EVM Shielded")) { Text("EVM Shielded").tag("EVM Shielded"); Text("Zcash (ZEC)").tag("Zcash (ZEC)") }.pickerStyle(.segmented).labelsHidden().frame(maxWidth: 280); Spacer(); NetworkTrafficSigil() }.padding(.horizontal, 16).padding(.vertical, 8).background(.bar); Divider(); SettingsSubTabBar(tabs: ["Overview", "Privacy Pools", "Pool & Notes", "Swap", "Fund AI"].map { BreakTab(id: $0) }, selection: .constant(BreakTab(id: "Overview")), title: \.id, showsTrafficSigil: false) })
            snap("16_zcash_sheet_seed_560", out, w: 560, h: 480, ZcashWalletView.breakUISeedSheet(record: rec)); snap("16_zcash_sheet_seed_xxl_560", out, w: 560, h: 640, ts: .accessibility3, ZcashWalletView.breakUISeedSheet(record: rec))
            snap("16_zcash_sheet_restore_520", out, w: 520, h: 440, ZcashWalletView.breakUIRestoreSheet(wallet: w, phrase: "one two three four five six seven eight nine ten eleven twelve", birthday: "12345678", error: ZcashWalletError.requires24WordSeed.localizedDescription))
            snap("16_zcash_sheet_send_compose_540", out, w: 540, h: 460, ZcashWalletView.breakUISendSheet(wallet: w, recipient: w.opened?.unifiedAddress ?? "", amount: "20999999.99990000", memo: longMemo520))
            snap("16_zcash_sheet_send_review_540", out, w: 540, h: 640, ZcashWalletView.breakUISendSheet(wallet: wProv, prepared: prep)); snap("16_zcash_sheet_send_review_xxl_540", out, w: 540, h: 720, ts: .accessibility3, ZcashWalletView.breakUISendSheet(wallet: wProv, prepared: prep))
            snap("16_zcash_sheet_endpoint_500", out, w: 500, h: 380, ZcashWalletView.breakUIEndpointSheet(wallet: w)); snap("16_zcash_sheet_recovery_500", out, w: 500, h: 360, ZcashWalletView.breakUIRecoverySheet(wallet: w))
            snap("16_zcash_sheet_guide_560", out, w: 560, h: 540, ZcashWalletView.breakUIGuideSheet()); snap("16_zcash_sheet_guide_xxl_560", out, w: 560, h: 640, ts: .accessibility3, ZcashWalletView.breakUIGuideSheet())
        }
        let wSync = ZcashWallet(breakUIFixture: true); wSync.applyBreakUIFixture(hasWallet: true, state: .synchronizing(height: 2_845_678, tip: 2_900_000), opened: s.zcashWallet?.opened, balances: s.zcashWallet?.balances, syncState: BreakUIStore.decodeZ(ZcashSyncState.self, ["status": "syncing", "syncedHeight": 2_845_678, "chainTipHeight": 2_900_000]), receiveAddress: s.zcashWallet?.receiveAddress, history: [], transport: .torRequired, torBootstrapping: true)
        snap("16_zcash_syncing_320", out, w: 320, h: 620, mkZ(wSync))
        let wLocked = ZcashWallet(breakUIFixture: true); wLocked.applyBreakUIFixture(hasWallet: true, state: .offline, opened: nil, balances: nil, syncState: nil, receiveAddress: nil, history: [], transport: .offline)
        snap("16_zcash_locked_offline_560", out, w: 560, h: 520, mkZ(wLocked))
        s.mode = .huge; let t0 = Date(); if let wH = s.zcashWallet { snap("16_zcash_1000_680", out, w: 680, h: 980, mkZ(wH)) }
        try? "zcash_1000_ms=\(Int(Date().timeIntervalSince(t0) * 1000))\n".write(to: out.appending(path: "zcash_timings.txt"), atomically: true, encoding: .utf8)
    }

    private static func runCloudBreakUISnapshots(out: URL, app: AppDelegate, set: AppSettings, store s: BreakUIStore) {
        let chat = app.conversations, prevProf = set.securityProfile, prevTermsVer = set.walletTermsVersion, prevVP = set.venicePays, prevSP = set.surplusPays, prevTor = set.tokenTor, prevOT = set.orbioTor
        defer { set.securityProfile = prevProf; set.walletTermsVersion = prevTermsVer; set.venicePays = prevVP; set.surplusPays = prevSP; set.tokenTor = prevTor; set.orbioTor = prevOT; s.mode = .off; s.direction = .ltr }
        set.securityProfile = .privateCloud; set.walletTermsVersion = AppSettings.currentWalletTermsVersion; set.tokenTor = false; set.orbioTor = false
        let mkOv = { (hov: SettingsView.CloudProviderTab?) in WalletsPane(wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: set, nearMode: chat.nearMode, supervisor: Launch.supervisor, download: app.download, showFunds: {}, showGeneral: {}, showStatus: {}, openCloudProvider: { _ in }, previewHoveredProvider: hov, previewBypassTerms: true) }
        s.mode = .worst; s.direction = .ltr
        snap("15_cloud_overview_worst_960", out, w: 960, h: 1120, mkOv(.venice)); snap("15_cloud_overview_worst_560", out, w: 560, h: 1120, mkOv(.venice)); snap("15_cloud_overview_worst_320", out, w: 320, h: 1120, mkOv(.venice))
        snap("15_cloud_overview_worst_xxl_960", out, w: 960, h: 1240, ts: .accessibility3, mkOv(.venice)); snap("15_cloud_overview_worst_rtl_960", out, w: 960, h: 1120, dir: .rightToLeft, mkOv(.venice))
        let topBar = CloudProviderTopBar(allowedTabs: SettingsView.CloudProviderTab.allCases, selection: .constant(.openGradient))
        snap("15_cloud_topbar_worst_560", out, w: 560, h: 64, topBar); snap("15_cloud_topbar_worst_320", out, w: 320, h: 64, topBar); snap("15_cloud_topbar_worst_xxl_560", out, w: 560, h: 84, ts: .accessibility3, topBar); snap("15_cloud_topbar_worst_rtl_560", out, w: 560, h: 64, dir: .rightToLeft, topBar)
        snap("15_cloud_disabled_560", out, w: 560, h: 240, PrivateCloudDisabledPane(profile: .localOnly, showGeneral: {}).formStyle(.grouped))
        snap("15_cloud_terms_640", out, w: 640, h: 620, WalletTermsGateView(settings: set, readOnly: false, embeddedInForm: false)); snap("15_cloud_terms_320", out, w: 320, h: 620, WalletTermsGateView(settings: set, readOnly: false, embeddedInForm: false))
        if let orb = s.cloudOrbioMode {
            let mkO = { (sec: OrbioPane.SuiteSection) in Form { OrbioPane(orbio: orb, settings: set, supervisor: Launch.supervisor, previewSection: sec) }.formStyle(.grouped) }
            snap("15_cloud_orbio_priv_worst_680", out, w: 680, h: 1180, mkO(.incognito)); snap("15_cloud_orbio_priv_worst_360", out, w: 360, h: 1180, mkO(.incognito)); snap("15_cloud_orbio_priv_worst_xxl_680", out, w: 680, h: 1240, ts: .accessibility3, mkO(.incognito))
            snap("15_cloud_orbio_tools_worst_680", out, w: 680, h: 860, mkO(.tools)); snap("15_cloud_orbio_infra_worst_680", out, w: 680, h: 860, mkO(.infra))
            snap("15_cloud_orbio_receipt_worst_480", out, w: 480, h: 560, OrbioReceiptSheet(receipt: s.cloudOrbioReceipt, onClose: {})); snap("15_cloud_orbio_receipt_worst_320", out, w: 320, h: 560, OrbioReceiptSheet(receipt: s.cloudOrbioReceipt, onClose: {}))
        }
        if let og = s.cloudOpenGradientMode {
            let mkG = { (t: Int) in Form { OpenGradientPane(og: og, settings: set, previewTab: t) }.formStyle(.grouped) }
            snap("15_cloud_og_ohttp_worst_680", out, w: 680, h: 1020, mkG(0)); snap("15_cloud_og_ohttp_worst_360", out, w: 360, h: 1020, mkG(0))
            snap("15_cloud_og_x402_worst_680", out, w: 680, h: 1020, mkG(1)); snap("15_cloud_og_x402_worst_360", out, w: 360, h: 1020, mkG(1))
            snap("15_cloud_og_tees_worst_xxl_680", out, w: 680, h: 1020, ts: .accessibility3, mkG(2)); snap("15_cloud_og_tees_worst_rtl_680", out, w: 680, h: 1020, dir: .rightToLeft, mkG(2))
        }
        if let sur = s.cloudSurplusMode(supervisor: Launch.supervisor, settings: set) {
            let mkS = { Form { SurplusFundsSections(surplus: sur, settings: set, running: true) }.formStyle(.grouped) }
            set.surplusPays = .wallet; snap("15_cloud_surplus_wallet_worst_680", out, w: 680, h: 1080, mkS()); snap("15_cloud_surplus_wallet_worst_360", out, w: 360, h: 1080, mkS()); snap("15_cloud_surplus_wallet_worst_xxl_680", out, w: 680, h: 1180, ts: .accessibility3, mkS())
            set.surplusPays = .key; snap("15_cloud_surplus_key_worst_360", out, w: 360, h: 640, mkS())
        }
        if let ven = s.cloudVeniceMode(supervisor: Launch.supervisor, settings: set) {
            let mkV = { Form { VeniceFundsSections(venice: ven, settings: set, running: true) }.formStyle(.grouped) }
            set.venicePays = .key; snap("15_cloud_venice_key_worst_680", out, w: 680, h: 1040, mkV()); snap("15_cloud_venice_key_worst_360", out, w: 360, h: 1040, mkV()); snap("15_cloud_venice_key_worst_xxl_680", out, w: 680, h: 1160, ts: .accessibility3, mkV())
            set.venicePays = .wallet; snap("15_cloud_venice_wallet_worst_680", out, w: 680, h: 980, mkV()); snap("15_cloud_venice_wallet_worst_360", out, w: 360, h: 980, mkV())
        }
        let mkPriv = { (p: SettingsView.CloudProviderTab) in PrivateCloudPane(selectedProvider: .constant(p), settings: set, wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, payer: chat.payer, nearMode: chat.nearMode, supervisor: Launch.supervisor, download: app.download, showFunds: {}, showGeneral: {}, showStatus: {}).formStyle(.grouped) }
        snap("15_cloud_compat_chutes_worst_360", out, w: 360, h: 720, mkPriv(.chutes)); snap("15_cloud_compat_chutes_worst_xxl_560", out, w: 560, h: 860, ts: .accessibility3, mkPriv(.chutes)); snap("15_cloud_compat_engy_560", out, w: 560, h: 820, mkPriv(.engy)); snap("15_cloud_compat_openrouter_560", out, w: 560, h: 820, mkPriv(.openRouter)); snap("15_cloud_near_worst_360", out, w: 360, h: 820, mkPriv(.near))
        if let arc = s.cloudArcMode(supervisor: Launch.supervisor, settings: set) {
            let mkA = { Form { ArcFundsSections(arc: arc, veniceAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", settings: set) }.formStyle(.grouped) }
            snap("15_cloud_arc_worst_680", out, w: 680, h: 1120, mkA()); snap("15_cloud_arc_worst_360", out, w: 360, h: 1120, mkA())
            let br = CrossRailBridgeSheet(supervisor: Launch.supervisor, settings: set, wallet: chat.wallet, veniceMode: chat.veniceMode, arcMode: arc, payer: chat.payer, openZkAPITab: nil, onClose: {})
            snap("15_cloud_bridge_worst_620", out, w: 620, h: 640, br); snap("15_cloud_bridge_worst_xxl_620", out, w: 620, h: 640, ts: .accessibility3, br)
            let rec = WalletRecoverySheet(wallet: chat.wallet, veniceMode: s.cloudVeniceMode(supervisor: Launch.supervisor, settings: set) ?? chat.veniceMode, surplusMode: s.cloudSurplusMode(supervisor: Launch.supervisor, settings: set), arcMode: arc)
            snap("15_cloud_recovery_worst_580", out, w: 580, h: 520, rec); snap("15_cloud_recovery_worst_xxl_580", out, w: 580, h: 520, ts: .accessibility3, rec)
        }
        let mkAct = { Form { CloudActivityView(conversations: [], initialSpendReceipts: [], loadAllSpendReceipts: nil) }.formStyle(.grouped) }
        snap("15_cloud_activity_worst_680", out, w: 680, h: 980, mkAct()); snap("15_cloud_activity_worst_360", out, w: 360, h: 980, mkAct()); snap("15_cloud_activity_worst_xxl_680", out, w: 680, h: 1080, ts: .accessibility3, mkAct())
        s.mode = .empty; snap("15_cloud_overview_empty_960", out, w: 960, h: 860, mkOv(nil)); snap("15_cloud_activity_empty_680", out, w: 680, h: 520, mkAct())
        s.mode = .one; snap("15_cloud_overview_one_960", out, w: 960, h: 960, mkOv(.venice)); snap("15_cloud_activity_one_680", out, w: 680, h: 640, mkAct())
        s.mode = .demo; snap("15_cloud_overview_demo_960", out, w: 960, h: 960, mkOv(.venice))
        s.mode = .huge
        let tO = Date(); if let orbH = s.cloudOrbioMode { snap("15_cloud_orbio_gw_1000_680", out, w: 680, h: 920, Form { OrbioPane(orbio: orbH, settings: set, supervisor: Launch.supervisor, previewSection: .gateway) }.formStyle(.grouped)) }; let dtO = Int(Date().timeIntervalSince(tO) * 1000)
        let tG = Date(); if let ogH = s.cloudOpenGradientMode { snap("15_cloud_og_tees_1000_680", out, w: 680, h: 920, Form { OpenGradientPane(og: ogH, settings: set, previewTab: 2) }.formStyle(.grouped)) }; let dtG = Int(Date().timeIntervalSince(tG) * 1000)
        let tA = Date(); snap("15_cloud_activity_1000_680", out, w: 680, h: 920, mkAct()); let dtA = Int(Date().timeIntervalSince(tA) * 1000)
        try? "orbio_1000_ms=\(dtO)\nog_1000_ms=\(dtG)\nactivity_1000_ms=\(dtA)\n".write(to: out.appending(path: "cloud_timings.txt"), atomically: true, encoding: .utf8)
    }
}
#endif
