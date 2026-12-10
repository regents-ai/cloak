#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
import CloakChat; import CloakDoor; import CloakFFI; import Foundation; import Observation; import SwiftUI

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
    private static func snap<V: View>(_ name: String, _ out: URL, w: CGFloat, h: CGFloat, dir: LayoutDirection = .leftToRight, ts: DynamicTypeSize = .medium, scrollEnd: Bool = false, _ view: V) {
        let prevDir = BreakUIStore.shared.direction; BreakUIStore.shared.direction = dir == .rightToLeft ? .rtl : .ltr; defer { BreakUIStore.shared.direction = prevDir }
        let host = NSHostingView(rootView: view.environment(\.layoutDirection, dir).environment(\.dynamicTypeSize, ts).environment(\.colorScheme, .dark).frame(width: w, height: h).background(Color(nsColor: .windowBackgroundColor)))
        let win = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: w, height: h), styleMask: [.borderless], backing: .buffered, defer: false)
        win.appearance = NSAppearance(named: .darkAqua); win.contentView = host; host.frame = NSRect(x: 0, y: 0, width: w, height: h)
        win.displayIfNeeded(); host.layoutSubtreeIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.08))
        if scrollEnd { scrollBottom(host); RunLoop.main.run(until: Date().addingTimeInterval(0.05)) }
        host.layoutSubtreeIfNeeded()
        if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) { host.cacheDisplay(in: host.bounds, to: rep); try? rep.representation(using: .png, properties: [:])?.write(to: out.appending(path: "\(name).png")) }
        win.orderOut(nil)
    }
    static func run(outDir: String, app: AppDelegate) {
        let out = URL(filePath: outDir); try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let s = BreakUIStore.shared, pm = s.mode, pd = s.direction; defer { s.mode = pm; s.direction = pd }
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
        snap("14_cloud_gallery_filtered_960", out, w: 960, h: 660, WalletsPane(wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: set, nearMode: chat.nearMode, supervisor: Launch.supervisor, download: app.download, showFunds: {}, showGeneral: {}, showStatus: {}, openCloudProvider: { _ in }, previewHoveredProvider: .near, previewSelectedTypes: [.verifiablyPrivate], previewBypassTerms: true))
    }
}
#endif
