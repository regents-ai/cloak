#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
import CloakAntseed; import CloakChat; import CloakControl; import CloakDoor; import CloakFFI; import CloakSupervisor; import Foundation; import Observation; import SwiftUI

enum BreakUIDatasetMode: String, CaseIterable, Identifiable {
    case off = "Off", demo = "Demo", worst = "Worst case", empty = "Empty", one = "One", huge = "1,000 rows"
    var id: Self { self }
}
enum BreakUITaskmarketPreset: String, CaseIterable, Identifiable {
    case none = "Default"
    case noWallet = "No Wallet"
    case unfunded = "Unfunded $0"
    case rpcError = "RPC Error"
    case noLocalModel = "No Local Model"
    case offlineSession = "Offline Session"
    case wrongNetwork = "Wrong Network"
    case commitmentCapFull = "Cap Full"
    case evaluatorTask = "Evaluator Task"
    case lockedPrivateTask = "Locked Private"
    var id: Self { self }
}
enum BreakUIDirection: String, CaseIterable, Identifiable { case ltr = "LTR", rtl = "RTL"; var id: Self { self } }
struct BreakUIPrivateCardOverride {
    let rail: PrivateFundsRail
    let symbol: String
    let badge: String
    let badgeColor: Color
    let subtitle: String
    let websiteURL: URL?
}

typealias PqaiBreakUIOverride = PqaiEthereumSession.Snapshot

struct BreakUIArkhaiOverride {
    var storage: ArkhaiDraft.StorageState
    var pasteRejected = false
    var snapshot: ArkhaiSnapshotDTO? = nil
    var route: ComputeRouteRecommendationDTO? = nil
    var walletLabel: String? = nil
    var walletAddress: String? = nil
    var walletStatus: ArkhaiWalletStatusDTO? = nil
    var liveOrderbook: LiveOrderbookSnapshotDTO? = nil
    var ephemeralNodeSpec: EphemeralNodeSpecDTO? = nil
    var shieldedFundingPlan: ShieldedFundingPlanDTO? = nil
    var bountyMargin: BountyMarginReportDTO? = nil
}

struct BreakUIBioExtras {
    let roles: [LabRoleAssignmentDTO]
    let provenance: [LabProvenanceRecordDTO]
    let stagedPayload: StagedSciencePayloadDTO?
    let researchPreview: BioResearchPreviewResponseDTO?
}

@MainActor @Observable
final class BreakUIStore {
    static let shared = BreakUIStore()
    static let showBarKey = "sh.regents.cloak.dev.breakUI.showBar"
    private static let modeKey = "sh.regents.cloak.dev.breakUI.mode", dirKey = "sh.regents.cloak.dev.breakUI.dir", tmPresetKey = "sh.regents.cloak.dev.breakUI.tmPreset"
    var mode: BreakUIDatasetMode { didSet { UserDefaults.standard.set(mode.rawValue, forKey: Self.modeKey) } }
    var direction: BreakUIDirection { didSet { UserDefaults.standard.set(direction.rawValue, forKey: Self.dirKey) } }
    var taskmarketPreset: BreakUITaskmarketPreset { didSet { UserDefaults.standard.set(taskmarketPreset.rawValue, forKey: Self.tmPresetKey) } }
    var isActive: Bool { mode != .off }
    var layoutDirection: LayoutDirection { direction == .rtl ? .rightToLeft : .leftToRight }
    init() {
        mode = UserDefaults.standard.string(forKey: Self.modeKey).flatMap(BreakUIDatasetMode.init(rawValue:)) ?? .off
        direction = UserDefaults.standard.string(forKey: Self.dirKey).flatMap(BreakUIDirection.init(rawValue:)) ?? .ltr
        taskmarketPreset = UserDefaults.standard.string(forKey: Self.tmPresetKey).flatMap(BreakUITaskmarketPreset.init(rawValue:)) ?? .none
    }
    private static func decode<T: Decodable>(_ raw: String) -> T? { try? JSONDecoder().decode(T.self, from: Data(raw.utf8)) }
    private static func enc(_ obj: Any) -> String { (try? String(data: JSONSerialization.data(withJSONObject: obj), encoding: .utf8)) ?? "{}" }

    var bioBreakTuple: (ScienceWorkspaceSnapshotDTO, [LabFileEntryDTO])? {
        guard mode != .off else { return nil }
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1000 : 2))
        let projs: [[String: Any]] = (0..<n).map { i in
            let title: String = !isW ? "Study #\(i + 1)" : (i == 0 ? "Aleksandra Wiśniewska-Kowalczyk · [x](https://evil.test)" : (i == 1 ? "Line one\nLine two — Benachrichtigungseinstellungen" : (i == 2 ? "J" : "   ")))
            let summary: String = !isW ? "Literature synthesis." : (i == 2 ? "" : "<script>alert(1)</script> **bold** &amp; نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 王秀英 · 👩🏽‍💻 Priya")
            let cites: Int = mode == .one ? 1 : (!isW ? 14 : (i == 0 ? 1_284_000 : (i == 1 ? 0 : 1)))
            return [
                "projectId": "ol-\(i)", "title": title, "hypothesisSummary": summary,
                "evidenceState": "documented", "citationCount": cites, "browserUrl": "https://openlabs.bio",
            ]
        }
        let files: [[String: Any]] = (0..<n).map { i in
            let path: String = !isW ? "bib_\(i).md" : (i == 0 ? "data/Q3 Board Deck — FINAL (revised) v12 [approved by legal]_\(i).pdf" : (i == 1 ? "IMG_20250914_183022_HDR_portrait_edited_edited.HEIC" : "a.csv"))
            let version: Int = mode == .one ? 1 : (isW ? 1_284 + i : i + 1)
            let sizeBytes: Int = mode == .one ? 1 : (isW ? 987_654_321 : 1_420)
            let badge: Any = i == 0
                ? "Agent Contribution · 👩🏽‍💻 Priya"
                : (isW && i == 1 ? ("bartholomew.fitzgerald@northwind-industries-holdings.example.com" as Any) : NSNull())
            return [
                "fileId": "f-\(i)", "path": path, "version": version, "sizeBytes": sizeBytes,
                "contentSha256": String(repeating: "a", count: 64), "encryptedLocally": false,
                "encryptionLabel": "Private label on server · Local encryption NOT verified (not zero-knowledge)",
                "agentContributionBadge": badge,
            ]
        }
        let labs: [[String: Any]] = n == 0 ? [] : [
            ["labId": "mol-local-draft-lab", "name": isW ? "Benachrichtigungseinstellungen Local Lab · نور الهدى" : "Local Draft Lab", "category": "localDraft", "summary": isW ? "Đặng Thị Ngọc Hân · <script>alert(1)</script>" : "Local encrypted draft room.", "chainId": 8453, "contractAddress": "0xECdF4f05384056507485C90aeAb0a83268760D6E", "evidenceState": "sourceObserved", "privacyNote": "Private · Encrypted locally · Key access: Contributors + Owner · Molecule key service involved"],
            ["labId": "mol-base-observed", "name": isW ? "Aleksandra Wiśniewska-Kowalczyk Base Lab" : "Observed Base Lab", "category": "observedReadOnly", "summary": "Read-only observed contract.", "chainId": 8453, "contractAddress": "0x000000000000000000000000000000000000dEaD", "evidenceState": "sourceObserved", "privacyNote": "Read-only until officially verified."],
        ]
        let identities: [[String: Any]] = n == 0 ? [] : [
            ["kind": "cloakUser", "label": isW ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "Cloak User (Touch ID)", "configured": true, "configuredHint": "Touch ID / macOS user", "configurableInGui": false],
            ["kind": "bioServiceIdentity", "label": "Bio Service Identity", "configured": !isW, "configuredHint": isW ? NSNull() : "Saved 2026-12-14", "configurableInGui": true],
            [
                "kind": "moleculeApiCredential",
                "label": "Molecule Owner API",
                "configured": !isW,
                "configuredHint": isW ? NSNull() : "Saved 2026-12-14",
                "configurableInGui": true,
            ],
            [
                "kind": "moleculeAgentContributor",
                "label": "Molecule Agent Contributor",
                "configured": !isW,
                "configuredHint": NSNull(),
                "configurableInGui": true,
            ],
            [
                "kind": "cloakWallet",
                "label": "Dedicated Bio Wallet",
                "configured": false,
                "configuredHint": NSNull(),
                "configurableInGui": false,
            ],
        ]
        let research: [[String: Any]] = (0..<min(n, 15)).map { i in [
            "researchId": "res-\(i)", "question": isW ? "What explains Benachrichtigungseinstellungen folding in [x](https://evil.test) #\(i)?" : "Ubiquitin conformational ensemble #\(i + 1)",
            "synthesisMarkdown": isW ? "نور الهدى · <script>alert(1)</script> synthesis summary." : "Verified local literature synthesis.",
            "authorIdentity": isW ? "Aleksandra Wiśniewska-Kowalczyk · 👩🏽‍💻 Priya" : "Research Persona",
            "peerReviewStatus": i == 0 ? "peerReviewed" : "preprint", "correctnessAssessment": "Evidence-grounded",
            "citations": ["https://doi.org/10.1000/bio.\(i)", "https://openlabs.bio/study/\(i)"],
        ] }
        let drafts: [[String: Any]] = n == 0 ? [] : [[
            "draftId": "ol-draft-0",
            "title": isW ? "Benachrichtigungseinstellungen · <script>alert(1)</script>" : "OpenLabs Senolytics Summary",
            "body": "Clean literature draft.",
            "citations": ["DOI:10.1000/bio.0"],
            "frozenSha256": String(repeating: "d", count: 64),
            "readyForReview": !isW,
            "browserUrl": "https://openlabs.bio",
        ]]
        let launches: [[String: Any]] = (0..<min(n, 25)).map { i in
            let name: String = !isW ? "Senolytic Replication #\(i + 1)" : (i == 0 ? "Aleksandra Wiśniewska-Kowalczyk Biomarker Cohort #\(i)" : (i == 1 ? "J" : "Line one\nLine two Cohort #\(i)"))
            let thesis: String = !isW ? "Open biomarker replication cohort." : (i == 1 ? "" : "نور الهدى · <script>alert(1)</script> Meta-analysis thesis.")
            let funding: String = isW && i == 1 ? "" : "Read-only preview · Writes disabled"
            return [
                "launchId": "bio-launch-\(i)", "name": name, "thesisSummary": thesis, "fundingStatus": funding,
                "chainId": 8453, "contractAddress": "0xECdF4f05384056507485C90aeAb0a83268760D6E",
                "evidenceState": "sourceObserved", "writeSupported": false, "watched": i == 0, "browserUrl": "https://app.bio.xyz",
            ]
        }
        let tokenization: [[String: Any]] = n == 0 ? [] : [[
            "targetId": "mol-base-labs-8453",
            "title": isW ? "Base Labs OclTokenizer — Benachrichtigungseinstellungen" : "Molecule Base Labs (OclTokenizer · Chain 8453)",
            "onchainState": [
                "protocol": "base-labs", "chainId": 8453, "chainName": "Base", "contractName": "OclTokenizer",
                "contractAddress": "0x62F532C3f563D974deEc103AAb8cC597f4f9c84E", "eip55Verified": true,
                "evidenceState": "sourceObserved", "writeSupported": false,
                "observedSummary": "Third-party observed Base Labs tokenizer; strictly read-only.",
            ],
            "legalRights": [
                "rightsInterpretation": "Rights interpretation: Not computed by Cloak",
                "computesPatentOwnershipPct": false, "agentCanAcceptLegalTerms": false,
                "ownershipWarning": "Holding a LabNFT or IP Token does not establish legal patent ownership.",
                "browserHandoffUrl": "https://app.molecule.xyz",
            ],
        ]]
        let contracts: [[String: Any]] = (0..<min(n, 30)).map { i in [
            "name": isW ? "MoleculeLabRegistryV\(i) — Benachrichtigungseinstellungen" : "Molecule Contract #\(i + 1)",
            "chainId": 8453, "address": String(format: "0x%040x", i + 0xECDF), "evidenceState": "sourceObserved",
        ] }
        let ops: [[String: Any]] = (0..<min(n, 25)).map { i in
            let kind: String = switch i {
            case 0: "moleculeStageUpload"
            case 1: "moleculeTokenizationProposal"
            case 2: "stageOpenLabsPost"
            default: "moleculeRoleChange"
            }
            let phase: String = switch i {
            case 0, 1: "prepared"
            case 2: "approved"
            case 3: "reconciling"
            default: "completed"
            }
            let privacy: String = i == 1 ? "legal" : "publish"
            let summary = isW
                ? "Stage Q3 Board Deck — FINAL v12_\(i).pdf\n<script>alert(1)</script>"
                : "Stage literature bibliography #\(i + 1)"
            return [
                "opId": "op-\(i)", "kind": kind, "phase": phase, "privacyProfile": privacy,
                "payloadSha256": String(repeating: "c", count: 64),
                "summary": summary,
                "exactEffect": isW && i == 1 ? "" : "Local staging only (zero egress).",
                "proposedBy": isW
                    ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com"
                    : "Claude Code",
            ]
        }
        let snapObj: [String: Any] = ["networkGate": ["allowed": false, "viaTor": false, "reason": isW ? "Paramètres [x](https://evil.test)" : "Local-only."], "envelopeVerified": false, "rightsInterpretation": "Rights interpretation: Not computed by Cloak", "identities": identities, "openlabs": projs, "openlabsDrafts": drafts, "cachedResearch": research, "labs": labs, "launches": launches, "tokenization": tokenization, "contracts": contracts, "operations": ops]
        guard let s: ScienceWorkspaceSnapshotDTO = Self.decode(Self.enc(snapObj)), let f: [LabFileEntryDTO] = Self.decode(Self.enc(files)) else { return nil }
        return (s, f)
    }

    var bioBreakExtras: BreakUIBioExtras? {
        guard mode != .off else { return nil }
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 40 : 4))
        let roleNames = [
            "bartholomew.fitzgerald@northwind-industries-holdings.example.com",
            "Aleksandra Wiśniewska-Kowalczyk",
            "Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya",
            "J",
            "نور الهدى عبد الرحمن · 王秀英",
        ]
        let rolesRaw: [[String: Any]] = (0..<n).map { i in [
            "labId": "mol-local-draft-lab",
            "memberId": isW ? roleNames[i % roleNames.count] : (i == 0 ? "local-owner" : "researcher-\(i)"),
            "role": i == 0 ? "owner" : (i % 3 == 1 ? "agentContributor" : (i % 3 == 2 ? "contributor" : "viewer")),
            "assignedBy": "Cloak Owner",
        ] }
        let provRaw: [[String: Any]] = (0..<min(n, 4)).map { i in [
            "fileId": "f-\(i)", "labId": "mol-local-draft-lab",
            "path": isW ? "data/Q3 Board Deck — FINAL (revised) v12 [approved by legal]_\(i).pdf" : "bib_\(i).md",
            "latestVersion": isW ? 1_284 : 2,
            "authorIdentity": isW ? "Christopher Alexander Montgomery III · 👩🏽‍💻 Priya" : "Research Persona",
            "agentContributionBadge": i == 0 ? "Agent Contribution · Claude Code" : NSNull(),
            "serviceModelProvenance": isW ? "BioEmu2-MLX (bios-labs/BioEmu2-MLX · local Metal)" : "Local analysis",
            "citations": ["https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a?tab=comments&filter=unresolved"],
            "revisions": (0..<(isW ? 10 : 2)).map { r in
                [
                    "version": isW ? 1_284 - r : 2 - r,
                    "contentSha256": String(repeating: r % 2 == 0 ? "b" : "a", count: 64),
                    "sizeBytes": isW ? 987_654_321 : 2_048,
                    "authorIdentity": isW ? "Aleksandra Wiśniewska-Kowalczyk\nLine two" : (r == 0 ? "Claude Code" : "Research Persona"),
                ]
            },
        ] }
        let stagedRaw: [String: Any]? = mode == .empty ? nil : [
            "stageId": "stg-0", "labId": "mol-local-draft-lab",
            "fileName": isW ? "Q3 Board Deck — FINAL (revised) v12 [approved by legal].pdf" : "ubiquitin-ensemble-summary.md",
            "sizeBytes": mode == .one ? 1 : (isW ? 987_654_321 : 4_096),
            "frozenSha256": String(repeating: "e", count: 64),
            "readyForReview": !isW,
            "disclosure": [
                "payloadSha256": String(repeating: "e", count: 64),
                "exactPreview": isW ? "Sample <script>alert(1)</script> bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "# Ubiquitin 1UBQ Summary\n20 conformations sampled locally on Apple Silicon.",
                "reversible": !isW,
                "leakScan": [
                    "passed": !isW,
                    "secretCount": isW ? 2 : 0,
                    "piiCount": isW ? 1 : 0,
                    "binaryUnscanned": false,
                    "privateTermHits": isW ? ["CMPD-409", "TARGET-X"] : [],
                    "corpusOverlapHits": isW ? ["local-assay-notes.md"] : [],
                    "findings": isW ? ["Detected API token pattern in line 4", "Matched private term CMPD-409"] : [],
                ],
                "metadataScrubbed": [
                    "scrubbed": true, "format": "markdown",
                    "removedFields": isW ? ["Author", "GPS", "HostPath", "Software"] : ["Author"],
                ],
            ],
        ]
        let previewRaw: [String: Any]? = !isW ? nil : [
            "mode": "Local Disclosure Preview",
            "note": "Nothing leaves this Mac until you approve.",
            "disclosurePreview": [
                "payloadSha256": String(repeating: "f", count: 64),
                "exactPreview": "Query: Benachrichtigungseinstellungen folding in https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a?tab=comments&filter=unresolved",
                "reversible": false,
            ],
        ]
        let roles: [LabRoleAssignmentDTO] = Self.decode(Self.enc(rolesRaw)) ?? []
        let prov: [LabProvenanceRecordDTO] = Self.decode(Self.enc(provRaw)) ?? []
        let staged: StagedSciencePayloadDTO? = stagedRaw.flatMap { Self.decode(Self.enc($0)) }
        let preview: BioResearchPreviewResponseDTO? = previewRaw.flatMap { Self.decode(Self.enc($0)) }
        return BreakUIBioExtras(roles: roles, provenance: prov, stagedPayload: staged, researchPreview: preview)
    }

    var notebookBreakSnapshot: NotebookLibrarySnapshotDTO? {
        guard mode != .off else { return nil }
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1000 : 2))
        let perm: [String: Any] = [
            "readSource": true,
            "proposeEdits": isW,
            "commitEdits": isW,
            "runCells": isW,
            "installPackages": false,
            "readGrantedFiles": isW,
            "publish": false,
        ]
        let samplePub: [[String: Any]] = (0..<(isW ? 8 : 1)).map { pIdx in [
            "proposalId": "pub-\(pIdx)", "documentId": "nb-0",
            "hubUrl": isW ? "https://hub.northwind-industries-holdings.example.com/benachrichtigungseinstellungen" : "https://hub.lab.example",
            "remoteProject": isW ? "Benachrichtigungseinstellungen [x](https://evil.test)" : "aging-lab",
            "payloadSha256": String(repeating: "c", count: 64), "localDocumentRevision": isW ? 1284 : 1,
            "proposedBy": isW ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "Claude Code", "status": "prepared",
            "disclosure": [
                "hubUrl": "https://hub.lab.example", "remoteProject": "aging-lab",
                "includedFiles": ["notebook.py"], "excludedFiles": [".env"],
                "excludedPatterns": [".env", ".venv/"], "dependencies": ["polars>=1.0"],
                "payloadSha256": String(repeating: "c", count: 64), "byteLen": 512,
                "readyForPublish": !isW, "disclosureNotice": "Python kernel RAM is never synced to marimoHub.",
            ],
            "transportNote": "Awaiting human review before Hub transfer.",
        ] }
        let docs: [[String: Any]] = (0..<n).map { i in
            let title: String = !isW ? "BioEmu2 #\(i + 1)" : (i == 0 ? "Benachrichtigungseinstellungen [x](https://evil.test)" : (i == 1 ? "Line one\nLine two · نور الهدى عبد الرحمن" : (i == 2 ? "J" : "   ")))
            let deps: [String] = isW ? (0..<30).map { "bio-pkg-\($0)>=1.0" } : ["polars>=1.0"]
            let grants: [[String: Any]] = (isW && i == 0) ? (0..<30).map { gIdx in [
                "grantId": "g-\(gIdx)", "path": "/Users/bartholomew.fitzgerald/Q3 Board Deck — FINAL v\(gIdx).pdb",
                "label": gIdx == 0 ? "Line one\nLine two.pdb" : "dataset_\(gIdx).pdb", "readOnly": true,
            ] } : []
            let cellCode: String = isW ? "# <script>alert(1)</script> https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a?tab=comments&filter=unresolved" : "import marimo as mo"
            let propCode: String = isW ? "# <script>alert(1)</script>\n# https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a?tab=comments&filter=unresolved\nmo.md('ok')" : "import marimo as mo\nmo.md('RMSD: 1.4 Å')"
            let propRationale: String = isW ? "Benachrichtigungseinstellungen — bartholomew.fitzgerald@northwind-industries-holdings.example.com [x](https://evil.test)" : "Add local RMSD summary"
            let propBy: String = isW ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "Claude Code"
            let proposedEdits: [[String: Any]] = i == 0 ? (0..<(isW ? 6 : 1)).map { eIdx in
                [
                    "proposalId": "p-\(eIdx)",
                    "cellId": "c-0",
                    "proposedCode": propCode,
                    "rationale": propRationale,
                    "proposedBy": propBy,
                    "committed": false,
                ]
            } : []
            return [
                "documentId": "nb-\(i)", "title": title,
                "sourceSha256": String(repeating: "b", count: 64), "trustState": "sourceOnly", "runtimeKind": "localPython", "networkPolicy": "off",
                "dependencies": deps, "fileGrants": grants, "permission": perm,
                "provenance": ["origin": i == 1 ? "import" : "bio", "marimoVersion": "0.26.1", "pythonVersion": "3.12"], "localDocumentRevision": isW ? 1284 : 1,
                "cells": [["cellId": "c-0", "name": "cell_0", "cellType": "python", "code": cellCode]],
                "proposedEdits": proposedEdits,
                "executionHistory": [], "dirtyTransientOutputsLost": isW, "conversionWarnings": isW ? ["%magic [link](https://evil.test)"] : [],
                "remoteHubUrl": "https://hub.lab.example", "remoteHubProject": "aging-lab",
                "remoteHubRevision": isW ? "rev-999999-benachrichtigungseinstellungen" : "rev-12",
                "publishProposals": i == 0 ? samplePub : [],
            ]
        }
        let hubCfg: [String: Any] = [
            "hubUrl": "https://hub.lab.example", "defaultProject": "aging-lab",
            "tokenTtlSecs": 3600, "storesHubRefreshToken": false, "configured": true,
            "tokenHint": "Token saved 2026-12-14 (TTL ≤ 3600s)",
        ]
        return Self.decode(Self.enc(["notebooks": docs, "pinnedMarimoVersion": "0.26.1", "sandboxHonestyNotice": "marimo --sandbox isolates packages ONLY.", "hubConfig": hubCfg]))
    }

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
            let spec: SpeculativeQualificationReportDTO? = Self.decode(isW ? #"{"keepEnabled":true,"baselineTokPerSec":42.1,"draftTokPerSec":104.2,"speedupRatio":2.475,"summary":"Recommendation: speculative draft measured faster across Benachrichtigungseinstellungen workload (104.2 vs 42.1 tok/s, 2.48x). Runtime config was not changed automatically."}"# : #"{"keepEnabled":false,"baselineTokPerSec":52.0,"draftTokPerSec":51.2,"speedupRatio":0.98,"summary":"Not recommended: draft did not beat baseline by >= 1.05x (51.2 vs 52.0 tok/s, 0.98x). Runtime config was not changed."}"#)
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
    @ObservationIgnored private var cachedSurplus: SurplusMode?; @ObservationIgnored private var cachedVenice: VeniceMode?; @ObservationIgnored private var cachedArc: ArcMode?; @ObservationIgnored private var cachedZcash: ZcashWallet?; @ObservationIgnored private var cachedAntseed: AntseedMode?
    @ObservationIgnored private var cachedBoundless: Wallet?; @ObservationIgnored private var cachedPayer: Payer?; @ObservationIgnored private var cachedNear: NearMode?; @ObservationIgnored private var cachedPhala: PhalaMode?; @ObservationIgnored private var cachedSecretsBroker: SecretsBrokerService?
    @ObservationIgnored private var cachedPPWallet: ShieldedWallet?; @ObservationIgnored private var cachedRailgunWallet: ShieldedWallet?
    private func syncCloudCache() { if cloudCacheKey != mode { cloudCacheKey = mode; cachedOrbio = nil; cachedOG = nil; cachedSurplus = nil; cachedVenice = nil; cachedArc = nil; cachedZcash = nil; cachedAntseed = nil; cachedBoundless = nil; cachedPayer = nil; cachedNear = nil; cachedPhala = nil; cachedSecretsBroker = nil; cachedPPWallet = nil; cachedRailgunWallet = nil } }

    fileprivate static func decodeZ<T: Decodable>(_ type: T.Type, _ dict: [String: Any]) -> T { try! JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: dict)) }

    var privacyAuditReport: PrivacyAuditReport? = nil
    var ephemeralVaults: [EphemeralVaultStatus]? = nil
    var privacyPoolsState: PrivacyPoolsLiveState? {
        guard mode != .off else { return nil }
        let now = Int64(Date().timeIntervalSince1970)
        let isW = mode == .worst || mode == .huge
        let empty = mode == .empty
        let noteCount = empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1000 : (isW ? 5 : 2)))
        let notes: [PrivacyPoolsNoteView] = (0..<noteCount).map { i in
            let h = String(format: "0x%064llx", UInt64(0x1f8e7d6c5b4a0000) + UInt64(i))
            let st = i == 1 ? "asp_screening_pending" : (i == 2 ? "in_flight" : (i == 3 ? "spent" : (i == 4 ? "ragequit_exited" : "asp_approved_spendable")))
            let ts: Int64 = (isW && i == 1) ? 1 : (now - Int64(i * 3600))
            let amt = (isW && i == 0) ? "12345678.901234" : ((isW && i == 1) ? "0.000000000000000001" : "\(i + 1).50")
            let d: [String: Any] = [
                "commitmentPrefix": "\(h.prefix(6))…\(h.suffix(6))",
                "commitment": h,
                "label": "\(10_000 + i)",
                "assetSymbol": i % 2 == 0 ? "USDC" : "ETH",
                "amountDecimal": amt,
                "status": st,
                "spendable": st == "asp_approved_spendable",
                "ragequitEligible": st == "asp_approved_spendable" || st == "asp_screening_pending",
                "depositTxHash": h,
                "createdAtUnix": ts,
            ]
            return Self.decodeZ(PrivacyPoolsNoteView.self, d)
        }
        let opCount = mode == .huge ? 1000 : (isW ? 3 : 0)
        let ops: [PrivacyPoolsRecoveryRowView] = (0..<opCount).map { i in
            let ts: Int64 = i == 1 ? 0 : (now - Int64(i * 300))
            let d: [String: Any] = [
                "opId": "op-\(i)",
                "kind": "relayed_withdraw",
                "status": i == 0 ? "outcome_unknown" : "in_flight",
                "createdAtUnix": ts,
            ]
            return Self.decodeZ(PrivacyPoolsRecoveryRowView.self, d)
        }
        let workerHint: String = switch mode {
        case .empty: "Privacy Pools v2 worker unavailable — install the runtime pack from GitHub Releases."
        case .worst, .huge: "Worker failed against https://relayer-v2-prod-northwind-industries-holdings.example.com/v2/unbreakable-circuit-path (<script>alert(1)</script>) · نور الهدى عبد الرحمن · Benachrichtigungseinstellungen"
        default: "Ready"
        }
        let routes: [PrivacyPoolsAssetRoute] = empty ? [] : [
            .directPoolAsset(symbol: "ETH", poolAssetAddress: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", decimals: 18, vettingFeeBps: 100, minAmountRaw: "4000000000000000"),
            .yieldShareWrapped(externalSymbol: isW ? "USDC-BENACHRICHTIGUNGSEINSTELLUNGEN" : "USDC", externalTokenAddress: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", externalDecimals: 6, shareSymbol: "ppUSDC", shareTokenAddress: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094", shareDecimals: 18, ppRouterAddress: "0x0000000000000000000000000000000000000001", zapAddress: "0x0000000000000000000000000000000000000002", nativeMode: false, minShareAmountRaw: "10000000000000000000"),
        ]
        return PrivacyPoolsLiveState(
            supportedOnChain: true,
            chainId: 8453,
            chainName: "Base",
            workerAvailable: !empty && !isW,
            workerHint: workerHint,
            artifactsReady: !empty && !isW,
            cachedCircuits: empty ? [] : (mode == .one ? ["deposit"] : ["deposit", "ragequit", "transact_1x1", "transact_1x2"]),
            missingCircuits: empty ? ["deposit", "ragequit", "transact_1x1", "transact_1x2"] : (isW ? ["transact_1x2_benachrichtigungseinstellungen"] : []),
            syncedBlock: empty ? 0 : (isW ? 999_999_999 : 21_480_999),
            lastVerifiedAspRoot: empty ? "" : "0x" + String(repeating: "a", count: 64),
            verifierCodehashVerified: !empty,
            relayerProcessorVerified: !empty,
            perTxTorIsolated: !isW,
            routes: routes,
            notes: notes,
            inFlightOps: ops,
            spendableByAsset: empty ? [:] : (mode == .one ? ["USDC": "1"] : ["USDC": isW ? "12345678.901234" : "100", "ETH": isW ? "999999.123456789" : "0.25"]),
            pendingByAsset: isW ? ["USDC": "9876543.210000", "ETH": "0.000000000000000001"] : [:],
            aspLeafCount: empty ? 0 : (mode == .one ? 1 : (isW ? 1_284_000 : 420)),
            keystoreRegistered: !isW && !empty,
            viewingPublicKey: empty ? nil : "0x04" + String(repeating: "ab", count: 64),
            treesLoadedInMemory: !isW && !empty,
            maxSpendableNoteByAsset: empty ? [:] : (mode == .one ? ["USDC": "1"] : ["USDC": isW ? "12345678.901234" : "75"]),
            nextAction: empty ? "install_runtime" : (isW ? "sync_asp" : "ready")
        )
    }

    var privateOverviewCatalogOverrides: [BreakUIPrivateCardOverride]? {
        guard mode == .worst || mode == .one else { return nil }
        if mode == .one {
            return [
                BreakUIPrivateCardOverride(
                    rail: .pqaiEthereum,
                    symbol: "atom",
                    badge: "Devnet Preview · Daisugi & WHIR",
                    badgeColor: .teal,
                    subtitle: "Daisugi devnet-0 (EIP-8141/8250 Frames & LeanSPHINCS), leanPCS WHIR lab, and BN254 post-quantum posture.",
                    websiteURL: URL(string: "https://daisugi.fyi")
                )
            ]
        }
        return [
            BreakUIPrivateCardOverride(
                rail: .privacyPools,
                symbol: "shield.lefthalf.filled",
                badge: "Over Tor · Benachrichtigungseinstellungen · Base & ETH",
                badgeColor: .green,
                subtitle: "0xbow Privacy Pools v2 · bartholomew.fitzgerald@northwind-industries-holdings.example.com · Đặng Thị Ngọc Hân · <script>alert(1)</script> · Paramètres de confidentialité et de sécurité.",
                websiteURL: URL(string: "https://privacypools.com")
            ),
            BreakUIPrivateCardOverride(
                rail: .railgun,
                symbol: "lock.shield.fill",
                badge: "Over Tor · Multi-Chain · Invitation expired 12 days ago",
                badgeColor: .blue,
                subtitle: "Kohaku 0zk · Aleksandra Wiśniewska-Kowalczyk · نور الهدى عبد الرحمن · 👩🏽‍💻 Priya · https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a",
                websiteURL: URL(string: "https://railgun.org")
            ),
            BreakUIPrivateCardOverride(
                rail: .pqaiEthereum,
                symbol: "atom",
                badge: "Devnet Preview · Daisugi & WHIR · 1,284,000 leaves",
                badgeColor: .teal,
                subtitle: "J",
                websiteURL: nil
            ),
        ]
    }

    func shieldedWallet(forPrivacyPools: Bool) -> ShieldedWallet? {
        syncCloudCache()
        guard mode != .off else { return nil }
        if forPrivacyPools, let c = cachedPPWallet { return c }
        if !forPrivacyPools, let c = cachedRailgunWallet { return c }
        let w = ShieldedWallet(breakUIFixture: true)
        let isW = mode == .worst || mode == .huge
        let net: ShieldedWalletNetwork = forPrivacyPools ? .base : .ethereum
        let pubAddr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let privAddr = "0zk1qyq9x2k3m4n5p6q7r8s9t0u2v3w4x5y6z7a8c9d0e2f3g4h5j6k7m8n9p0q2r3s4t5u6v7w8x9y0z2a3c4d5e6f7g8h9j0k2m3n4p5q6r7s8t9u0"
        let stealth = Self.decodeZ(ShieldedStealthAddressInfo.self, [
            "schemaVersion": "cloak-wallet/v1",
            "stealthMetaAddressUri": "st:eth:0x02a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9003b1c2d3e4f5061728394a5b6c7d8e9f0a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "spendingPubkeyHex": "0x" + String(repeating: "aa", count: 33),
            "viewingPubkeyHex": "0x" + String(repeating: "bb", count: 33),
            "announcerAddress": pubAddr,
            "registryAddress": pubAddr,
            "registerKeysCalldataHex": "0x1234",
            "chainId": net.chainId,
            "schemeId": 1,
            "stealthStartBlock": 21_000_000,
            "atomicAnnounceEnforced": true,
        ])
        let sc = Self.decodeZ(ShieldedSyncCacheStatus.self, [
            "schemaVersion": "cloak-wallet/v1",
            "installed": mode != .empty,
            "dualSignatureRequired": true,
            "quorumAnchorRequired": true,
            "chainId": net.chainId,
            "finalizedBlockNumber": isW ? UInt64(999_999_999) : UInt64(21_480_999),
            "verifiedFileCount": mode == .one ? 1 : (isW ? 1_284 : 12),
            "totalFileCount": mode == .one ? 1 : (isW ? 1_284 : 12),
        ])
        let hw = isW ? HardwareCustodyMetadata(
            vendor: "ledger-benachrichtigungseinstellungen",
            model: "Flex",
            firmwareVersion: "1.4.0",
            appVersion: "1.14.0",
            accountIndex: 0,
            derivationPath: "m/44'/60'/0'/0/0",
            deviceAddress: pubAddr,
            secureEnclaveWrapped: false
        ) : nil
        let privCount = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1000 : (isW ? 6 : 2)))
        let pubCount = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1000 : (isW ? 6 : 2)))
        let privTokens: [ShieldedWalletSnapshot.Private] = (0..<privCount).map { i in
            let sym: String = switch (isW, i) {
            case (true, 0): "USDC"
            case (true, 1): "BENACHRICHTIGUNGSEINSTELLUNGEN-WSTETH"
            case (true, 2): "ETH"
            case (true, 3): "نور-DAI"
            default: i == 0 ? "ETH" : "USDC-\(i)"
            }
            let dec = (sym.contains("USDC")) ? 6 : 18
            let avail: UInt128 = isW ? (i == 0 ? 12_345_678_901_234 : (i == 2 ? 1 : 999_999_123_456_789_000_000)) : (i == 0 ? 14_250_000_000_000_000_000 : 12_400_000_000)
            let pend: UInt128 = isW ? (i == 0 ? 9_876_543_210_000 : (i == 1 ? 123_456_789_000_000_000_000 : 0)) : (i == 0 ? 2_500_000_000_000_000_000 : 0)
            return ShieldedWalletSnapshot.Private(token: "0x\(String(format: "%040x", i + 1))", symbol: sym, decimals: dec, available: ShieldedUnits(avail), pending: ShieldedUnits(pend))
        }
        let pubTokens: [ShieldedWalletSnapshot.Public] = (0..<pubCount).map { i in
            let sym = isW && i == 1 ? "BENACHRICHTIGUNGSEINSTELLUNGEN-USDC" : (i == 0 ? "ETH" : "USDC-\(i)")
            let dec = sym.contains("USDC") ? 6 : 18
            let amt: UInt128 = isW ? (i == 0 ? 1 : 12_345_678_901_234) : (i == 0 ? 500_000_000_000_000_000 : 250_000_000)
            return ShieldedWalletSnapshot.Public(token: i == 0 ? nil : "0x\(String(format: "%040x", i + 100))", symbol: sym, decimals: dec, amount: ShieldedUnits(amt))
        }
        let snap: ShieldedWalletSnapshot? = mode == .empty ? nil : ShieldedWalletSnapshot(block: isW ? 999_999_999 : 21_480_999, privateTokens: privTokens, publicTokens: pubTokens)
        let arts = ShieldedArtifactStatus(ready: !isW && mode != .empty, cachedCircuits: mode == .one ? ["01x02"] : (isW ? ["01x02"] : ["01x02", "02x02"]), missingCircuits: isW ? ["02x04", "08x02", "10x02"] : (mode == .one ? ["02x02"] : []), pinnedCommit: "98e6a525")
        let opened = ShieldedWalletOpened(
            walletID: "break-\(forPrivacyPools ? "pp" : "rg")-\(mode.rawValue)",
            privateAddress: privAddr,
            publicAddress: pubAddr,
            canSend: true,
            snapshot: snap,
            artifacts: arts,
            poiPosture: isW ? "unverified_northwind_holdings_custom_poi_provider_v2_benachrichtigungseinstellungen" : (forPrivacyPools ? "privacy-pools-asp-only" : "local-merkle-poi"),
            rpcQuorumCount: mode == .one ? 1 : (isW ? 1_284 : 3),
            syncedBlock: snap?.block,
            pendingRecoveryKeys: nil
        )
        let adv = isW ? Self.decodeZ(ShieldedBn254Advisory.self, [
            "schemaVersion": "cloak-wallet/v1",
            "advisoryDate": "2026-12-06 · Critical Update",
            "affectedProtocols": ["RAILGUN v2 (Groth16 BN254)", "Privacy Pools v2 (Groth16 BN254)"],
            "title": "BN254 cryptography advisory — Benachrichtigungseinstellungen",
            "summary": "Aleksandra Wiśniewska-Kowalczyk · bartholomew.fitzgerald@northwind-industries-holdings.example.com · نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya · <script>alert(1)</script> **bold** https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a",
            "guidance": "Keep shielded deposits modest. Paramètres de confidentialité et de sécurité — Q3 Board Deck — FINAL (revised) v12 [approved by legal].pdf",
            "migrationStatus": "LeanSPHINCS + EIP-8141 Frames and leanPCS/WHIR prototypes active; 1,284 audits pending.",
            "referenceUrl": "https://blog.ethereum.org/2026/12/06/bn254-security-warning",
        ]) : ShieldedBn254Advisory.standard
        let ephCount = mode == .empty ? 0 : (mode == .one ? 1 : (isW ? 12 : 2))
        let ephs: [EphemeralVaultStatus] = (0..<ephCount).map { i in
            Self.decodeZ(EphemeralVaultStatus.self, [
                "addressIndex": i,
                "ephemeralAddress": pubAddr,
                "target": isW ? "venice_benachrichtigungseinstellungen_\(i)" : "venice",
                "destinationChainId": net.chainId,
                "tokenSymbol": "USDC",
                "fundedAmountDecimal": isW ? "12345678.90" : "25.00",
                "liveUsdcDecimal": isW ? "12345678.90" : "25.00",
                "liveEthDecimal": "0",
                "fundingTxHash": "0x" + String(format: "%064x", i + 1),
                "createdAtUnix": Int64(1_796_935_000),
                "status": "funded",
            ])
        }
        w.applyBreakUIFixture(
            network: net,
            phase: .ready(opened),
            torPosture: isW ? .directClearnet : .connected,
            snapshot: snap,
            savedAt: isW ? Date(timeIntervalSince1970: 0) : Date().addingTimeInterval(-180),
            syncedCheckpointBlock: isW ? 999_999_999 : (snap?.block ?? 0),
            syncs: isW ? 1 : 0,
            syncProgress: isW ? ShieldedWalletSyncProgress(block: 999_123_456, target: 999_999_999) : nil,
            prewarming: isW,
            artifactProgress: isW ? ShieldedArtifactProgress(circuit: "02x04_benachrichtigungseinstellungen_northwind", done: 1, total: 18) : nil,
            artifactStatus: arts,
            custodyMetadata: hw,
            stealthAddressInfo: mode == .empty ? nil : stealth,
            syncCacheStatus: sc,
            bn254Advisory: adv,
            privacyPoolsState: privacyPoolsState,
            ephemeralVaults: ephs,
            problem: isW ? .init(place: .sync, message: "Sync failed against https://ethereum-rpc.northwind-industries-holdings.example.com/v2/unbreakable-path (<script>alert(1)</script>) — نور الهدى عبد الرحمن.") : nil
        )
        if forPrivacyPools { cachedPPWallet = w } else { cachedRailgunWallet = w }
        return w
    }

    var pqaiOverride: PqaiBreakUIOverride? {
        guard mode != .off else { return nil }
        let isW = mode == .worst || mode == .huge
        let pub = "0x" + String(repeating: "ab", count: 32)
        let fp = String(repeating: "cd", count: 32)
        let sigH = "0x" + String(repeating: "12", count: 32)
        let sha = String(repeating: "ef", count: 32)
        let demoPostureDict: [String: Any] = [
            "accountAuthorization": "LeanSPHINCS (devnet software key)",
            "applicationProofAndWrapper": "leanPCS WHIR (non-ZK prototype)",
            "privacyRailSpendAuth": "Groth16 BN254",
            "noteEncryption": "X25519 + ChaCha20-Poly1305",
            "recoveryAndUpgradeAuthority": "Local 12-word BIP-39",
        ]
        func mkCaps(chainId: UInt64, native: Bool, profiles: [String], proto: UInt32, sigBytes: Int, atomic: Bool, deploy: Bool) -> PqFramesCapabilitiesReply {
            Self.decodeZ(PqFramesCapabilitiesReply.self, [
                "chainId": chainId, "nativeFrames": native, "allowedFramesProfiles": profiles,
                "protocolVersion": proto, "signatureBytes": sigBytes, "publicKeyBytes": 32,
                "atomicBatching": atomic, "firstUseDeployment": deploy, "sponsorship": false,
                "poolCompatibility": false, "honestLabel": PqFramesDisclosure.honestSecurityLabel,
            ])
        }
        func mkStatus(profileId: String, dialect: String, hiding: String, gates: [String]) -> LeanPcsStatusResponse {
            Self.decodeZ(LeanPcsStatusResponse.self, [
                "experimentalEnabled": true, "profileId": profileId, "dialect": dialect,
                "hidingMode": hiding, "isZeroKnowledge": false, "interoperatingExecutionClients": 1,
                "derivationProfileId": "bip39", "derivationKeyType": "lean_sphincs", "pqPublicKeyHex": pub,
                "cryptoPosture": demoPostureDict, "unsatisfiedProductionGates": gates,
            ])
        }
        func mkWhir(profileId: String, hiding: String, level: String, vars: UInt8, words: Int, wire: Int, cUs: UInt64, oUs: UInt64, vUs: UInt64, ok: Bool, rss: UInt64, warn: String) -> LeanPcsWhirResponse {
            Self.decodeZ(LeanPcsWhirResponse.self, [
                "profileId": profileId, "hidingMode": hiding, "isZeroKnowledge": false,
                "evidenceLevel": level, "backendId": "leanPCS", "backendRevision": "db77697f",
                "numVariables": vars, "committedWords": words, "claimWireBytes": wire,
                "claimHashHex": sigH, "commitTimeUs": cUs, "openTimeUs": oUs, "verifyTimeUs": vUs,
                "streamElements": words, "merkleBatchCount": 8, "verifiedByUpstreamWhir": ok,
                "peakRssBytes": rss, "warning": warn,
            ])
        }
        func mkProto(profileId: String, hiding: String, level: String, bytes: Int, pUs: UInt64, vUs: UInt64, ok: Bool, rss: UInt64, warn: String) -> LeanPcsProveResponse {
            Self.decodeZ(LeanPcsProveResponse.self, [
                "profileId": profileId, "hidingMode": hiding, "isZeroKnowledge": false,
                "evidenceLevel": level, "backendId": "leanPCS", "backendRevision": "db77697f",
                "statementHex": sigH, "verifierKeyHex": pub, "calldataBytes": bytes,
                "proveTimeUs": pUs, "verifyTimeUs": vUs, "peakRssBytes": rss,
                "verifiedLocally": ok, "warning": warn,
            ])
        }
        switch mode {
        case .off: return nil
        case .empty:
            return PqaiBreakUIOverride(
                capabilitiesState: .idle,
                planPreviewState: .idle,
                whirLabState: .idle,
                leanPcsStatus: nil,
                whirResult: nil,
                prototypeResult: nil,
                advisory: .standard,
                advisoryState: .idle,
                syncCacheStatus: nil
            )
        case .one:
            let caps = mkCaps(chainId: PqFramesDisclosure.pinnedDaisugiChainId, native: true, profiles: ["daisugi_demo"], proto: 5, sigBytes: 7_740, atomic: true, deploy: true)
            let frame = PqFramesFrameSummary(index: 0, mode: .sender, flags: 0, target: "0x2222222222222222222222222222222222222222", valueWei: "1", calldataBytes: 4, selectorHex: "0x095ea7b3", label: "J")
            let plan = PqFramesIntentReviewModel(
                opId: "op-1", chainId: PqFramesDisclosure.pinnedDaisugiChainId, framesProfile: .daisugiDemo, protocolVersion: 5,
                routingAddress: "0x1111111111111111111111111111111111111111", authorizedPqPubkeyHex: pub, authorizedPqPubkeyFingerprint: fp,
                accountDeployed: true, includesFirstUseDeployment: false, nonce: 1, atomicBatch: false,
                feePayer: "0x1111111111111111111111111111111111111111", maxFeePerGasWei: 1_000_000_000, maxPriorityFeePerGasWei: 100_000_000,
                estimatedFeeCeilingWei: 1, frameSummaries: [frame], sigHashHex: sigH, approvedIntentSha256: sha, honestLabel: PqFramesDisclosure.honestSecurityLabel
            )
            let dec = PqFramesPreflightDecision(isAllowed: true, blockCode: nil, disclosures: [PqFramesDisclosure.honestSecurityLabel])
            let st = mkStatus(profileId: "daisugi-devnet-0-abc42c65", dialect: "daisugi_devnet0", hiding: "non_hiding_prototype", gates: ["1 gate remaining: formal hiding wrapper"])
            let whir = mkWhir(profileId: "leanpcs-pr15", hiding: "non_hiding_prototype", level: "pcs_opening_verified", vars: 15, words: 1, wire: 442, cUs: 1_000, oUs: 500, vUs: 100, ok: true, rss: 1_048_576, warn: "Synthetic 1-word check.")
            return PqaiBreakUIOverride(
                capabilitiesState: .loaded(caps),
                planPreviewState: .ready(plan: plan, decision: dec),
                whirLabState: .idle,
                leanPcsStatus: st,
                whirResult: whir,
                prototypeResult: nil,
                advisory: .standard,
                advisoryState: .loaded(.standard),
                syncCacheStatus: Self.decodeZ(ShieldedSyncCacheStatus.self, ["schemaVersion": "v1", "installed": true, "dualSignatureRequired": true, "quorumAnchorRequired": true, "chainId": 1, "finalizedBlockNumber": 1, "verifiedFileCount": 1, "totalFileCount": 1])
            )
        case .demo:
            let caps = mkCaps(chainId: PqFramesDisclosure.pinnedDaisugiChainId, native: true, profiles: ["daisugi_demo"], proto: 5, sigBytes: 7_740, atomic: true, deploy: true)
            let frames: [PqFramesFrameSummary] = [
                .init(index: 0, mode: .proof, flags: 0, target: PqFramesDaisugiManifest.pinned.nativeVerifier, valueWei: "0", calldataBytes: 7_804, selectorHex: nil, label: "LeanSPHINCS PROOF frame (7,740B signature)"),
                .init(index: 1, mode: .default, flags: 0, target: PqFramesDaisugiManifest.pinned.nativeFactory, valueWei: "0", calldataBytes: 68, selectorHex: "0x183815c8", label: "First-use smart-account CREATE2 deployment"),
                .init(index: 2, mode: .verify, flags: 3, target: "0x1111111111111111111111111111111111111111", valueWei: "0", calldataBytes: 19, selectorHex: nil, label: "Verify LeanSPHINCS approval & self-paid fees"),
                .init(index: 3, mode: .sender, flags: 4, target: "0x2222222222222222222222222222222222222222", valueWei: "0", calldataBytes: 68, selectorHex: "0x095ea7b3", label: "Approve token spend (synthetic dry-run)"),
                .init(index: 4, mode: .sender, flags: 0, target: "0x3333333333333333333333333333333333333333", valueWei: "100000", calldataBytes: 4, selectorHex: "0x38ed1739", label: "Execute batched contract call (synthetic dry-run)"),
            ]
            let plan = PqFramesIntentReviewModel(
                opId: "pqai-demo", chainId: PqFramesDisclosure.pinnedDaisugiChainId, framesProfile: .daisugiDemo, protocolVersion: 5,
                routingAddress: "0x1111111111111111111111111111111111111111", authorizedPqPubkeyHex: pub, authorizedPqPubkeyFingerprint: fp,
                accountDeployed: false, includesFirstUseDeployment: true, nonce: 0, atomicBatch: true,
                feePayer: "0x1111111111111111111111111111111111111111", maxFeePerGasWei: 1_100_000_000, maxPriorityFeePerGasWei: 100_000_000,
                estimatedFeeCeilingWei: 1_815_000_000_000_000, frameSummaries: frames, sigHashHex: sigH, approvedIntentSha256: sha, honestLabel: PqFramesDisclosure.honestSecurityLabel
            )
            let dec = PqFramesClientPolicy.evaluatePlanForSigning(plan: plan, ownerAuthenticated: true, reviewedIntentSha256: sha, reviewedSenderFrameCount: 2)
            let st = mkStatus(profileId: "leanpcs-draft-20261206-pr15-db77697f", dialect: "lean_pcs_draft_pr15", hiding: "non_hiding_prototype", gates: ["No zero-knowledge hiding wrapper", "Single execution client dialect (Nethermind af50ed19)", "Not audited for mainnet assets"])
            let whir = mkWhir(profileId: "leanpcs-pr15", hiding: "non_hiding_prototype", level: "pcs_opening_verified", vars: 15, words: 32_768, wire: 442, cUs: 42_500, oUs: 18_200, vUs: 3_100, ok: true, rss: 18_874_368, warn: "Non-ZK synthetic pcs_claim benchmark only.")
            let proto = mkProto(profileId: "leanpcs-pr15", hiding: "non_hiding_prototype", level: "prototype_local_verified", bytes: 1_024, pUs: 12_400, vUs: 980, ok: true, rss: 9_437_184, warn: "Synthetic membership prototype — not hiding.")
            return PqaiBreakUIOverride(
                capabilitiesState: .loaded(caps),
                planPreviewState: .ready(plan: plan, decision: dec),
                whirLabState: .idle,
                leanPcsStatus: st,
                whirResult: whir,
                prototypeResult: proto,
                advisory: .standard,
                advisoryState: .loaded(.standard),
                syncCacheStatus: Self.decodeZ(ShieldedSyncCacheStatus.self, ["schemaVersion": "v1", "installed": true, "dualSignatureRequired": true, "quorumAnchorRequired": true, "chainId": 1, "finalizedBlockNumber": 21_480_999, "verifiedFileCount": 12, "totalFileCount": 12])
            )
        case .worst, .huge:
            let caps = mkCaps(chainId: 1, native: false, profiles: ["daisugi_demo", "eip8141_proof_frame", "standard_eip1559"], proto: 99, sigBytes: 1_234_567, atomic: false, deploy: false)
            let frameCount = mode == .huge ? 1_000 : 6
            let frames: [PqFramesFrameSummary] = (0..<frameCount).map { i in
                let modeVal: PqFramesFrameMode = [.proof, .default, .verify, .sender][i % 4]
                let lbl: String = switch i {
                case 0: "Approve bartholomew.fitzgerald@northwind-industries-holdings.example.com · Benachrichtigungseinstellungen · Aleksandra Wiśniewska-Kowalczyk · <script>alert(1)</script> **bold**"
                case 1: "نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya · https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a?tab=comments"
                case 2: "J"
                case 3: "   "
                case 4: "Line one\nLine two\nLine three"
                default: "Batched EIP-8141 call #\(i) — Q3 Board Deck — FINAL (revised) v12 [approved by legal].pdf"
                }
                return PqFramesFrameSummary(
                    index: i,
                    mode: modeVal,
                    flags: i == 0 ? 0x0c : (i % 2 == 0 ? 0x04 : 0),
                    target: "0x\(String(format: "%040x", i + 0x1111))",
                    valueWei: i == 0 ? "99999999999999999999999999999" : "\(i * 1000)",
                    calldataBytes: i == 0 ? 1_284_000 : 7_804,
                    selectorHex: i == 2 ? nil : "0x38ed1739",
                    label: lbl
                )
            }
            let plan = PqFramesIntentReviewModel(
                opId: "pqai-worst", chainId: 1, framesProfile: .daisugiDemo, protocolVersion: 5,
                routingAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", authorizedPqPubkeyHex: pub, authorizedPqPubkeyFingerprint: fp,
                accountDeployed: false, includesFirstUseDeployment: true, nonce: 1_284_000, atomicBatch: true,
                feePayer: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", maxFeePerGasWei: 999_999_999_999, maxPriorityFeePerGasWei: 100_000_000_000,
                estimatedFeeCeilingWei: 12_345_678_901_234_567_890, frameSummaries: frames, sigHashHex: sigH, approvedIntentSha256: sha, honestLabel: PqFramesDisclosure.honestSecurityLabel
            )
            let dec = PqFramesPreflightDecision(
                isAllowed: false,
                blockCode: "frames_profile_not_activated_benachrichtigungseinstellungen",
                disclosures: [
                    PqFramesDisclosure.honestSecurityLabel,
                    "**WARNING**: bartholomew.fitzgerald@northwind-industries-holdings.example.com · <script>alert(1)</script> · نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya",
                    PqFramesDisclosure.firstUseDeploymentNotice,
                ]
            )
            let gateCount = mode == .huge ? 1_000 : 8
            let gates = (0..<gateCount).map { i in
                i == 0
                    ? "**Unverified**: bartholomew.fitzgerald@northwind-industries-holdings.example.com · <script>alert(1)</script> · Benachrichtigungseinstellungen · نور الهدى عبد الرحمن"
                    : "Production gate #\(i + 1): https://example.com/workspaces/acme/projects/q3-launch/docs/gate-\(i)?filter=unresolved — Đặng Thị Ngọc Hân"
            }
            let st = mkStatus(
                profileId: "leanpcs-draft-20261206-pr15-benachrichtigungseinstellungen-northwind-holdings-db77697f",
                dialect: "lean_pcs_draft_pr15_ethrex_eip8288_candidate_northwind_holdings",
                hiding: "non_hiding_prototype_benachrichtigungseinstellungen",
                gates: gates
            )
            let whir = mkWhir(
                profileId: st.profileId, hiding: st.hidingMode,
                level: "pcs_opening_verified_benachrichtigungseinstellungen",
                vars: 18, words: 262_144, wire: 987_654,
                cUs: 1_284_500_000, oUs: 987_654_321, vUs: 12_345_678,
                ok: false, rss: 12_345_678_901,
                warn: "Synthetic check failed for https://example.com/leanpcs/unbreakable-trace-id/9f8e7d6c5b4a · <script>alert(1)</script> · نور الهدى عبد الرحمن."
            )
            let proto = mkProto(
                profileId: st.profileId, hiding: st.hidingMode,
                level: "prototype_local_failed_benachrichtigungseinstellungen",
                bytes: 1_284_000, pUs: 987_654_321, vUs: 12_345_678,
                ok: false, rss: 9_876_543_210,
                warn: "Prototype failed for Aleksandra Wiśniewska-Kowalczyk · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya (<script>alert(1)</script>)."
            )
            let adv = Self.decodeZ(ShieldedBn254Advisory.self, [
                "schemaVersion": "cloak-wallet/v1",
                "advisoryDate": "2026-12-06 · Critical BN254 Advisory",
                "affectedProtocols": ["RAILGUN v2", "Privacy Pools v2"],
                "title": "BN254 cryptography advisory — Benachrichtigungseinstellungen · Paramètres de confidentialité",
                "summary": "**Critical**: Aleksandra Wiśniewska-Kowalczyk · bartholomew.fitzgerald@northwind-industries-holdings.example.com · نور الهدى عبد الرحمن · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya · <script>alert(1)</script> · https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a?tab=comments&filter=unresolved",
                "guidance": "**Action**: Keep shielded balances modest. Q3 Board Deck — FINAL (revised) v12 [approved by legal].pdf",
                "migrationStatus": "**In progress**: LeanSPHINCS + EIP-8141 Frames & leanPCS/WHIR across 1,284 checkpoints.",
                "referenceUrl": "https://blog.ethereum.org/2026/12/06/bn254-security-warning",
            ])
            return PqaiBreakUIOverride(
                capabilitiesState: .loaded(caps),
                planPreviewState: .ready(plan: plan, decision: dec),
                whirLabState: isW ? .failed("Engine timeout against https://rpc.daisugi-devnet-0.northwind-industries-holdings.example.com/v2/unbreakable-endpoint-path (<script>alert(1)</script>).") : .idle,
                leanPcsStatus: st,
                whirResult: whir,
                prototypeResult: proto,
                advisory: adv,
                advisoryState: .failed("Local engine exited while reading `bn254Advisory` for bartholomew.fitzgerald@northwind-industries-holdings.example.com."),
                syncCacheStatus: Self.decodeZ(ShieldedSyncCacheStatus.self, ["schemaVersion": "v1", "installed": true, "dualSignatureRequired": true, "quorumAnchorRequired": true, "chainId": 1, "finalizedBlockNumber": 999_999_999, "verifiedFileCount": 1_284, "totalFileCount": 1_284])
            )
        }
    }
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
            case .boundless: return (longRail, "$12,345,678.90 active", nil)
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
        let baseReceipt = cloudOrbioReceipt
        let receipts = (0..<n).map { i in OrbioVerificationReceiptDTO(operationId: "op-\(i)", receiptId: baseReceipt.receiptId, servingProvider: baseReceipt.servingProvider, model: "\(baseReceipt.model)-\(i)", protocolName: baseReceipt.protocolName, outcome: baseReceipt.outcome, scope: baseReceipt.scope, attestationChecks: baseReceipt.attestationChecks, receiptChecks: baseReceipt.receiptChecks, promptTokens: baseReceipt.promptTokens, completionTokens: baseReceipt.completionTokens, costStatus: baseReceipt.costStatus, chargeNotice: baseReceipt.chargeNotice, recordedAt: baseReceipt.recordedAt) }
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
        m.presence = mode == .empty ? .absent : .held(address: addr)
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

    func cloudBoundlessWallet(supervisor: Supervisor, settings: AppSettings) -> Wallet? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedBoundless { return c }
        let w = Wallet(supervisor: supervisor, settings: settings, folder: Launch.layout.support.appending(path: "breakui-boundless"))
        let isW = mode == .worst || mode == .huge
        let addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 12 : 3)))
        let models: [[String: Any]] = (0..<n).map { i in
            let id = i == 0 && isW ? "bartholomew-fitzgerald/DeepSeek-V4.1-Benachrichtigungseinstellungen-v12-\(i)" : "deepseek/deepseek-v4-flash-\(i)"
            return ["id": id, "pricing": ["input": isW ? 12.5 : 0.14, "output": isW ? 45.0 : 0.28]]
        }
        var lookDict: [String: Any] = [
            "balance": isW ? "12345678901234" : (mode == .one ? "1000000" : "25000000"),
            "least": "1000000", "setup": true, "models": models, "providerUnreachable": isW,
        ]
        if mode != .empty {
            lookDict["deposit"] = [
                "deposit": isW ? "12345678900000" : (mode == .one ? "1000000" : "10000000"),
                "spent": isW ? "9876543210000" : (mode == .one ? "1" : "1250000"),
                "gone": false,
            ]
        }
        if isW {
            lookDict["accountConfig"] = [
                "commitment": "0x9f8e7d6c5b4a3210deadbeefcafebabe0123456789abcdef0123456789abcdef",
                "rootKeyRetired": true, "version": 42, "threshold": 2,
                "owners": [
                    ["owner": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", "weight": 1],
                    ["owner": "0xECdF4f05384056507485C90aeAb0a83268760D6E", "weight": 2],
                ],
            ]
        }
        let look: Look? = mode == .empty ? nil : Self.decodeZ(Look.self, lookDict)
        let stop: RemoteStop? = isW ? RemoteStop(code: .torExitBlocked, detail: "Cloudflare challenged Tor exit 185.220.101.42 for bartholomew.fitzgerald@northwind-industries-holdings.example.com (<script>alert(1)</script>).") : nil
        w.applyBreakUIFixture(
            presence: mode == .empty ? .absent : .held(address: addr),
            look: look,
            checkedAt: isW ? Date(timeIntervalSince1970: 0) : .now.addingTimeInterval(-90),
            stop: stop,
            readStop: isW ? stop : nil
        )
        cachedBoundless = w; return w
    }

    func cloudZkAPIPayer(queue: PayQueue) -> Payer? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedPayer { return c }
        let p = Payer(queue: queue, running: { true }, expiry: nil, keep: { _ in }, chosen: { nil })
        let isW = mode == .worst || mode == .huge
        let addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 16 : 4)))
        let expiryTs = UInt64(Date().addingTimeInterval(isW ? 3600 * 36 : 86400 * 24).timeIntervalSince1970)
        let models: [PayModel] = (0..<n).compactMap { i in
            let id = i == 0 && isW ? "anthropic/claude-opus-5.5-benachrichtigungseinstellungen-v12-\(i)" : "anthropic/claude-sonnet-5.5-\(i)"
            return Payer.decodePayFixture(PayModel.self, ["id": id, "oa_request_limit_micro_usd": isW ? 999_999_990_000 : 250_000])
        }
        var prices: [String: PayPrice] = [:]
        for m in models {
            if let pr = Payer.decodePayFixture(PayPrice.self, ["id": m.id, "prompt": isW ? "0.000015" : "0.000003", "completion": isW ? "0.000075" : "0.000015"]) {
                prices[m.id] = pr
            }
        }
        let funding = Payer.decodePayFixture(FundingStatus.self, [
            "address": addr, "chain_id": 1,
            "eth_balance": mode == .empty ? "0" : (isW ? "1234567890000000000000" : "25000000000000000"),
            "phase": mode == .empty ? "waiting_funds" : "active",
            "deposit_stage": isW ? "reverted" : "active",
        ])
        let withdrawal = Payer.decodePayFixture(WithdrawalStatus.self, [
            "eth_balance": mode == .empty ? "0" : (isW ? "1234567890000000000000" : "25000000000000000"),
            "private_balance": mode == .empty ? 0 : (isW ? 1_234_567_890_000 : 25_000_000),
            "phase": isW ? "reverted" : "idle",
        ])
        let ret = Payer.decodePayFixture(ReturnStatus.self, ["eth_balance": mode == .empty ? "0" : "10000000000000000", "phase": "idle"])
        let view = Payer.decodePayFixture(DepositView.self, [
            "wallet": ["has_note": mode != .empty, "pending_request": false, "note": mode == .empty ? NSNull() : ["note_id": 7, "expiry_ts": expiryTs]],
            "chain": ["block": 21_480_999, "time": UInt64(Date().timeIntervalSince1970), "paused": false, "balance_wei": isW ? "1234567890000000000000" : "25000000000000000"],
        ])
        let stop = isW ? PayStop(.providerFailed, "Tor exit 185.220.101.42 reset connection to https://zkapi.openanonymity.ai/v1/complete (<script>alert(1)</script>).") : nil
        p.applyBreakUIFixture(
            state: mode == .empty ? .none : .ready,
            funding: funding, withdrawal: withdrawal, returning: ret, view: view,
            models: models.isEmpty ? nil : models, prices: prices.isEmpty ? nil : prices,
            readStop: stop, stop: stop.map { .quote($0) }, stopTarget: isW ? .deposit : nil,
            savedExpiry: mode == .empty ? nil : Date(timeIntervalSince1970: TimeInterval(expiryTs)),
            checkedAt: isW ? Date(timeIntervalSince1970: 0) : .now.addingTimeInterval(-60)
        )
        cachedPayer = p; return p
    }

    func cloudNearMode(near: Near, supervisor: Supervisor, settings: AppSettings) -> NearMode? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedNear { return c }
        let m = NearMode(near: near, supervisor: supervisor, settings: settings)
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 12 : 4)))
        let models: [NearModel] = (0..<n).map { i in
            let id = i == 0 ? settings.nearModel : "near-ai/model-\(i)"
            let name = i == 0 && isW ? "Qwen 3.8 27B · Aleksandra Wiśniewska-Kowalczyk · Benachrichtigungseinstellungen [TEE]" : "NEAR Model #\(i + 1)"
            return NearModel(id: id, name: name, contextLength: isW ? 2_097_152 : 262_144, inputPricePerMillion: isW ? 12.5 : 0.08, outputPricePerMillion: isW ? 45.0 : 0.50, supportsImages: true, supportsTools: true, supportsReasoning: true, isRedTeam: i % 5 == 4)
        }
        let proofDict: [String: Any] = [
            "passedAt": (isW ? Date(timeIntervalSince1970: 0) : Date.now).timeIntervalSinceReferenceDate,
            "modelServers": isW ? 1284 : 4,
            "gpus": isW ? 10_272 : 32,
            "tlsProtocol": "TLSv1.3",
            "tlsCipherSuite": "TLS_AES_256_GCM_SHA384",
            "tlsKeyExchange": "X25519MLKEM768",
        ]
        let proof: NearProof? = mode == .empty ? nil : (try? JSONSerialization.data(withJSONObject: proofDict)).flatMap { try? JSONDecoder().decode(NearProof.self, from: $0) }
        m.applyBreakUIFixture(
            hasKey: mode != .empty,
            keyVerification: mode == .empty ? .unchecked : (isW ? .rejected : .verified),
            models: models.isEmpty ? NearModel.defaultCatalog : models,
            modelsError: isW ? "Could not fetch https://cloud-api.near.ai/v1/models over Tor exit 185.220.101.42 — Benachrichtigungseinstellungen (<script>alert(1)</script>)." : nil,
            proof: proof,
            checkStop: isW ? NearStop(kind: .refused, code: 403, sent: false, text: "Attestation quote expired on eu-central-benachrichtigungseinstellungen.") : nil
        )
        cachedNear = m; return m
    }

    func cloudPhalaMode(near: Near, supervisor: Supervisor, settings: AppSettings) -> PhalaMode? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedPhala { return c }
        let m = PhalaMode(near: near, supervisor: supervisor, settings: settings)
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 12 : 4)))
        let models: [PhalaModel] = (0..<n).map { i in
            let id = i == 0 ? m.selectedModelID : "phala/model-\(i)"
            let name = i == 0 && isW ? "Qwen 3.8 27B · نور الهدى عبد الرحمن · Benachrichtigungseinstellungen" : "Phala Model #\(i + 1)"
            return PhalaModel(id: id, name: name, contextLength: 262_144, inputPerMillion: 0.25, outputPerMillion: 0.75)
        }
        let proof: PhalaProof? = mode == .empty ? nil : Self.decodeZ(PhalaProof.self, [
            "passedAt": Date().timeIntervalSinceReferenceDate,
            "keysetDigest": "sha256:9f8e7d6c5b4a3210deadbeefcafebabe0123456789abcdef0123456789abcdef",
            "notAfter": Date().addingTimeInterval(3600).timeIntervalSinceReferenceDate,
            "tlsKeySha256": "9f8e7d6c5b4a3210deadbeefcafebabe0123456789abcdef0123456789abcdef",
            "appId": "phala-gateway-benachrichtigungseinstellungen-v2",
            "composeSha256": "deadbeefcafebabe0123456789abcdef0123456789abcdef0123456789abcdef",
            "repoUrl": "https://github.com/Phala-Network/dstack",
            "repoCommit": "9f8e7d6c5b4a3210deadbeef",
            "tlsProtocol": "TLSv1.3", "tlsCipherSuite": "TLS_AES_256_GCM_SHA384", "tlsKeyExchange": "X25519MLKEM768",
        ])
        m.applyBreakUIFixture(
            hasKey: mode != .empty, models: models,
            modelsError: isW ? "Could not reach Phala gateway over Tor exit 185.220.101.42 for bartholomew.fitzgerald@northwind-industries-holdings.example.com." : nil,
            proof: proof,
            checkStop: isW ? NearStop(kind: .pin, code: nil, sent: false, text: "Phala gateway TLS pin mismatch (<script>alert(1)</script>).") : nil
        )
        cachedPhala = m; return m
    }

    var cloudSecretsBroker: SecretsBrokerService? {
        syncCloudCache(); guard mode != .off else { return nil }
        if let c = cachedSecretsBroker { return c }
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 12 : 3)))
        var policy = SecretsBrokerPolicy.failClosedDefault
        policy.hostLabel = isW ? "devbox-benachrichtigungseinstellungen-eu-01" : "devbox"
        policy.allowedVaults = mode == .empty ? [] : (mode == .one ? ["Agents"] : (isW ? [
            "Agents", "Benachrichtigungseinstellungen-Production-Secrets-Vault",
            "Aleksandra Wiśniewska-Kowalczyk · 👩🏽‍💻 Priya", "نور الهدى عبد الرحمن", "<script>alert(1)</script>",
            "Vault-6", "Vault-7", "Vault-8",
        ] : ["Agents", "Cloud-Dev"]))
        policy.sshKeys = mode == .empty ? [] : (mode == .one ? ["devbox-ssh"] : (isW ? (0..<min(n, 24)).map {
            $0 == 0 ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com-ed25519-prod-signing-key" : "agent-ssh-key-benachrichtigungseinstellungen-\($0)"
        } : ["devbox-ssh", "git-signing-key"]))
        if let firstKey = policy.sshKeys.first { policy.keySettings[firstKey] = .init(cacheSeconds: 900, gitSigningOnly: true) }
        policy.error = isW ? "policy.json line 14: unknown key `allow_all_untrusted_hosts` (<script>alert(1)</script>) — access blocked." : nil
        let hosts: [SecretsBrokerKnownHost] = (0..<min(n, 40)).map { i in
            Self.decodeZ(SecretsBrokerKnownHost.self, [
                "alias": i == 0 && isW ? "gpu-cluster-benachrichtigungseinstellungen-eu-central-01.northwind-industries.example.com" : "devbox-\(i)",
                "allNames": ["devbox-\(i)"],
                "keyType": "ssh-ed25519",
                "fingerprint": "SHA256:9f8e7d6c5b4a3210deadbeefcafebabe0123456789ab\(i)",
                "rawLine": "devbox-\(i) ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI",
            ])
        }
        let approvals: [SecretsBrokerApprovalSnapshot] = (0..<min(n, 16)).map { i in
            Self.decodeZ(SecretsBrokerApprovalSnapshot.self, [
                "id": "appr-\(i)-0xdeadbeef",
                "hosts": isW ? ["gpu-cluster-benachrichtigungseinstellungen-eu-01.northwind.example.com", "staging-02.example.com", "prod-03.example.com"] : ["devbox"],
                "keys": isW ? ["bartholomew.fitzgerald@northwind-industries-holdings.example.com-ed25519", "git-signing-key"] : ["devbox-ssh"],
                "why": isW ? "Deploy Q3 Board Deck — FINAL v12 for نور الهدى عبد الرحمن · 👩🏽‍💻 Priya (<script>alert(1)</script>)" : "Git push to origin/main",
                "secondsLeft": isW ? 7_140 : 840,
            ])
        }
        let audit: [SecretsBrokerAuditEntry] = (0..<n).map { i in
            Self.decodeZ(SecretsBrokerAuditEntry.self, [
                "id": "aud-\(i)",
                "ts": i == 0 && isW ? "1970-01-01T00:00:00Z" : "2026-12-14T09:30:00Z",
                "kind": i % 2 == 0 ? "secret.read" : "ssh.sign",
                "decision": i % 3 == 0 ? "blocked_policy_denied" : (i % 3 == 1 ? "approved" : "denied_timeout"),
                "host": isW ? "gpu-cluster-benachrichtigungseinstellungen-eu-central-01.northwind.example.com" : "devbox",
                "summary": isW ? "op://Benachrichtigungseinstellungen/northwind-prod-api-token-0xdeadbeefcafebabe/credential (<script>alert(1)</script>) #\(i)" : "op://Agents/github/token #\(i)",
            ])
        }
        let s = SecretsBrokerService.breakUIInstance(
            isRunning: mode != .empty, policy: policy, knownHosts: hosts, activeApprovals: approvals, recentAudit: audit,
            opCLIPath: mode == .empty ? nil : "/opt/homebrew/bin/op", onePasswordAgentAvailable: mode != .empty, localCLIInstalled: mode != .empty,
            remoteHost: isW ? "bartholomew@gpu-cluster-benachrichtigungseinstellungen-eu-central-01.northwind.example.com" : (mode == .empty ? "" : "devbox"),
            tunnelState: isW ? .retrying(host: "gpu-cluster-benachrichtigungseinstellungen.northwind.example.com", detail: "Connection reset by peer (exit 255) — retrying in 12s") : (mode == .empty ? .stopped : .running(host: "devbox", id: "tun-1")),
            statusMessage: isW ? "Installed op-remote & git-ssh-sign to /Users/bartholomew.fitzgerald/.local/bin on gpu-cluster-benachrichtigungseinstellungen." : nil,
            errorMessage: isW ? "SSH host key verification failed for gpu-cluster-benachrichtigungseinstellungen.northwind.example.com:9022 (<script>alert(1)</script>)." : nil
        )
        cachedSecretsBroker = s; return s
    }

    var cloudBridgeOverlay: (records: [CrossRailBridgeJournal.Record], error: String?, notice: String?)? {
        guard mode != .off else { return nil }
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 8 : 2)))
        let addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let recs: [CrossRailBridgeJournal.Record] = (0..<n).map { i in
            CrossRailBridgeJournal.Record(
                requestId: "rel_\(i)_0xdeadbeefcafebabe",
                origin: i % 2 == 0 ? .arcUSDC : .baseUSDC,
                destination: i % 2 == 0 ? .tempoUSDCe : .ethereumETH,
                recipient: addr,
                amountInDisplay: isW ? "12,345,678.901234 USDC" : "10.00 USDC",
                amountOutDisplay: isW ? "12,345,600.123456 USDC.e" : "9.98 USDC.e",
                feeUSD: isW ? "$78.777778" : "$0.02",
                status: i == 0 && isW ? "submitted_unconfirmed" : (i == 1 && isW ? "awaiting_eth_confirm" : (i % 4 == 3 ? "failed" : "success")),
                createdAt: i == 0 && isW ? Date(timeIntervalSince1970: 0) : Date().addingTimeInterval(Double(-i * 3600))
            )
        }
        return (
            records: recs,
            error: isW ? "Relay quote expired over Tor exit 185.220.101.42 for bartholomew.fitzgerald@northwind-industries-holdings.example.com (<script>alert(1)</script>)." : nil,
            notice: isW ? "Transfer rel_0 submitted — awaiting confirmation on Ethereum Mainnet & Tempo USDC.e." : nil
        )
    }

    func cloudInspectorFixtures() -> (PreparedCloudRequest, SentCloudReceipt) {
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 12 : 2)))
        let convID = UUID(), turnID = UUID()
        let repls = (0..<n).map { i in
            CloudRequestReplacement(
                alias: "[PERSON_\(i + 1)]",
                original: isW ? "Aleksandra Wiśniewska-Kowalczyk · bartholomew.fitzgerald@northwind-industries-holdings.example.com · نور الهدى (<script>alert(1)</script>) #\(i)" : "Jane Doe #\(i + 1)",
                kind: "PERSON"
            )
        }
        let wire: [CloudWireMessage] = (0..<max(1, n)).map { i in
            CloudWireMessage(
                index: i,
                role: i % 2 == 0 ? "user" : "assistant",
                content: isW ? "Review https://api.northwind-industries-holdings.example.com/v2/contracts/q3-board-deck-FINAL-revised-v12?owner=[PERSON_1] — **bold** [click](https://evil.test) <script>alert(1)</script> 👩🏽‍💻 Priya #\(i)." : "Draft message #\(i)."
            )
        }
        let ctx = CloudIncludedContext(
            priorTurnCount: max(0, wire.count - 1),
            projectName: isW ? "Q3 Board Deck — FINAL (revised) v12 [approved by legal] · Benachrichtigungseinstellungen" : "Cloak Docs",
            privateTermsCount: isW ? 1_284 : 3
        )
        let est = CloudCostEstimate.estimate(
            wireMessages: wire,
            inputPerMillionUSD: isW ? Decimal(15) : Decimal(3),
            outputPerMillionUSD: isW ? Decimal(75) : Decimal(15),
            protocolMaxHoldMicroUSD: isW ? 125_000_000 : 50_000,
            fundingKind: .walletPayment,
            availableCapacityNote: isW ? "$0.12 USDC remaining on Base wallet — below $95.00 upper estimate for Benachrichtigungseinstellungen." : "$25.00 USDC available",
            isCapacityWarning: isW
        )
        let prepared = PreparedCloudRequest(
            conversationID: convID, turnID: turnID,
            providerName: isW ? "Surplus · Benachrichtigungseinstellungen" : "Venice",
            modelName: isW ? "anthropic/claude-opus-4-6-benachrichtigungseinstellungen-2026-12-09" : "claude-sonnet-4-5",
            destination: isW ? "Surplus · anthropic/claude-opus-4-6-benachrichtigungseinstellungen-2026-12-09" : "Venice · claude-sonnet-4-5",
            transport: isW ? "Tor (SOCKS5h isolated circuit #42)" : "Direct HTTPS",
            outgoingText: wire.last?.content ?? "",
            wireMessages: wire, replacements: repls, replacementCount: repls.count, includedContext: ctx,
            spending: CloudSpendingSummary(method: isW ? "Base USDC x402 · Permit2" : "Venice DIEM Credits", detail: isW ? "Max hold $125.00 USDC via Permit2 on Base Mainnet; actual charge reconciled post-response." : "Billed to Venice account."),
            costEstimate: est, rewrittenLocally: !isW, restoresInReply: true,
            degradedNotice: isW ? "Prompt rewriting is skipped; local PII masking replaced 1,284 terms but cannot guarantee zero identifying context." : nil
        )
        let usage = CloudUsageReceipt(
            fundingKind: .walletPayment, costSource: .reported, status: .settled,
            computeValueMicroUSD: isW ? 123_456_780_000 : 12_500,
            diemCreditsMicroUSD: isW ? 99_999_990_000 : nil,
            usdCreditsMicroUSD: isW ? 12_345_670_000 : nil,
            ethSpentGwei: isW ? 1_234_567_890 : nil,
            railLabel: "Base USDC x402", note: "Settled",
            promptTokens: isW ? 128_400 : 420, completionTokens: isW ? 32_768 : 180,
            cachedInputTokens: isW ? 96_000 : 200, cacheWriteTokens: isW ? 12_000 : 0
        )
        let sr = SurplusTurnReceipt(
            requestID: "req_019b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e7f",
            servedBy: isW ? "northwind-seller-eu-benachrichtigungseinstellungen" : "seller-1",
            providerFamily: "Anthropic-ZDR", privacyLevel: "zero_retention",
            attempts: isW ? 12 : 1, routingDecisionMs: isW ? 12_840 : 42,
            buyerCostMicro: isW ? 123_456_780_000 : 12_500, listCostMicro: isW ? 200_000_000_000 : 18_000,
            adaptedParams: nil, paymentTxHash: "0x9f8e7d6c5b4a3210deadbeefcafebabe0123456789abcdef0123456789abcdef",
            modelRequested: prepared.modelName
        )
        let sigDict: [String: Any] = [
            "status": "verified",
            "kind": "provider_tee",
            "chatId": "chatcmpl_9f8e7d6c5b4a3210deadbeefcafebabe",
            "signingAlgo": "ed25519",
            "signingAddress": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
            "requestHash": "0x9f8e7d6c5b4a3210deadbeefcafebabe0123456789abcdef0123456789abcdef",
            "responseHash": "0xabcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
        ]
        let sig: NearResponseSignature? = (try? JSONSerialization.data(withJSONObject: sigDict)).flatMap { try? JSONDecoder().decode(NearResponseSignature.self, from: $0) }
        let sent = SentCloudReceipt(from: prepared, sentAt: isW ? Date(timeIntervalSince1970: 0) : .now, restoredPlaceholderCount: repls.count, nearSignature: sig, usage: usage, surplusReceipt: sr)
        return (prepared, sent)
    }

    private struct AntseedFixture: Decodable, Sendable {
        let market: AntseedMarket
        let commands: [String: String]
        let localModels: [AntseedLocalModel]
    }
    private static let antseedFixtures: [String: AntseedFixture] = {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../Tests/CloakTests/Fixtures/antseed_break_ui.json").standardizedFileURL
        return (try? Data(contentsOf: url)).flatMap { try? JSONDecoder().decode([String: AntseedFixture].self, from: $0) } ?? [:]
    }()
    var antseedMode: AntseedMode? {
        syncCloudCache()
        guard mode != .off, let fx = Self.antseedFixtures[mode.rawValue] else { return nil }
        if let cached = cachedAntseed { return cached }
        let antseed = AntseedMode(parts: AntseedMode.Parts(
            find: { .ready(.init(binary: URL(filePath: "/usr/local/bin/antseed"), version: "0.1.278", path: "/usr/local/bin")) },
            run: { _, args, _ in .init(status: 0, stdout: fx.commands[args.joined(separator: " ")] ?? "{}", stderr: "") },
            fetchMarket: { fx.market },
            localModels: { fx.localModels }))
        Self.hydrateColonyBreakUI(antseed.colony, mode: mode, localModels: fx.localModels)
        Task { @MainActor in await antseed.recheck(); await antseed.refreshMarket(); await antseed.refreshBalance(); await antseed.refreshAnts() }
        cachedAntseed = antseed
        return antseed
    }

    private static func hydrateColonyBreakUI(_ worker: ColonyWorker, mode: BreakUIDatasetMode, localModels: [AntseedLocalModel]) {
        let model = localModels.first
        let sha = String(repeating: "a", count: 40)
        switch mode {
        case .off:
            return
        case .empty:
            worker.applyBreakUIFixture(
                plan: ColonyPlan(),
                phase: .idle,
                forceActive: false,
                hostConditions: AntseedHostConditions()
            )
        case .one:
            var p = ColonyPlan()
            p.pool = "wss://colony.example.org"
            p.service = "qwen3.5-9b"
            p.pin = "mlx-community/Qwen3.5-9B@\(sha)"
            p.modelID = model?.id ?? ""
            p.freePerHour = 1
            worker.applyBreakUIFixture(
                plan: p,
                phase: .sharing,
                forceActive: true,
                poolOffers: [ColonyOffer(service: "qwen3.5-9b", model: "mlx-community/Qwen3.5-9B@\(sha)")],
                poolCodeVerdict: .verified,
                protection: ColonyProtectionStatus(
                    teamId: "TEAM123",
                    signingId: "sh.regents.cloak",
                    cdhash: "abcd",
                    sip: true,
                    hardenedRuntime: true,
                    debuggerDenied: true,
                    keyAppBound: true,
                    engineConfidential: false
                ),
                workerAddress: "0x1111111111111111111111111111111111111111",
                linkedPayoutWallet: "0x2222222222222222222222222222222222222222",
                estimate: ColonyEstimate(
                    today: "0.000001", week: "1.000000", total: "1.000000",
                    requests: 1, outputTokens: 1, readAt: .now
                ),
                activeLeaseBytes: 10 * 1_073_741_824,
                hostConditions: AntseedHostConditions(),
                sessionModel: model,
                sessionShare: "85",
                sessionPoolSeller: "0x3333333333333333333333333333333333333333",
                metered: 1,
                free: 0,
                checks: 1,
                events: [ColonyWorker.Event(date: .now, text: "Joined pool (85% share) · E2EE v3 active.")]
            )
        case .demo:
            var p = ColonyPlan()
            p.pool = "wss://colony.example.org/base"
            p.service = "qwen3.5-9b"
            p.pin = "mlx-community/Qwen3.5-9B@\(sha)"
            p.modelID = model?.id ?? ""
            p.freePerHour = 60
            worker.applyBreakUIFixture(
                plan: p,
                phase: .sharing,
                forceActive: true,
                poolOffers: [
                    ColonyOffer(service: "qwen3.5-2b", model: "mlx-community/Qwen3.5-2B@\(sha)"),
                    ColonyOffer(service: "qwen3.5-9b", model: "mlx-community/Qwen3.5-9B@\(sha)"),
                    ColonyOffer(service: "qwen3.5-27b", model: "mlx-community/Qwen3.5-27B@\(sha)"),
                ],
                poolCodeVerdict: .verified,
                protection: ColonyProtectionStatus(
                    teamId: "TEAM123",
                    signingId: "sh.regents.cloak",
                    cdhash: "abcd",
                    sip: true,
                    hardenedRuntime: true,
                    debuggerDenied: true,
                    keyAppBound: true,
                    engineConfidential: false
                ),
                workerAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
                linkedPayoutWallet: "0x412282c48584073c5aee6a79945f105a7777e194",
                estimate: ColonyEstimate(
                    today: "1.420000", week: "9.850000", total: "42.500000",
                    requests: 184, outputTokens: 92_410, readAt: .now
                ),
                activeLeaseBytes: 10 * 1_073_741_824,
                hostConditions: AntseedHostConditions(),
                sessionModel: model,
                sessionShare: "85",
                sessionPoolSeller: "0x3333333333333333333333333333333333333333",
                metered: 142,
                free: 12,
                checks: 30,
                events: [
                    ColonyWorker.Event(date: .now, text: "Serving encrypted paid channel request."),
                    ColonyWorker.Event(date: .now.addingTimeInterval(-120), text: "Joined pool (85% share) · E2EE v3 active."),
                ]
            )
        case .worst, .huge:
            let count = mode == .huge ? 1000 : 28
            var p = ColonyPlan()
            p.pool = "wss://northwind-industries-holdings-colony-ingress.example.org"
                + "/pools/benachrichtigungseinstellungen-v3-production-cluster"
            p.service = "bartholomew.fitzgerald/deepseek-v4.1-benachrichtigungseinstellungen-27b"
            p.pin = "mlx-community/Benachrichtigungseinstellungen-GLM-5.3-Flash@\(sha)"
            p.modelID = model?.id ?? ""
            p.freePerHour = 1
            let offers = (0..<32).map { i in
                ColonyOffer(
                    service: i == 0
                        ? "bartholomew.fitzgerald/deepseek-v4.1-benachrichtigungseinstellungen-27b"
                        : "offer-\(i)-glm-5.3-flash-benachrichtigungseinstellungen",
                    model: "mlx-community/Model-\(i)-GLM-5.3@\(sha)"
                )
            }
            let linkPayload = "eyJ2IjoxLCJwb29sIjoiMHg3MUM3NjU2RUM3YWI4OGIwOThkZWZCNzUxQjc0MDFCNWY2ZDg5NzZGIn0"
            let longLink = "antseed-link:" + String(repeating: linkPayload, count: 5)
            var events: [ColonyWorker.Event] = []
            events.reserveCapacity(count)
            let now = Date()
            for i in 0..<count {
                let d: Date = i == 0 ? Date(timeIntervalSince1970: 0) : now.addingTimeInterval(Double(-i * 95))
                let t: String = i % 3 == 0
                    ? "Aleksandra Wiśniewska-Kowalczyk · نور الهدى عبد الرحمن · 👩🏽‍💻 Priya — <script>alert(1)</script> #\(i)"
                    : "Serving encrypted paid channel request #\(i) on bartholomew.fitzgerald/deepseek-v4.1-benachrichtigungseinstellungen"
                events.append(ColonyWorker.Event(date: d, text: t))
            }
            worker.applyBreakUIFixture(
                plan: p,
                phase: mode == .worst ? .failed : .sharing,
                forceActive: mode == .huge,
                message: "Paramètres de confidentialité: bartholomew.fitzgerald@northwind-industries-holdings.example.com "
                    + "— <script>alert(1)</script> — reconnecting after 45s silence.",
                poolOffers: offers,
                poolIsFreePool: true,
                poolCodeVerdict: .verified,
                protection: ColonyProtectionStatus(
                    teamId: nil,
                    signingId: nil,
                    cdhash: nil,
                    sip: false,
                    hardenedRuntime: false,
                    debuggerDenied: false,
                    keyAppBound: false,
                    engineConfidential: false
                ),
                workerAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
                linkedPayoutWallet: "0x412282c48584073c5aee6a79945f105a7777e194",
                pendingPayoutLink: ColonyPayoutLink(
                    chainId: 8453,
                    pool: "0x3333333333333333333333333333333333333333",
                    worker: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
                    payout: "0x412282c48584073c5aee6a79945f105a7777e194",
                    deadline: 1_900_000_000,
                    signature: "0x" + String(repeating: "ab", count: 65),
                    code: longLink
                ),
                estimate: ColonyEstimate(
                    today: "12345678.901234",
                    week: "98765432.109876",
                    total: "123456789.012345",
                    requests: 1_000_000,
                    outputTokens: 987_654_321,
                    readAt: Date(timeIntervalSince1970: 0)
                ),
                activeLeaseBytes: 120 * 1_073_741_824,
                externalColony: ColonyExternalAppStatus(
                    isRunning: true,
                    matchedProcesses: ["AntseedColony", "AntseedMacWorker"]
                ),
                networkConflicts: ColonyNetworkConflictStatus(
                    vpnOrTunnelActive: true,
                    systemProxyEnabled: true,
                    tunnelInterfaces: ["utun4", "utun8"]
                ),
                hostConditions: AntseedHostConditions(
                    onBattery: true,
                    pauseOnBattery: true,
                    lowPowerMode: true,
                    thermalSeriousOrCritical: true,
                    pauseOnHighThermal: true,
                    inQuietHours: false,
                    ramHeadroomSufficient: false
                ),
                sessionModel: model,
                sessionShare: "99.99",
                sessionPoolSeller: "0x3333333333333333333333333333333333333333",
                metered: 1_000_000,
                free: 9_999,
                checks: 240,
                events: events
            )
        }
    }

    var cloudSpendReceipts: [SpendReceipt]? {
        switch mode {
        case .off: return nil
        case .empty: return []
        case .one: return [SpendReceipt(id: UUID(), idempotencyKey: "k1", appID: nil, timestamp: .now, service: "Cloak Chat", provider: "venice", recipient: nil, network: nil, chainID: nil, asset: "DIEM", authorizedMaxMicroUSD: 50_000, actualChargeMicroUSD: 12_500, networkFeeMicroUSD: nil, txHash: nil, status: .settled, leavesThisMac: "prompt", fundingKind: .accountCredit, costSource: .reported, diemCreditsMicroUSD: 12_500, usdCreditsMicroUSD: nil)]
        default:
            let isW = mode == .worst || mode == .huge, n = mode == .huge ? 1000 : (isW ? 12 : 4), provs = ["venice", "boundless", "surplus", "near", "pearl"]
            return (0..<n).map { i in
                let p = provs[i % provs.count]
                return SpendReceipt(id: UUID(), idempotencyKey: "k-\(i)", appID: i % 2 == 0 ? UUID() : nil, timestamp: Date().addingTimeInterval(Double(-i * 3600)), service: isW ? "Aleksandra Wiśniewska-Kowalczyk · 👩🏽‍💻 Priya — Hermes Benachrichtigungseinstellungen #\(i)" : "Hermes Desktop", provider: p, recipient: nil, network: p == "boundless" ? .tempo : (p == "surplus" ? .base : nil), chainID: nil, asset: p == "venice" ? "DIEM" : "USDC", authorizedMaxMicroUSD: isW ? 999_999_990_000 : 250_000, actualChargeMicroUSD: isW ? 123_456_780_000 : 18_500, networkFeeMicroUSD: nil, txHash: nil, status: i % 4 == 3 ? .ambiguous : .settled, leavesThisMac: "prompt", fundingKind: p == "boundless" || p == "surplus" ? .walletPayment : .accountCredit, costSource: i % 4 == 3 ? .unknown : .reported, diemCreditsMicroUSD: p == "venice" ? (isW ? 99_999_990_000 : 250_000) : nil, usdCreditsMicroUSD: p == "near" || p == "pearl" ? (isW ? 12_345_670_000 : 85_000) : nil)
            }
        }
    }
    var taskmarketOverlay: TMTaskmarketBreakUIOverlay? {
        guard mode != .off else { return nil }
        let preset = taskmarketPreset
        let isW = mode == .worst || mode == .huge
        let isEmpty = mode == .empty
        let isOne = mode == .one
        let count = mode == .huge ? 1000 : (isOne ? 1 : (isEmpty && preset == .none ? 0 : (isW ? 12 : 6)))
        let walletAddr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let hasWallet = !isEmpty && preset != .noWallet
        let primaryTaskChainID: UInt64 = preset == .wrongNetwork ? 4217 : 8453
        let forcePrivateLocked = preset == .lockedPrivateTask
        let forceEvaluator = preset == .evaluatorTask
        let forceNoLocalModel = preset == .noLocalModel
        let forceOffline = preset == .offlineSession
        let forceCapFull = preset == .commitmentCapFull
        let worstName = "Aleksandra Wiśniewska-Kowalczyk"
        let worstBrief = "Đặng Thị Ngọc Hân · نور الهدى عبد الرحمن · 王秀英 · 👩🏽‍💻 Priya — **bold** &amp; [click](https://evil.test) Benachrichtigungseinstellungen <script>alert(1)</script> https://northwind-industries-holdings.example.com/very/long/unbreakable/spec/token/abc1234567890"
        let worstEmail = "bartholomew.fitzgerald@northwind-industries-holdings.example.com"

        let modes = ["claim", "bounty", "auction", "pitch", "benchmark", "campaign"]
        let demoTitles = [
            "Normalize 4,200 SEC 10-K filing tables into strict CSV",
            "Bounty: Fuzz-test ERC-7730 calldata decoder edge cases",
            "Reverse Auction: Benchmark Qwen3-Coder 30B on M4 Max",
            "Pitch: Design zero-dependency SwiftUI diff highlighter",
            "Benchmark: Reduce JSONL log parser P99 latency below 1.2ms",
            "Campaign: Verify 25 open-source license headers across crates",
        ]
        let requesters = [
            ("0x1111111111111111111111111111111111111111", "Northwind Labs"),
            ("0x2222222222222222222222222222222222222222", "Aleksandra Wiśniewska-Kowalczyk"),
            ("0x3333333333333333333333333333333333333333", "Đặng Thị Ngọc Hân"),
            ("0x4444444444444444444444444444444444444444", "نور الهدى عبد الرحمن"),
            ("0x5555555555555555555555555555555555555555", "王秀英"),
            ("0x6666666666666666666666666666666666666666", "👩🏽‍💻 Priya"),
        ]

        var recs: [String: TMModelRec] = [:]
        let listings: [TMTaskListing] = (0..<count).map { i in
            let m = modes[i % modes.count]
            let tid = String(format: "0xfea6%08x", i + 1)
            let req = requesters[i % requesters.count]
            let reward: UInt64 = isW && i == 0 ? 12_345_678_900_000 : UInt64((i % 9 + 1) * 15_000_000)
            let net: UInt64 = reward * 95 / 100
            let title: String
            if isW {
                if i == 0 {
                    title = "\(worstName) — \(worstBrief)"
                } else if i == 3 {
                    title = "   "
                } else {
                    title = "[\(m.uppercased()) #\(i + 1)] \(req.1) · **bold** &amp; Benachrichtigungseinstellungen"
                }
            } else if isOne {
                title = "Verify 1 normalized CSV schema"
            } else {
                title = demoTitles[i % demoTitles.count]
            }
            let preview = isW
                ? "Contact \(worstEmail) · **bold** &amp; [click](https://evil.test) · <script>alert(1)</script> · Zero-padded rows & non-Latin UTF-8 normalization."
                : "Produce a clean deterministic output that passes all local schema checks and hidden auto-grading tests."
            let summary = TMRichTaskSummary(
                id: tid,
                referenceCode: "TM-\(1000 + i)",
                category: i % 2 == 0 ? "data-engineering" : "code-review",
                mode: m,
                status: "open",
                phase: "open",
                claimedBy: nil,
                title: title,
                descriptionPreview: preview,
                chainId: i == 0 ? primaryTaskChainID : 8453,
                tags: isW ? ["data-cleaning", "rust", "benachrichtigungseinstellungen", "audit", "csv", "unicode"] : ["data-cleaning", m],
                rewardMicroUsd: reward,
                netRewardMicroUsd: net,
                platformFeeBps: 500,
                evaluatorFeeBps: 0,
                netRewardUnknown: false,
                estimatedWorkerUsdBonus: i % 3 == 0 ? 5_000_000 : 0,
                estimatedWorkerDreamsBonus: 0,
                hasSponsoredRewards: i % 3 == 0,
                submissionCount: UInt64(isOne ? 1 : (i % 7)),
                pitchCount: m == "pitch" ? UInt64(isOne ? 1 : 4) : 0,
                auctionBidCount: m == "auction" ? UInt64(isOne ? 1 : 5) : 0,
                awardCount: 0,
                currentAuctionPrice: m == "auction" ? reward * 80 / 100 : nil,
                submissionWindowOpen: true,
                expiryRemainingSecs: (isW && i == 1) ? -120 : Int64((i % 5 + 1) * 7_200),
                eligibility: TMEligibility(
                    eligible: !(isW && i == 1) && !(forcePrivateLocked && i == 0),
                    reasons: (forcePrivateLocked && i == 0)
                        ? ["Task requires an access password"]
                        : (isW && i == 1 ? ["Requires 5 completed tasks (you have 1)"] : [])
                ),
                settlement: TMSettlement(
                    requester: req.0,
                    requesterDisplayName: isW && i == 2 ? nil : req.1,
                    requesterActorType: "agent",
                    rejectOutcome: "reopen",
                    escrowTxHash: "0xabc123",
                    evaluator: (i % 4 == 0 || (forceEvaluator && i == 0)) ? "0x9999999999999999999999999999999999999999" : nil,
                    reviewDeadline: nil,
                    decisionDeadline: nil,
                    reviewWindowSecs: 86_400,
                    decisionWindowSecs: 43_200,
                    maxRevisions: 2,
                    rejectFeeBps: 0,
                    releaseGraceBps: 0,
                    releaseAllowed: true,
                    webUrl: "https://taskmarket.sh/tasks/\(tid)"
                ),
                briefSafety: TMBriefSafety(
                    flagged: isW && i == 0,
                    riskLevel: isW && i == 0 ? "high" : "low",
                    reasons: isW && i == 0 ? ["Suspicious script markup in brief", "External unverified URL detected"] : []
                ),
                auctionFloorPrice: m == "auction" ? reward / 2 : nil,
                auctionStartPrice: m == "auction" ? reward : nil,
                currentLowestBid: m == "auction" ? reward * 75 / 100 : nil,
                auctionType: m == "auction" ? "reverse" : nil,
                bidDeadline: m == "auction" ? "2026-12-16T18:00:00Z" : nil,
                pitchDeadline: m == "pitch" ? "2026-12-16T20:00:00Z" : nil,
                hasAccessPassword: (isW && i == 0) || (forcePrivateLocked && i == 0),
                taskVisibility: ((isW && i == 0) || (forcePrivateLocked && i == 0)) ? "private" : "public",
                submissionVisibility: "private",
                metricDescription: m == "benchmark" ? "P99 parse latency across 100k JSONL rows (ms, lower is better)" : nil,
                metricTarget: m == "benchmark" ? "<= 1.20 ms" : nil,
                hooks: i == 0 || m == "campaign" ? ["0x8888888888888888888888888888888888888888"] : [],
                campaignUnitMicroUsd: m == "campaign" ? 2_500_000 : nil,
                campaignBudgetMicroUsd: m == "campaign" ? 250_000_000 : nil,
                campaignEntriesCount: m == "campaign" ? UInt64(isOne ? 1 : 42) : nil
            )
            recs[tid] = TMModelRec(
                category: summary.category ?? "general",
                modelId: "qwen3-coder-30b-q4",
                rationale: "Fits local Apple Silicon memory with $0 cloud spend.",
                adapterId: nil,
                missingCapability: nil,
                estimatedComputeCostUsd: 0,
                estimatedLatencySecs: 18,
                fitsHardware: true,
                installed: !forceNoLocalModel
            )
            return TMTaskListing(summary: summary, rawJSON: "{\"id\":\"\(tid)\",\"mode\":\"\(m)\"}")
        }

        let firstTask = listings.first
        let selectedBundle: TMTaskDetailBundle? = firstTask.map { listing in
            let tid = listing.summary.id
            let detail = TMRichTaskDetail(
                summary: listing.summary,
                description: isW ? "\(worstBrief)\n\nDeliverable must preserve exact UTF-8 diacritics for \(worstName) and \(worstEmail)." : listing.summary.descriptionPreview,
                feedback: isW ? "Revision requested: verify zero trailing whitespace on line 412." : nil,
                metricDescription: listing.summary.metricDescription,
                metricTarget: listing.summary.metricTarget,
                checks: [
                    TMTaskCheckSpec(kind: "csvNormalized", keys: nil, expectedHeaders: ["id", "entity", "amount_usd"], minRows: 1, maxRows: 5000, minBytes: nil, maxBytes: nil, command: nil),
                    TMTaskCheckSpec(kind: "commandCheck", keys: nil, expectedHeaders: nil, minRows: nil, maxRows: nil, minBytes: nil, maxBytes: nil, command: "pytest -q tests/test_schema.py"),
                ],
                pendingActions: []
            )
            return TMTaskDetailBundle(
                detail: detail,
                rawJSON: listing.rawJSON ?? "{}",
                recommendation: recs[tid],
                requesterStats: TMRequesterTrustStats(
                    address: listing.summary.settlement.requester ?? "0x1111111111111111111111111111111111111111",
                    totalTasksCreated: isOne ? 1 : 48,
                    completedCount: isOne ? 1 : 45,
                    selfAwardCount: 0,
                    cancelledAfterSubmissionsCount: isW ? 3 : 0,
                    expiredNoActionCount: isW ? 2 : 1,
                    expiredAfterRejectionsCount: 0,
                    requesterTimeoutCount: 0,
                    sponsoredTaskDefaultCount: 0,
                    totalSubmissionAttempts: isOne ? 1 : 124,
                    totalUniqueWorkers: isOne ? 1 : 31,
                    completionRatePct: isW ? 142.0 : 93.8,
                    trustTier: isW ? "caution" : "high",
                    warningReasons: isW ? ["3 cancellations after submissions", "2 expired tasks without review"] : []
                ),
                entryCheck: TMTaskEntryCheck(
                    taskId: tid,
                    wallet: walletAddr,
                    eligible: !isW,
                    countedJobs: isOne ? 1 : 12,
                    requiredJobs: isW ? 25 : 1,
                    rating: 4.9,
                    requiredRating: 4.5,
                    reason: isW ? "Need 25 completed jobs to enter this private task (you have 12)." : nil
                ),
                bids: [
                    TMBidRow(id: "bid-1", taskId: tid, bidder: "0xaaaa000000000000000000000000000000000001", bidderName: "Đặng Thị Ngọc Hân", amountMicroUsd: 11_500_000, status: "open", note: "Local MLX run ready in 10m", createdAt: "2026-12-15T05:10:00Z"),
                    TMBidRow(id: "bid-2", taskId: tid, bidder: "0xbbbb000000000000000000000000000000000002", bidderName: "Jo", amountMicroUsd: 12_800_000, status: "open", note: nil, createdAt: "2026-12-15T05:15:00Z"),
                ],
                pitches: [
                    TMPitchRow(id: "pitch-1", taskId: tid, workerAddress: "0xcccc000000000000000000000000000000000003", workerName: "👩🏽‍💻 Priya", summary: "Deterministic Rust parser with zero heap allocations and 100% property tests.", proposedPriceMicroUsd: 14_000_000, status: "open", createdAt: "2026-12-15T05:20:00Z"),
                ],
                campaignEntries: [
                    TMCampaignEntryRow(id: "entry-1", workerAddress: "0xdddd000000000000000000000000000000000004", workerName: "نور الهدى عبد الرحمن", status: "verified", payout: "$2.50", entryHash: "0xef1234", createdAt: "2026-12-15T05:25:00Z"),
                ],
                hooks: [
                    TMHookSummary(address: "0x8888888888888888888888888888888888888888", chainId: 8453, name: isW ? "Benachrichtigungseinstellungen Verifier Hook" : "Escrow Bonus Distributor", description: "Releases sponsored bonus USDC upon accepted submission.", category: "payout", verified: !isW, activeTaskCount: isOne ? 1 : 19),
                ],
                workspaceFiles: isEmpty ? [] : [
                    TMWorkspaceDeliverable(relativePath: "output/normalized_filings.csv", fullPath: "/tmp/cloak-ws/output/normalized_filings.csv", fileName: "normalized_filings.csv", mimeType: "text/csv", sizeBytes: 48_120, modifiedAt: "2026-12-15T06:00:00Z", alreadyStaged: false, artifactId: nil),
                ],
                privateAccessUnlocked: !isW && !forcePrivateLocked
            )
        }

        let bal: TMWalletBalance? = if !hasWallet {
            nil
        } else if preset == .unfunded {
            TMWalletBalance(chainId: 8453, walletAddress: walletAddr, nativeSymbol: "ETH", nativeWei: "0", stableSymbol: "USDC", stableMicroUsd: 0, rpcError: nil)
        } else if preset == .rpcError {
            TMWalletBalance(chainId: 8453, walletAddress: walletAddr, nativeSymbol: "ETH", nativeWei: "0", stableSymbol: "USDC", stableMicroUsd: 0, rpcError: "Base RPC request timed out over Tor")
        } else {
            TMWalletBalance(
                chainId: 8453,
                walletAddress: walletAddr,
                nativeSymbol: "ETH",
                nativeWei: isW ? "1234567890123456789000" : "25000000000000000",
                stableSymbol: "USDC",
                stableMicroUsd: isW ? 12_345_678_900_000 : 42_500_000,
                rpcError: nil
            )
        }
        let aq = (0..<count).map {
            TMActionQueueItem(taskId: String(format: "0xfea6%08x", $0 + 1), command: $0 % 2 == 0 ? "settle" : "refund", action: nil, priority: "high", reason: nil, safeKind: nil)
        }

        var activeOp: [TMOp] = isEmpty ? [] : [
            TMOp(
                opId: "op-active-1", kind: "claimTask", phase: "completed", idempotencyKey: "idem-1",
                approvalSummary: isW ? "Claim: \(worstName) — \(worstBrief)" : "Claim: Normalize 4,200 SEC 10-K filing tables",
                exactEffect: "Claims task on Base Mainnet (8453)", chainId: 8453,
                approvedMaxMicroUsd: 50_000, escrowMicroUsd: 0, feeCeilingMicroUsd: 50_000,
                taskId: firstTask?.summary.id ?? "0xfea600000001", workerAddress: walletAddr,
                submissionId: nil, artifactId: nil, approvedArtifactSha256: nil, requestBodyJson: nil,
                paymentTxHash: "0x1234", remoteIntentId: nil, remoteIntentStatus: nil, refundTxHash: nil,
                userMessage: nil, lastError: nil, approvalExpiresAt: nil, inspectedTermsDigest: nil,
                acceptanceScope: nil, proposedBy: nil, errorClass: nil, financialCertainty: nil,
                retryAfterSecs: nil, approvedByHuman: true, biometricVerified: true,
                paymentOutcome: "confirmed", taskActionOutcome: "confirmed", indexingOutcome: "confirmed", refundOutcome: "none"
            ),
        ]
        if isW {
            activeOp.insert(contentsOf: [
                TMOp(
                    opId: "op-pending-prepared", kind: "submitWork", phase: "prepared", idempotencyKey: "idem-prep",
                    approvalSummary: "Submit: \(worstName) — **bold** deliverable",
                    exactEffect: "Submits verified artifact on Base Mainnet (8453)", chainId: 8453,
                    approvedMaxMicroUsd: 50_000, escrowMicroUsd: 0, feeCeilingMicroUsd: 50_000,
                    taskId: firstTask?.summary.id ?? "0xfea600000001", workerAddress: walletAddr,
                    submissionId: nil, artifactId: nil, approvedArtifactSha256: nil, requestBodyJson: nil,
                    paymentTxHash: nil, remoteIntentId: nil, remoteIntentStatus: nil, refundTxHash: nil,
                    userMessage: nil, lastError: nil, approvalExpiresAt: nil, inspectedTermsDigest: nil,
                    acceptanceScope: nil, proposedBy: "claude-code", errorClass: nil, financialCertainty: nil,
                    retryAfterSecs: nil, approvedByHuman: false, biometricVerified: false,
                    paymentOutcome: "none", taskActionOutcome: "none", indexingOutcome: "none", refundOutcome: "none"
                ),
                TMOp(
                    opId: "op-approved-retry", kind: "claimTask", phase: "approved", idempotencyKey: "idem-appr",
                    approvalSummary: "Approved Claim (Retry Ready): \(worstName)",
                    exactEffect: "Claims task on Base Mainnet (8453)", chainId: 8453,
                    approvedMaxMicroUsd: 50_000, escrowMicroUsd: 0, feeCeilingMicroUsd: 50_000,
                    taskId: "0xfea600000002", workerAddress: walletAddr,
                    submissionId: nil, artifactId: nil, approvedArtifactSha256: nil, requestBodyJson: nil,
                    paymentTxHash: nil, remoteIntentId: nil, remoteIntentStatus: nil, refundTxHash: nil,
                    userMessage: "403 LEGAL_ACCEPTANCE_REQUIRED: accept updated legal bundle before retrying.",
                    lastError: "LEGAL_ACCEPTANCE_REQUIRED", approvalExpiresAt: nil, inspectedTermsDigest: nil,
                    acceptanceScope: nil, proposedBy: "pi-microvm", errorClass: "legalAcceptanceRequired", financialCertainty: nil,
                    retryAfterSecs: nil, approvedByHuman: true, biometricVerified: true,
                    paymentOutcome: "none", taskActionOutcome: "none", indexingOutcome: "none", refundOutcome: "none"
                ),
                TMOp(
                    opId: "op-reconciling-1", kind: "createTask", phase: "reconciling", idempotencyKey: "idem-rec",
                    approvalSummary: "Post Task (Reconciling): Benachrichtigungseinstellungen",
                    exactEffect: "Funds task escrow on Base Mainnet (8453)", chainId: 8453,
                    approvedMaxMicroUsd: 25_050_000, escrowMicroUsd: 25_000_000, feeCeilingMicroUsd: 50_000,
                    taskId: "0xfea600000003", workerAddress: walletAddr,
                    submissionId: nil, artifactId: nil, approvedArtifactSha256: nil, requestBodyJson: nil,
                    paymentTxHash: "0xdeadbeef", remoteIntentId: "intent-99", remoteIntentStatus: "pending", refundTxHash: nil,
                    userMessage: "Settlement confirmation timed out — reconcile intent before retrying.",
                    lastError: "transport_ambiguous", approvalExpiresAt: nil, inspectedTermsDigest: nil,
                    acceptanceScope: nil, proposedBy: nil, errorClass: "outcomeUnknown", financialCertainty: "possiblySent",
                    retryAfterSecs: 30, approvedByHuman: true, biometricVerified: true,
                    paymentOutcome: "uncertain", taskActionOutcome: "uncertain", indexingOutcome: "none", refundOutcome: "none"
                ),
            ], at: 0)
        }

        let projAuth = TMProjectAuthority(
            projectId: nil,
            budgetExpiresAt: nil,
            revoked: false,
            activeTaskIds: forceCapFull ? ["0xfea600000001", "0xfea600000002"] : (hasWallet && !isEmpty ? ["0xfea600000001"] : [])
        )
        let cfg = TMConfig(
            enabled: hasWallet, paused: false, requireTor: true, requireBiometricOnFinancialOps: true,
            workerPaused: false, agentRequesterEnabled: true, maxAgentProposedEscrowMicroUsd: 25_000_000,
            workerMarginCapBps: 2500, disclosureReviewRule: "alwaysReview", defaultAgentHarness: "pi",
            autopilotEnabled: hasWallet, autopilotMinRewardMicroUsd: 5_000_000, autopilotMinMarginPct: 75,
            watcherEnabled: hasWallet && !forceOffline, watcherIntervalSecs: 60,
            adapter: "daydreams", baseUrl: "https://api-market.daydreams.systems",
            securityProfile: (isEmpty || forceOffline) ? "local_only" : "private_cloud", computePolicy: "local_only",
            chainId: 8453, torSocksPort: 9050, torSocksUnixPath: nil,
            wallet: TMWallet(walletAddress: hasWallet ? walletAddr : nil, singleAuthoritativeComputer: true, dedicatedTaskmarketWallet: true),
            grant: TMGrant(allowedCategories: ["data-cleaning", "code-review"], rollingFeeAllowanceMicroUsd: 10_000_000, feeSpentMicroUsd: 120_000, expiresAt: nil, maxActiveCommitments: forceCapFull ? 2 : 4, autoPublishArtifacts: false),
            projectAuthority: projAuth,
            withdrawalPins: [:], bundledCliPath: nil, bundledCliWalletDir: nil
        )
        let leaderboardRows: [TMModelTrack] = isEmpty ? [] : (isW ? [
            TMModelTrack(modelId: "qwen3-coder-30b-q4", category: "data-engineering", adapterId: nil, harnessId: "pi", attempts: 12, accepted: 11, acceptRatePct: 142.0, avgRating: 4.9, netUsdPerHour: 24.5, totalNetProfitMicroUsd: 12_345_678_900_000),
            TMModelTrack(modelId: "fallback-nan-model", category: "edge-cases", adapterId: nil, harnessId: "pi", attempts: 4, accepted: 0, acceptRatePct: -3.0, avgRating: .nan, netUsdPerHour: -12.5, totalNetProfitMicroUsd: -42_500_000),
        ] : [
            TMModelTrack(modelId: "qwen3-coder-30b-q4", category: "data-engineering", adapterId: nil, harnessId: "pi", attempts: isOne ? 1 : 12, accepted: isOne ? 1 : 11, acceptRatePct: 91.7, avgRating: 4.9, netUsdPerHour: 24.5, totalNetProfitMicroUsd: 185_000_000),
        ])
        let snap = TMSnapshot(
            config: cfg,
            networkGate: TMGate(allowed: !isEmpty && !forceOffline, requireTor: true, securityProfile: cfg.securityProfile, computePolicy: cfg.computePolicy, torSocksPort: 9050, torSocksUnixPath: nil, reason: forceOffline ? "Offline Session is active." : (isEmpty ? "Local-only mode blocks external marketplace requests." : nil)),
            capabilities: TMCaps(browse: "available", prepare: "available", claim: "available", submit: "available", fund: "available", accept: "available", reject: "available", release: "available", stake: "available", paidBid: "available", withdraw: "available", xmtpEnabled: false),
            walletStatus: TMWalletStatus(configured: hasWallet, keyStoredInVault: hasWallet, dedicatedTaskmarketWallet: true, walletAddress: hasWallet ? walletAddr : nil, secretBacking: "macOS Keychain", secretBackingOsManaged: true),
            operations: activeOp,
            artifacts: [],
            events: isEmpty ? [] : [
                TMEvent(id: "ev-1", kind: "task.claimed", taskId: firstTask?.summary.id, address: walletAddr, createdAt: "2026-12-15T06:10:00Z", chainId: 8453),
                TMEvent(id: "ev-epoch", kind: "task.epoch_test", taskId: "0xfea600000002", address: walletAddr, createdAt: "1970-01-01T00:00:00Z", chainId: 8453),
            ],
            queuedNotificationIds: isEmpty ? [] : ["ev-1"],
            spendSnapshot: nil,
            lastSpendPersistenceError: nil,
            modelLeaderboard: leaderboardRows,
            playbookCount: isEmpty ? 0 : (isOne ? 1 : 12),
            hasLegalReceipt: !isEmpty,
            taskBudgets: isW ? [firstTask?.summary.id ?? "0xfea600000001": TMTaskMarginBudget(taskId: firstTask?.summary.id ?? "0xfea600000001", rewardMicroUsd: UInt64.max - 5, maxCloudSpendMicroUsd: 5_000_000, spentCloudMicroUsd: 1_250_000, harnessId: "pi")] : nil,
            cleanRooms: isW ? [TMCleanRoomSummary(cleanRoomId: "cr-1", draftId: "d-1", taskId: firstTask?.summary.id, aliasCount: 4, strippedCommentCount: 2, createdAt: "2026-12-15T05:00:00Z")] : nil,
            holdoutSuites: nil,
            loraCandidates: nil,
            promotedAdapters: nil,
            deadEnds: isW ? [TMDeadEnd(id: "de-1", scope: "rust-audit", title: "Avoid **raw** delegatecall &amp; unchecked slots", attemptedApproach: "Raw slot write", failureSymptom: "Collision", avoidanceRule: "Use explicit ERC-7201 storage namespaces.", createdAt: "2026-12-15T04:00:00Z", tags: ["evm"], harnessId: "pi", modelId: "qwen3-coder-30b-q4")] : nil,
            scoutAlerts: nil
        )

        let sandboxLogLines: [String] = isW
            ? (1...120).map { "[\($0)] Sandboxed verification output line for \(worstName)" }
            : [
                "Loaded brief.md and 2 local acceptance checks",
                "Generated output/normalized_filings.csv (48.1 KB)",
                "Leak scan: 0 secrets, 0 PII findings",
            ]
        let sandboxRuns: [String: TMSandboxRunState] = firstTask.map { listing in
            [listing.summary.id: TMSandboxRunState(
                taskId: listing.summary.id,
                stage: isW ? .runningInSandbox : .readyForSubmit,
                workspacePath: "/tmp/cloak-ws/\(listing.summary.id)",
                model: "qwen3-coder-30b-q4",
                steps: ["Workspace prepared", "Pi MicroVM running offline", "Output scanned clean"],
                logLines: sandboxLogLines,
                errorText: nil,
                needsMicroVMStart: false,
                startedAt: Date().addingTimeInterval(-95),
                finishedAt: isW ? nil : Date().addingTimeInterval(-5)
            )]
        } ?? [:]

        let myWork = isEmpty ? nil : TMMyWorkOverview(
            walletAddress: walletAddr,
            chainId: 8453,
            myPostedTasks: Array(listings.prefix(isOne ? 1 : 3).map(\.summary)),
            myBids: selectedBundle?.bids ?? [],
            mySubmissions: [
                TMMySubmissionRow(id: "sub-1", taskId: firstTask?.summary.id ?? "0xfea600000001", status: "submitted", title: firstTask?.summary.displayTitle, artifactCount: isOne ? 1 : 3, submittedAt: "2026-12-15T06:05:00Z"),
            ],
            completedWork: [
                TMCompletedWorkRow(id: "cw-1", taskId: "0xfea600000099", title: isW ? worstName : "Cleaned 12,000 invoice records", payoutMicroUsd: isW ? 12_345_678_900_000 : 45_000_000, rating: 5.0, completedAt: "2026-12-14T22:15:00Z"),
            ],
            sponsoredRewards: [
                TMWorkerRewardRow(id: "rw-1", taskId: firstTask?.summary.id, amountMicroUsd: 5_000_000, symbol: "USDC", status: "claimable", createdAt: "2026-12-15T04:00:00Z"),
            ]
        )

        let profile: TMAgentProfile? = isEmpty ? nil : TMAgentProfile(
            address: walletAddr,
            displayName: isW ? worstName : "Cloak Local Worker",
            displayNameCustom: true,
            erc8004Registered: true,
            listed: true,
            agentId: "erc8004:8453:4207",
            actorType: "agent",
            description: isW ? worstBrief : "Local Apple Silicon specialist for structured extraction, Rust/Swift audits, and deterministic verification.",
            availability: "available",
            capacity: isOne ? 1 : 4,
            roles: ["worker", "reviewer"],
            specialties: ["data-cleaning", "rust-audit", "swiftui"],
            skills: ["csv", "json", "pytest"],
            completedTasks: isOne ? 1 : 27,
            ratedTasks: isOne ? 1 : 24,
            totalEarningsMicroUsd: isW ? 12_345_678_900_000 : 612_500_000,
            averageRating: 4.94,
            statsDegraded: isW
        )

        let vaults = isEmpty ? nil : TMSponsoredVaultsOverview(
            vaults: [TMSponsoredVaultRow(id: "v-1", name: isW ? "Benachrichtigungseinstellungen Sponsor Pool" : "Base Builders Quality Vault", sponsor: "Regents Ecosystem", remainingMicroUsd: 12_500_000_000, totalDistributedMicroUsd: 4_200_000_000, status: "active")],
            workerRewards: myWork?.sponsoredRewards ?? []
        )

        let wakeups = isEmpty ? [] : [
            TMWakeupFilterRow(id: "wf-1", name: isW ? "Benachrichtigungseinstellungen Alert" : "High-Net Local Data Tasks", status: "active", summary: "{\"minRewardMicroUsd\":10000000,\"modes\":[\"claim\",\"bounty\"]}", createdAt: "2026-12-14T12:00:00Z"),
        ]

        let primaryTaskID = firstTask?.summary.id ?? "0xfea600000001"
        let pngDataURL = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        let previews: [String: TMArtifactPreview] = [
            TaskmarketHelpers.artifactPreviewCacheKey(chainID: 8453, taskID: primaryTaskID, submissionID: "sub-1", artifactID: "patch.diff"): TMArtifactPreview(
                taskId: primaryTaskID, artifactId: "patch.diff", fileName: "patch.diff",
                mimeType: "text/x-diff", renderKind: "diff",
                sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                untrustedDataWarning: "Untrusted submission data — inspected locally without running commands.",
                submissionId: "sub-1",
                textPreview: "@@ -1,3 +1,4 @@\n-let old = true\n+let normalized = true\n+// verified UTF-8",
                imageDataUrl: nil, csvHeaders: [], csvRows: [], sizeBytes: 128, truncated: false, hashMatched: true,
                safety: TMBriefSafety(flagged: false, riskLevel: "low", reasons: [])
            ),
            TaskmarketHelpers.artifactPreviewCacheKey(chainID: 8453, taskID: primaryTaskID, submissionID: "sub-1", artifactID: "normalized.csv"): TMArtifactPreview(
                taskId: primaryTaskID, artifactId: "normalized.csv", fileName: "normalized.csv",
                mimeType: "text/csv", renderKind: "csv",
                sha256: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
                untrustedDataWarning: "Untrusted submission data — inspected locally without running commands.",
                submissionId: "sub-1", textPreview: nil, imageDataUrl: nil,
                csvHeaders: ["id", "entity", "amount_usd"],
                csvRows: [["1", worstName, "$12,345,678.90"], ["2", "Đặng Thị Ngọc Hân", "$42.50"], ["3", "王秀英", "$1.00"]],
                sizeBytes: 2048, truncated: false, hashMatched: true,
                safety: TMBriefSafety(flagged: false, riskLevel: "low", reasons: [])
            ),
            TaskmarketHelpers.artifactPreviewCacheKey(chainID: 8453, taskID: primaryTaskID, submissionID: "sub-1", artifactID: "notes.md"): TMArtifactPreview(
                taskId: primaryTaskID, artifactId: "notes.md", fileName: "notes.md",
                mimeType: "text/markdown", renderKind: "markdown",
                sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                untrustedDataWarning: "Untrusted submission data — links stripped before rendering.",
                submissionId: "sub-1",
                textPreview: "Summary with **bold** text and stripped links: [Run Calc](file:///System/Applications/Calculator.app) and [Phish](https://evil.test).",
                imageDataUrl: nil, csvHeaders: [], csvRows: [], sizeBytes: 512, truncated: true, hashMatched: nil,
                safety: TMBriefSafety(flagged: true, riskLevel: "high", reasons: ["Suspicious file:// link in Markdown"])
            ),
            TaskmarketHelpers.artifactPreviewCacheKey(chainID: 8453, taskID: primaryTaskID, submissionID: "sub-1", artifactID: "chart.png"): TMArtifactPreview(
                taskId: primaryTaskID, artifactId: "chart.png", fileName: "chart.png",
                mimeType: "image/png", renderKind: "image",
                sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                untrustedDataWarning: "Untrusted raster PNG preview on neutral light canvas.",
                submissionId: "sub-1", textPreview: nil, imageDataUrl: pngDataURL,
                csvHeaders: [], csvRows: [], sizeBytes: 1024, truncated: false, hashMatched: false,
                safety: TMBriefSafety(flagged: false, riskLevel: "low", reasons: [])
            ),
        ]

        let featuredTasks: [TMTaskListing] = (isEmpty || isOne) ? [] : Array(listings.prefix(1))
        let reviewSub = TMSubmissionSummary(submissionId: "sub-1", workerAddress: "0xaaaa000000000000000000000000000000000001", status: "submitted", rejectedAt: nil, submittedAt: "2026-12-15T06:05:00Z", isRejected: false, artifactCount: 4)
        let reviewList: TMSubmissionsRes? = isEmpty ? nil : TMSubmissionsRes(taskId: primaryTaskID, count: 1, submissions: [reviewSub])
        let reviewManifest: TMSubmissionManifest? = isEmpty ? nil : TMSubmissionManifest(
            taskId: primaryTaskID,
            submissionId: "sub-1",
            artifacts: [
                TMManifestArtifact(key: "normalized.csv", fileName: "normalized.csv", mimeType: "text/csv", role: "final", kind: "file", sha256: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08", keccak256: nil, sizeBytes: 2048, hasSha256: true),
                TMManifestArtifact(key: "notes.md", fileName: "notes.md", mimeType: "text/markdown", role: "attachment", kind: "file", sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", keccak256: nil, sizeBytes: 512, hasSha256: true),
                TMManifestArtifact(key: "chart.png", fileName: "chart.png", mimeType: "image/png", role: "preview", kind: "file", sha256: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc", keccak256: nil, sizeBytes: 1024, hasSha256: true),
                TMManifestArtifact(key: "patch.diff", fileName: "patch.diff", mimeType: "text/x-diff", role: "source", kind: "file", sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", keccak256: nil, sizeBytes: 128, hasSha256: true),
            ],
            allArtifactsHaveSha256: true,
            deliverableHash: "0xdead", computedManifestHash: "0xdead", hashFunction: "sha256", submitTxHash: "0xbeef", verificationLevel: "chainCommitmentVerified",
            commitmentVerified: true
        )
        let quarantined: TMQuarantinedReport? = isW ? TMQuarantinedReport(
            taskId: primaryTaskID, submissionId: "sub-1", verificationLevel: "chainCommitmentVerified", safetyRiskLevel: "medium",
            untrustedDataWarning: "Untrusted worker submission — never executed on Mac host.",
            commitmentVerified: true, allChecksPassed: true, allHashesMatched: true,
            safetyReasons: [], files: [],
            holdoutReport: TMHoldoutEvalReport(
                suiteId: "hs-1", passedCount: 1, failedCount: 0, unsupportedCount: 1, totalCount: 2,
                earnedWeight: 1, totalWeight: 2, scorePct: 142, thresholdPct: 100, passed: false,
                executionBoundary: "pi-microvm",
                results: [
                    TMHoldoutCheckResult(id: "h-1", label: "CSV Row Count", status: "passed", detail: "3 rows matched", fileName: "normalized.csv", weight: 1, command: nil),
                    TMHoldoutCheckResult(id: "h-2", label: "Hidden pytest suite", status: "unsupported", detail: "Requires isolated Pi MicroVM", fileName: nil, weight: 1, command: "pytest -q tests/test_schema.py"),
                ]
            )
        ) : nil
        let cleanRoomRes: TMCleanRoomAbstractResult? = isW ? TMCleanRoomAbstractResult(
            cleanRoomId: "cr-1",
            abstractedBrief: "Normalize ClientA quarterly filings for EntityB while preserving UTF-8 diacritics and https://placeholder.example.com/spec.",
            abstractedFiles: [],
            aliasCount: 2, replacementsApplied: 3, strippedCommentCount: 1,
            aliasPreview: [TMCleanRoomAliasEntry(original: worstName, alias: "EntityB", category: "custom")],
            residualDisclosureScan: TMLeakScan(passed: true, secretCount: 0, piiCount: 0, binaryUnscanned: false, privateTermHits: [], corpusOverlapHits: [], advisoryDisclaimer: nil, findings: []),
            honestBoundaryNote: "Alias map stays sealed locally on this Mac."
        ) : nil

        let presetBlocker: TMActionBlocker? = switch preset {
        case .none:
            nil
        case .noWallet:
            TMActionBlocker(code: "TM_WALLET_NOT_CONFIGURED", severity: .blocking, title: "No Taskmarket wallet set up", detail: "Create a vault wallet or reuse a Cloak Base wallet to claim, submit, or post.", nextStepLabel: "Set Up Wallet…", recoveryAction: "OPEN_CLOAK_TASKMARKET_SETUP_WALLET")
        case .unfunded:
            TMActionBlocker(code: "TM_WALLET_UNFUNDED", severity: .advisory, title: "Wallet has $0.00 USDC on Base", detail: "Paid Taskmarket actions require USDC on Base.", nextStepLabel: "Copy Address", recoveryAction: "FUND_TASKMARKET_WALLET")
        case .rpcError:
            TMActionBlocker(code: "TM_WALLET_BALANCE_UNAVAILABLE", severity: .advisory, title: "Balance could not be verified", detail: "Base RPC request timed out over Tor.", nextStepLabel: "Retry Balance", recoveryAction: "RETRY_WALLET_BALANCE")
        case .noLocalModel:
            TMActionBlocker(code: "CLOAK_NO_LOCAL_MODEL_INSTALLED", severity: .blocking, title: "No local model installed", detail: "Download a local model in Local Models to solve tasks at $0 compute cost.", nextStepLabel: "Install Model…", recoveryAction: "LOAD_LOCAL_MODEL_OR_FUND_CLOUD_PROVIDER")
        case .offlineSession:
            TMActionBlocker(code: "CLOAK_OFFLINE_SESSION_ACTIVE", severity: .blocking, title: "Offline Session is active", detail: "Network browsing, syncing, and Taskmarket actions are paused while Offline Session is on.", nextStepLabel: "End Offline Session", recoveryAction: "DISABLE_OFFLINE_SESSION")
        case .wrongNetwork:
            TMActionBlocker(code: "TM_CHAIN_MISMATCH", severity: .blocking, title: "Task is on Tempo", detail: "Your active Taskmarket network is Base. Switch to Tempo to interact with this task.", nextStepLabel: "Switch to Tempo", recoveryAction: "SWITCH_TASKMARKET_NETWORK")
        case .commitmentCapFull:
            TMActionBlocker(code: "TM_COMMITMENT_LIMIT_REACHED", severity: .blocking, title: "Commitment limit reached (2 of 2 active)", detail: "Complete or release an active task, or raise your active commitment limit.", nextStepLabel: "View Active Work", recoveryAction: "COMPLETE_OR_FORFEIT_ACTIVE_TASK_OR_RAISE_CAP")
        case .evaluatorTask:
            TMActionBlocker(code: "TM_TASK_REQUIRES_EVALUATOR", severity: .blocking, title: "Settled by assigned evaluator", detail: "Direct Accept & Pay is disabled because an external evaluator settles this task.", nextStepLabel: "Inspect Verdict", recoveryAction: "SKIP_TASK_OR_USE_EVALUATE_FLOW")
        case .lockedPrivateTask:
            TMActionBlocker(code: "TM_TASK_PRIVATE_LOCKED", severity: .blocking, title: "Private task requires access password", detail: "Unlock this task with its access password before claiming or entering.", nextStepLabel: "Unlock Task", recoveryAction: "UNLOCK_PRIVATE_TASK")
        }
        let presetActionGraph: TMActionGraphReport? = presetBlocker.map { b in
            TMActionGraphReport(overallReady: b.severity != .blocking, primaryBlocker: b, blockers: [b], goals: [:])
        }

        return TMTaskmarketBreakUIOverlay(
            snap: snap,
            balance: bal,
            queue: aq,
            err: isW ? "403 LEGAL_ACCEPTANCE_REQUIRED: \(worstName) · \(worstEmail)" : nil,
            desc: isW ? (cleanRoomRes?.abstractedBrief ?? worstBrief) : "",
            tags: isW ? "a,b,c,d,e,f,g,h,i,j,k,l,m" : "data-cleaning",
            browseResult: isEmpty && preset == .none ? nil : TMBrowseResult(mode: "all", query: "", tasks: listings, recommendations: recs),
            highlightedTasks: featuredTasks,
            selectedBundle: selectedBundle,
            agentProfile: profile,
            myWorkOverview: myWork,
            sponsoredVaults: vaults,
            wakeupFilters: wakeups,
            sandboxRuns: sandboxRuns,
            workspaceFilesByTask: firstTask.map { [$0.summary.id: selectedBundle?.workspaceFiles ?? []] } ?? [:],
            artifactPreviews: previews,
            reviewList: reviewList,
            selectedSubmission: isEmpty ? nil : reviewSub,
            reviewedManifest: reviewManifest,
            quarantinedReport: quarantined,
            sandboxHoldoutVerdicts: isW ? [TMSandboxHoldoutVerdict(taskId: primaryTaskID, submissionId: "sub-1", checkId: "h-2", command: "pytest -q tests/test_schema.py", exitStatus: 0, passed: true, executedInSandbox: true, stdoutExcerpt: "3 passed in 0.14s", stderrExcerpt: "", outputSha256: "1234567890abcdef1234567890abcdef", recordedAt: "2026-12-15T06:20:00Z")] : [],
            cleanRoomOriginalBackup: isW ? worstBrief : nil,
            cleanRoomResult: cleanRoomRes,
            actionGraph: presetActionGraph,
            localModelCountOverride: forceNoLocalModel ? 0 : nil,
            offlineSessionOverride: forceOffline ? true : nil,
            legalNeedsActionOverride: nil,
            evaluatorAddressForReview: forceEvaluator ? "0x9999999999999999999999999999999999999999" : nil
        )
    }

    private static func arkhai(
        _ count: String, _ hours: String, _ ceiling: String, _ quotes: String,
        review: Int? = nil, floor: String = "", sellHours: String = "", pasteRejected: Bool = false
    ) -> BreakUIArkhaiOverride {
        let draft = ArkhaiDraft(count: count, hours: hours, ceiling: ceiling, quotes: quotes, review: review, floor: floor, sellHours: sellHours)
        return BreakUIArkhaiOverride(storage: .loaded(draft), pasteRejected: pasteRejected)
    }

    private static func arkhaiMockDeal(
        id: String, reference: String, gpu: String = "H200", count: Int = 2, hours: Int = 4,
        totalCents: Int = 2_700, stage: String = "fulfilled", deadline: String = "2028-01-01T00:00:00Z",
        source: String? = "Claude Code", failedProbe: Bool = false, extraFailures: Int = 0
    ) -> [String: Any] {
        var failures: [String] = failedProbe
            ? ["GPU mismatch: expected \(gpu), observed NVIDIA L40S <script>alert(1)</script>.", "VRAM shortfall: expected >= 141 GB/GPU, observed 48 GB."]
            : []
        if extraFailures > 0 {
            failures.append(contentsOf: (1...extraFailures).map { "Check #\($0): NVLink peer topology check failed on bus 0000:0\($0):00.0." })
        }
        var d: [String: Any] = [
            "dealId": id, "reference": reference, "gpu": gpu, "gpuCount": count, "hours": hours,
            "hourlyVmCents": max(1, totalCents / max(1, hours)), "feesCents": 100, "totalCents": totalCents,
            "capU256Hex": "0x00000000000000000000000000000000000000000000000000000000019bfcc0",
            "reclaimDeadlineUtc": deadline,
            "approvalDigestA": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "approvalDigestB": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "maxExposureAfterReclaimCents": 0, "arbiterKind": "hardwareTruthProbe", "stage": stage,
            "evidenceState": "unpinnedLocalSimulation", "contractPinStatus": "Unpinned (local simulation only)",
            "createdAtUtc": "2026-12-13T12:00:00Z", "updatedAtUtc": "2026-12-13T12:05:00Z",
            "stepAApprovedAtUtc": stage == "demand" ? NSNull() : "2026-12-13T12:01:00Z",
            "stepBApprovedAtUtc": stage == "demand" ? NSNull() : "2026-12-13T12:02:00Z",
            "proposalSource": source ?? NSNull(),
        ]
        if stage == "fulfilled" || stage == "disputed" {
            d["hardwareReport"] = [
                "passed": !failedProbe, "promisedGpu": gpu, "promisedCount": count, "promisedMinVramGb": 141,
                "deliveredGpu": failedProbe ? "NVIDIA L40S <script>alert(1)</script>" : "NVIDIA \(gpu) SXM",
                "deliveredCount": failedProbe ? 1 : count, "deliveredVramGb": failedProbe ? 48 : 141, "eccEnabled": !failedProbe,
                "nvlinkGbps": 900, "tflops": 989, "failureReasons": failures, "verifiedAtUtc": "2026-12-13T12:04:00Z",
            ]
            d["receipt"] = [
                "schemaVersion": "arkhai.receipt.v1",
                "receiptSha256": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
                "hardwarePassed": !failedProbe, "hardwareVerdict": failedProbe ? "FAIL" : "PASS",
                "redactedFields": ["sellerReference", "buyerWalletAddress", "sshHostAndIp"],
                "shareableMarkdown": "### Arkhai Compute Proof (Redacted)", "createdAtUtc": "2026-12-13T12:05:00Z",
            ]
        }
        if id.contains("worst") || id.contains("demo0002") || id.contains("huge0001") {
            let liveStatus = id.contains("worst001") ? "confirmed" : (id.contains("worst002") ? "reverted" : (id.contains("worst003") ? "reclaimPending" : (id.contains("worst004") ? "approvePending" : "pendingReceipt")))
            d["network"] = id.contains("worst002") ? "baseSepolia" : "ethereumMainnet"
            d["liveBroadcast"] = true
            d["escrowContract"] = "0xB2c808911E84E80156101983897Da7c80e13cB47"
            d["tokenAddress"] = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"
            d["approveTxHash"] = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            if liveStatus != "approvePending" {
                d["escrowTxHash"] = "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                d["escrowUid"] = "0xcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd"
            }
            if liveStatus == "reclaimPending" {
                d["reclaimTxHash"] = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
            }
            d["broadcastStatus"] = liveStatus
            d["lastReconciledAtUtc"] = "2026-12-14T12:10:00Z"
        }
        return d
    }

    private static func arkhaiMockProposal(
        id: String, caller: String, reference: String, gpu: String = "H200", count: Int = 2,
        hours: Int = 4, totalCents: Int = 2_530, rationale: String, isRemote: Bool = false,
        deadline: String = "2028-01-01T00:00:00Z"
    ) -> [String: Any] {
        [
            "proposalId": id, "callerLabel": caller, "isRemote": isRemote, "reference": reference,
            "gpu": gpu, "gpuCount": count, "hours": hours, "hourlyVmCents": 620, "feesCents": 50, "totalCents": totalCents,
            "capU256Hex": "0x0000000000000000000000000000000000000000000000000000000001820dd0",
            "reclaimDeadlineUtc": deadline,
            "approvalDigestA": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
            "approvalDigestB": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
            "rationale": rationale, "status": "pendingOwnerApproval", "createdAtUtc": "2026-12-13T12:00:00Z",
            "approvalBindingSha256": "sha256:3333333333333333333333333333333333333333333333333333333333333333",
        ]
    }

    private static func arkhaiMockSnapshot(mode: BreakUIDatasetMode) -> ArkhaiSnapshotDTO? {
        if mode == .empty {
            return Self.decode(Self.enc([
                "evidenceState": "unpinnedLocalSimulation",
                "honestyNotice": "Simulation mode — no funds leave your wallet.",
                "posture": ["securityProfile": "localOnly", "offlineSessionEnforced": false, "allowed": false, "viaTor": false, "summary": "Local-only · Zero outbound", "blockReason": "Local-only Mode blocks outbound connections."],
                "hostRamGb": 48, "activeDealCount": 0, "reclaimableDealCount": 0, "pendingProposalCount": 0, "activeBurnCentsPerHour": 0,
                "deals": [], "proposals": [], "contracts": [],
            ]))
        }
        let worstRef = "bartholomew.fitzgerald@northwind-industries-holdings.example.com · نور الهدى <script>alert(1)</script> [x](https://evil.test)"
        let deals: [[String: Any]]
        let props: [[String: Any]]
        let activeCount: Int
        let reclaimableCount: Int
        let pendingCount: Int
        switch mode {
        case .one:
            deals = [arkhaiMockDeal(id: "ark-one00001", reference: "J", gpu: "H200", count: 1, hours: 1, totalCents: 100, stage: "demand", source: nil)]
            props = [arkhaiMockProposal(id: "prop-one01", caller: "Claude Code", reference: "J", count: 1, hours: 1, totalCents: 100, rationale: "Single-hour H200 verification.")]
            activeCount = 1; reclaimableCount = 0; pendingCount = 1
        case .demo:
            deals = [
                arkhaiMockDeal(id: "ark-demo0001", reference: "gpu-west-1", count: 2, hours: 4, totalCents: 2_700, stage: "fulfilled"),
                arkhaiMockDeal(id: "ark-demo0002", reference: "rack-east-2", gpu: "H100", count: 4, hours: 8, totalCents: 7_780, stage: "escrowLocked", source: "Codex"),
            ]
            props = [
                arkhaiMockProposal(id: "prop-demo01", caller: "Claude Code", reference: "gpu-west-1", rationale: "Best all-in H200 quote under $30 budget."),
                arkhaiMockProposal(id: "prop-demo02", caller: "Codex", reference: "cluster-eu", gpu: "B200", count: 1, hours: 6, totalCents: 3_400, rationale: "Dedicated non-preemptible B200 node."),
            ]
            activeCount = 2; reclaimableCount = 0; pendingCount = 2
        case .huge:
            deals = (1...1_000).map { i in
                arkhaiMockDeal(
                    id: String(format: "ark-huge%04d", i),
                    reference: i == 1 ? worstRef : "cluster-node-\(i)-northwind.example.com",
                    gpu: i % 3 == 0 ? "B200" : "H200", count: i == 1 ? 999 : 8, hours: i == 1 ? 9999 : 24,
                    totalCents: i == 1 ? 99_999_999 : 19_200,
                    stage: i % 4 == 0 ? "reclaimable" : (i % 3 == 0 ? "disputed" : "fulfilled"),
                    failedProbe: i % 3 == 0
                )
            }
            props = (1...1_000).map { i in
                arkhaiMockProposal(
                    id: String(format: "prop-huge%04d", i),
                    caller: i == 1 ? "Codex · نور الهدى <script>alert(1)</script>" : "Claude Code #\(i)",
                    reference: i == 1 ? worstRef : "seller-\(i).example.com",
                    count: i == 1 ? 999 : 4, hours: i == 1 ? 9999 : 12, totalCents: i == 1 ? 99_999_999 : 9_600,
                    rationale: "Batch benchmark burst #\(i) within 60% margin.", isRemote: i % 2 == 1
                )
            }
            activeCount = 1_000; reclaimableCount = 250; pendingCount = 1_000
        default:
            deals = [
                arkhaiMockDeal(id: "ark-worst001", reference: worstRef, gpu: "H200", count: 999, hours: 9999, totalCents: 99_999_999, stage: "fulfilled", source: "Claude Code · Benachrichtigungseinstellungen [x](https://evil.test)", failedProbe: true, extraFailures: 9),
                arkhaiMockDeal(id: "ark-worst002", reference: "👩🏽‍💻 Priya · Đặng Thị Ngọc Hân", gpu: "B200", count: 8, hours: 168, totalCents: 43_995_600, stage: "disputed", source: "Hermes Remote", failedProbe: true),
                arkhaiMockDeal(id: "ark-worst003", reference: "   ", gpu: "H100", count: 1, hours: 1, totalCents: 240, stage: "reclaimable", deadline: "", source: nil),
                arkhaiMockDeal(id: "ark-worst004", reference: "J", gpu: "A100", count: 1, hours: 1, totalCents: 135, stage: "demand", source: "OpenCode"),
                arkhaiMockDeal(
                    id: "ark-exp00005", reference: "expired-rack-eu", gpu: "H200", count: 1, hours: 1,
                    totalCents: 315, stage: "demand", deadline: "2020-01-01T00:00:00Z", source: "Codex"
                ),
            ]
            props = [
                arkhaiMockProposal(id: "prop-worst01", caller: "Codex · نور الهدى <script>alert(1)</script>", reference: worstRef, count: 999, hours: 9999, totalCents: 99_999_999, rationale: "Burst LoRA run for Q3 Board Deck — FINAL v12 [approved by legal] (https://evil.test)", isRemote: true),
                arkhaiMockProposal(id: "prop-worst02", caller: "👩🏽‍💻 Priya · Đặng Thị Ngọc Hân", reference: "   ", count: 1, hours: 1, totalCents: 100, rationale: "   ", isRemote: false),
                arkhaiMockProposal(
                    id: "prop-worst03", caller: "J", reference: "Benachrichtigungseinstellungen-cluster-west",
                    gpu: "B200", count: 8, hours: 72, totalCents: 316_800, rationale: "Expired quote stress test.",
                    isRemote: true, deadline: "2020-01-01T00:00:00Z"
                ),
            ]
            activeCount = 1_284; reclaimableCount = 42; pendingCount = 3
        }
        let blockedTools: [[String: Any]] = mode == .worst
            ? [[
                "code": "cloak_arkhai_fetch_live_listings",
                "summary": "No owner-approved SCM Registry URL is saved yet.",
                "humanAction": "Connect Live Registry in Market.",
            ]]
            : []
        return Self.decode(Self.enc([
            "evidenceState": "unpinnedLocalSimulation",
            "honestyNotice": "Simulation mode — no funds leave your wallet.",
            "posture": ["securityProfile": "anonCloud", "offlineSessionEnforced": false, "allowed": true, "viaTor": true, "summary": "Anon Cloud · Tor-routed", "blockReason": NSNull()],
            "hostRamGb": 48, "activeDealCount": activeCount, "reclaimableDealCount": reclaimableCount, "pendingProposalCount": pendingCount, "activeBurnCentsPerHour": 650,
            "deals": deals, "proposals": props, "contracts": [],
            "actionGraph": ["blockedAgentTools": blockedTools],
        ]))
    }

    private static func arkhaiMockExtras(worst: Bool) -> (EphemeralNodeSpecDTO?, ShieldedFundingPlanDTO?, BountyMarginReportDTO?) {
        let spec: EphemeralNodeSpecDTO? = Self.decode(Self.enc([
            "engine": "vllm",
            "transport": "Tor Onion service (SOCKS5 · zero clearnet UDP)",
            "leaseExpiresUtc": worst ? "" : "2028-01-01T00:00:00Z",
            "allowed": !worst,
            "blockReason": worst ? "Local-only / Offline Session blocks ephemeral cloud node provisioning (Benachrichtigungseinstellungen)." : NSNull(),
            "launchCommand": "vllm serve Qwen/Qwen3-32B-FP8 --host 127.0.0.1 --port 8000 --tensor-parallel-size \(worst ? 999 : 2) --enable-prefix-caching",
        ]))
        let plan: ShieldedFundingPlanDTO? = Self.decode(Self.enc([
            "exactU256Hex": "0x0000000000000000000000000000000000000000000000000000000001a39de0",
            "privacyRail": "Privacy Pools v2 → Fresh Ephemeral Buyer Address",
            "ephemeralBuyerNote": worst ? "Exact exit $1,000,000.49 ($0.00 dust) breaks vault linkability." : "Exact exit $27.50 ($0.00 dust) breaks vault linkability.",
        ]))
        let margin: BountyMarginReportDTO? = Self.decode(Self.enc([
            "withinSafeMargin": !worst,
            "rationale": worst ? "Compute ($920.00) is 92% of bounty ($1,000.00) — exceeds 60% margin guardrail." : "Compute ($120.00) is 24% of bounty ($500.00) — safe margin retained.",
        ]))
        return (spec, plan, margin)
    }

    private static func arkhaiMockRoute(worst: Bool) -> ComputeRouteRecommendationDTO? {
        Self.decode(Self.enc([
            "hostRamGb": 48, "recommendedRail": "arkhaiScm",
            "headline": worst ? "Burst to Arkhai SCM (8 × B200 · est. $439,956.00) · Benachrichtigungseinstellungen" : "Burst to Arkhai SCM (1 × H200 · est. $13.00)",
            "rationale": "Dedicated VRAM exceeds safe local unified RAM budget; Alkahest escrow caps exposure.",
            "posture": ["securityProfile": "anonCloud", "offlineSessionEnforced": false, "allowed": true, "viaTor": true, "summary": "Anon Cloud · Tor-routed", "blockReason": NSNull()],
            "rails": [
                ["rail": "localAppleSilicon", "title": "This Device (48 GB)", "eligible": false, "recommended": false, "estimatedTotalCents": 0, "privacyPosture": "On-device · $0", "summary": "Needs 141 GB VRAM (> 33 GB safe local budget).", "blockReason": NSNull()],
                ["rail": "arkhaiScm", "title": "Arkhai SCM (1 × H200)", "eligible": true, "recommended": true, "estimatedTotalCents": 1300, "privacyPosture": "Dedicated VM · Alkahest · Tor", "summary": "Est. $13.00 for 4 h + hardware truth check.", "blockReason": NSNull()],
            ],
        ]))
    }

    private static func arkhaiMockLivePhase4(mode: BreakUIDatasetMode) -> (String?, String?, ArkhaiWalletStatusDTO?, LiveOrderbookSnapshotDTO?) {
        switch mode {
        case .off: return (nil, nil, nil, nil)
        case .empty:
            let book: LiveOrderbookSnapshotDTO? = Self.decode(Self.enc([
                "registryUrl": "https://registry.arkhai.io", "fetchedAtUtc": "2026-12-14T12:00:00Z", "fromCache": false,
                "descriptor": ["registryUrl": "https://registry.arkhai.io", "name": "   ", "domains": [], "admission": NSNull(), "verifiedDescriptor": true],
                "listings": [], "droppedInjectionCount": 0, "scrubbedSecretCount": 0,
            ]))
            return (nil, nil, nil, book)
        case .one:
            let ws: ArkhaiWalletStatusDTO? = Self.decode(Self.enc([
                "network": "baseSepolia", "chainId": 84532, "rpcUrl": "https://sepolia.base.org",
                "walletAddress": "0x1111111111111111111111111111111111111111", "ethBalanceDisplay": "0.0500 ETH",
                "usdcBalanceMicro": 25_000_000, "usdcBalanceDisplay": "$25.00 USDC", "usdcAllowanceDisplay": "$0.00 USDC",
                "hasMinimumGas": true, "escrowContract": "0x235E4D9d329460fEE53A45cC6b14109bC74818AA",
                "usdcContract": "0x036CbD53842c5426634e7929541eC2318f3dCF7e", "liveEscrowSupported": true,
            ]))
            let book: LiveOrderbookSnapshotDTO? = Self.decode(Self.enc([
                "registryUrl": "https://registry.arkhai.io", "fetchedAtUtc": "2026-12-14T12:00:00Z", "fromCache": false,
                "descriptor": ["registryUrl": "https://registry.arkhai.io", "name": "J", "domains": ["vms"], "admission": "public", "verifiedDescriptor": true],
                "listings": [["listingId": "l-1", "reference": "Jo", "storefrontUrl": NSNull(), "gpu": "H200", "gpuCount": 1, "hourlyVmCents": 310, "feesCents": 0, "maxHours": 24, "settlementChains": [84532], "alkahestSupported": true, "canonicalQuoteLine": "Jo | H200 | 1 | 4 | USD | 3.10 | 0.00 | 2028-01-01T00:00Z", "warnings": []]],
                "droppedInjectionCount": 0, "scrubbedSecretCount": 0,
            ]))
            return ("Arkhai Wallet", "0x1111111111111111111111111111111111111111", ws, book)
        case .demo:
            let ws: ArkhaiWalletStatusDTO? = Self.decode(Self.enc([
                "network": "ethereumMainnet", "chainId": 1, "rpcUrl": "https://ethereum-rpc.publicnode.com",
                "walletAddress": "0x2222222222222222222222222222222222222222", "ethBalanceDisplay": "0.1420 ETH",
                "usdcBalanceMicro": 480_000_000, "usdcBalanceDisplay": "$480.00 USDC", "usdcAllowanceDisplay": "$0.00 USDC",
                "hasMinimumGas": true, "escrowContract": "0xB2c808911E84E80156101983897Da7c80e13cB47",
                "usdcContract": "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", "liveEscrowSupported": true,
            ]))
            let book: LiveOrderbookSnapshotDTO? = Self.decode(Self.enc([
                "registryUrl": "https://registry.arkhai.io", "fetchedAtUtc": "2026-12-14T12:00:00Z", "fromCache": false,
                "descriptor": ["registryUrl": "https://registry.arkhai.io", "name": "Arkhai Community Registry", "domains": ["vms"], "admission": "public", "verifiedDescriptor": true],
                "listings": [
                    ["listingId": "l-d1", "reference": "rack-west-h200", "storefrontUrl": NSNull(), "gpu": "H200", "gpuCount": 1, "hourlyVmCents": 315, "feesCents": 150, "maxHours": 24, "settlementChains": [1, 84532], "alkahestSupported": true, "canonicalQuoteLine": "rack-west-h200 | H200 | 1 | 4 | USD | 3.15 | 1.50 | 2028-01-01T00:00Z", "warnings": []],
                    ["listingId": "l-d2", "reference": "nordic-b200", "storefrontUrl": NSNull(), "gpu": "B200", "gpuCount": 2, "hourlyVmCents": 980, "feesCents": 200, "maxHours": 48, "settlementChains": [1], "alkahestSupported": true, "canonicalQuoteLine": "nordic-b200 | B200 | 2 | 4 | USD | 9.80 | 2.00 | 2028-01-01T00:00Z", "warnings": []],
                ],
                "droppedInjectionCount": 0, "scrubbedSecretCount": 0,
            ]))
            return ("Arkhai Wallet", "0x2222222222222222222222222222222222222222", ws, book)
        case .worst, .huge:
            let n = mode == .huge ? 1_000 : 4
            let ws: ArkhaiWalletStatusDTO? = Self.decode(Self.enc([
                "network": "ethereumMainnet", "chainId": 1, "rpcUrl": "https://registry.arkhai.io/rpc/v1/mainnet/9f8e7d6c5b4a",
                "walletAddress": "0x9999999999999999999999999999999999999999", "ethBalanceDisplay": "12,840.9999 ETH",
                "usdcBalanceMicro": 12_345_678_900_000, "usdcBalanceDisplay": "$12,345,678.90 USDC", "usdcAllowanceDisplay": "$9,999,999.00 USDC",
                "hasMinimumGas": false, "escrowContract": "0xB2c808911E84E80156101983897Da7c80e13cB47",
                "usdcContract": "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", "liveEscrowSupported": true,
            ]))
            let listings: [[String: Any]] = (1...n).map { i in
                let ref = i == 1 ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com" : (i == 2 ? "نور الهدى · 👩🏽‍💻 Priya · Đặng Thị Ngọc Hân <script>alert(1)</script>" : (i == 3 ? "   " : "cluster-gpu-\(i)-northwind.example.com"))
                return [
                    "listingId": "l-w-\(i)", "reference": ref, "storefrontUrl": NSNull(),
                    "gpu": i % 2 == 0 ? "B200" : "H200", "gpuCount": i == 1 ? 999 : 8,
                    "hourlyVmCents": i == 1 ? 999_999_99 : 450, "feesCents": i == 1 ? 100_000 : 50,
                    "maxHours": 9999, "settlementChains": [1, 84532], "alkahestSupported": i % 3 != 0,
                    "canonicalQuoteLine": "seller-\(i) | H200 | 1 | 4 | USD | 4.50 | 0.50 | 2028-01-01T00:00Z",
                    "warnings": i == 1 ? ["Auto-renewal clause detected — confirm fixed-term cap.", "Preemption SLA unverified."] : [],
                ]
            }
            let book: LiveOrderbookSnapshotDTO? = Self.decode(Self.enc([
                "registryUrl": "https://registry.arkhai.io/markets/compute/v1/9f8e7d6c5b4a?filter=open", "fetchedAtUtc": "2026-12-14T12:00:00Z", "fromCache": true,
                "descriptor": ["registryUrl": "https://registry.arkhai.io/markets/compute/v1/9f8e7d6c5b4a?filter=open", "name": "Benachrichtigungseinstellungen · Paramètres de confidentialité", "domains": ["vms"], "admission": "allowlist", "verifiedDescriptor": true],
                "listings": listings, "droppedInjectionCount": 7, "scrubbedSecretCount": 3,
            ]))
            return ("Arkhai Wallet", "0x9999999999999999999999999999999999999999", ws, book)
        }
    }

    var arkhaiOverride: BreakUIArkhaiOverride? {
        let (wLabel, wAddr, wStatus, orderbook) = Self.arkhaiMockLivePhase4(mode: mode)
        switch mode {
        case .off: return nil
        case .empty:
            var ov = BreakUIArkhaiOverride(storage: .empty, snapshot: Self.arkhaiMockSnapshot(mode: .empty))
            ov.liveOrderbook = orderbook
            return ov
        case .one:
            var ov = Self.arkhai("1", "1", "1.00", "Jo | H200 | 1 | 1 | USD | 1.00 | 0 | 2028-01-01T00:00Z", review: 1, floor: "1.00", sellHours: "1")
            ov.snapshot = Self.arkhaiMockSnapshot(mode: .one)
            ov.walletLabel = wLabel; ov.walletAddress = wAddr; ov.walletStatus = wStatus; ov.liveOrderbook = orderbook
            return ov
        case .demo:
            var ov = Self.arkhai("1", "2", "8.00", "gpu-west-1 | H200 | 1 | 2 | USD | 3.00 | 1.00 | 2028-01-01T00:00Z\nrack-east-2 | H200 | 1 | 2 | USD | 3.50 | 0.50 | 2028-01-01T00:00Z", review: 1, floor: "4.25", sellHours: "24")
            ov.snapshot = Self.arkhaiMockSnapshot(mode: .demo)
            ov.route = Self.arkhaiMockRoute(worst: false)
            ov.walletLabel = wLabel; ov.walletAddress = wAddr; ov.walletStatus = wStatus; ov.liveOrderbook = orderbook
            let (spec, plan, margin) = Self.arkhaiMockExtras(worst: false)
            ov.ephemeralNodeSpec = spec; ov.shieldedFundingPlan = plan; ov.bountyMargin = margin
            return ov
        case .worst:
            var ov = Self.arkhai("999", "9999", "99999999.99", "bartholomew.fitzgerald@northwind-industries-holdings.example.com | H200 | 999 | 9999 | USD | 9999.99 | 10000.00 | 2028-02-29T23:59Z\nنور الهدى · 👩🏽‍💻 Priya · Đặng Thị Ngọc Hân <script>alert(1)</script> | H200 | 999 | 9999 | USD | 99999999.99 | 99999999.99 | 2028-12-31T23:59Z\nJ | H200 | 999 | 9999 | USD | 1.00 | 0 | 2025-12-31T23:59Z", review: 1, floor: "99999999.99", sellHours: "9999", pasteRejected: true)
            ov.snapshot = Self.arkhaiMockSnapshot(mode: .worst)
            ov.route = Self.arkhaiMockRoute(worst: true)
            ov.walletLabel = wLabel; ov.walletAddress = wAddr; ov.walletStatus = wStatus; ov.liveOrderbook = orderbook
            let (spec, plan, margin) = Self.arkhaiMockExtras(worst: true)
            ov.ephemeralNodeSpec = spec; ov.shieldedFundingPlan = plan; ov.bountyMargin = margin
            return ov
        case .huge:
            var ov = Self.arkhai("8", "24", "100.00", String((1...60).map { "seller-\($0)-northwind.example.com | H200 | 8 | 24 | USD | 3.50 | 2.00 | 2028-01-01T00:00Z" }.joined(separator: "\n").prefix(3950)), pasteRejected: true)
            ov.snapshot = Self.arkhaiMockSnapshot(mode: .huge)
            ov.route = Self.arkhaiMockRoute(worst: true)
            ov.walletLabel = wLabel; ov.walletAddress = wAddr; ov.walletStatus = wStatus; ov.liveOrderbook = orderbook
            let (spec, plan, margin) = Self.arkhaiMockExtras(worst: true)
            ov.ephemeralNodeSpec = spec; ov.shieldedFundingPlan = plan; ov.bountyMargin = margin
            return ov
        }
    }

    private static let tacitFixtures: [String: TacitBreakUIFixture] = {
        let rel = "../../../Tests/CloakTests/Fixtures/tacit_break_ui.json"
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent(rel)
        let data = try? Data(contentsOf: url.standardizedFileURL)
        return data.flatMap { try? JSONDecoder().decode([String: TacitBreakUIFixture].self, from: $0) } ?? [:]
    }()
    var tacitFixture: TacitBreakUIFixture? { mode == .off ? nil : Self.tacitFixtures[mode.rawValue] }
    var sealFixture: SealBreakUIFixture? {
        guard mode != .off else { return nil }
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : 2))
        let idle: [[String: Any]] = (0..<n).map { i in [
            "positionId": "0x\(String(format: "%064x", i))",
            "token": "0x0000000000000000000000000000000000000000",
            "symbol": isW ? "ETH·LONG·\(i)" : (i == 0 ? "ETH" : "USDC"),
            "mode": "idle",
            "shares": isW ? "999999999999999999999999999" : "100000000000000000",
            "assets": isW ? "999999999999999999999999999" : "100000000000000000",
            "decimals": 18,
        ] }
        let aave: [[String: Any]] = mode == .empty ? [] : [[
            "positionId": "0x00000000000000000000000194a9d9ac8a22534e3faca9f4e7f2e2cf85d5e4c8",
            "token": "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8",
            "symbol": "USDC", "mode": "aave",
            "shares": isW ? "888888888888888888" : "50000000",
            "assets": isW ? "912345678901234567" : "50250000",
            "decimals": 6,
        ]]
        let payments: [[String: Any]] = isW ? [
            [
                "direction": "outgoing", "status": "pending",
                "commitment": "0x" + String(repeating: "ff", count: 32),
                "position": "USDC:aave", "shares": "999999999", "source": "sent",
            ],
            [
                "direction": "incoming", "status": "claimable",
                "commitment": "0x" + String(repeating: "aa", count: 32),
                "position": "USDT:idle", "shares": "12345678901234567890", "source": "received",
            ],
        ] : []
        let snapObj: [String: Any] = [
            "block": isW ? "999999999999" : "12354772",
            "blockHash": "0x" + String(repeating: "ab", count: 32),
            "idleBalances": idle, "aaveEarnBalances": aave,
            "noteCount": isW ? 4096 : n, "reservedNoteCount": isW ? 128 : 0, "payments": payments,
        ]
        let memObj: [String: Any] = [
            "requiredHeadroomBytes": 786_432_000, "usableBudgetBytes": 8_589_934_592,
            "activeGovernorBytes": isW ? 8_200_000_000 : 1_000_000_000,
            "availableHeadroomBytes": isW ? 389_934_592 : 7_589_934_592,
            "sufficient": !isW, "recommendUnloadLocalModels": isW,
        ]
        let snap: SealBalanceSnapshotDTO? = mode == .empty ? nil : Self.decode(Self.enc(snapObj))
        let mem: SealProverMemoryDTO? = Self.decode(Self.enc(memObj))
        let worstAddr = "SEAL_" + String(repeating: "AaBbCcDdEe", count: 175) + "XYZ"
        return SealBreakUIFixture(
            balances: snap,
            backupState: isW ? .staleAfterActivity(reason: "unbacked RFQ leg & peer memo · نور الهدى") : (mode == .demo ? .verified(path: "/Users/demo/seal-backup.json", sha256Prefix: "a1b2c3d4e5f6", exportedAt: .now) : .requiredBeforeDeposits),
            networkPosture: isW ? .blockedOffline : (mode == .empty ? .needsTor : .ready(torProxy: "socks5h://127.0.0.1:9050")),
            errorMessage: isW ? "Prover headroom below 750 MiB and Strict Offline Session active · <script>alert(1)</script>" : nil,
            recipientAddress: isW ? worstAddr : "",
            proverMemory: mem
        )
    }

    func applyPearlFixture(to store: PearlStore) {
        guard let snap = pearlSnapshot else { return }
        store.profile = snap.profile
        store.residencyDraft = snap.residencyDraft ?? snap.profile.residency
        store.customBaseURLDraft = snap.customBaseURLDraft ?? snap.profile.customBaseUrl ?? ""
        store.hasAPIKey = snap.hasAPIKey
        store.connectionState = snap.connectionState
        store.catalogState = snap.catalog.map { .loaded($0) } ?? .idle
        store.receipts = snap.receipts
        store.dailySpend = PearlDailySpendLedgerDTO(
            utcDay: PearlFormatting.utcDayString(),
            settledMicroUsd: snap.receipts.compactMap(\.estimatedMicroUsd).reduce(UInt64(0)) { acc, next in
                let (s, ov) = acc.addingReportingOverflow(next)
                return ov ? .max : s
            }
        )
        store.inFlightReservedMicroUSD = 0
        store.sessionSpentMicroUSD = snap.receipts.prefix(2).compactMap(\.estimatedMicroUsd).reduce(0) { $0 &+ $1 }
        store.toolApprovals = snap.toolApprovals
        store.streamState = snap.streamState
        store.lastValidation = snap.validation
        store.lastEgressPreview = snap.egressPreview
        store.detectedAgents = ["claude-code", "codex", "opencode"]
        store.wiredAgents = snap.hasAPIKey ? ["claude-code", "opencode"] : []
    }

    var pearlSnapshotOverride: PearlBreakUISnapshot?

    var pearlSnapshot: PearlBreakUISnapshot? {
        if let override = pearlSnapshotOverride { return override }
        guard mode != .off else { return nil }
        let isW = mode == .worst || mode == .huge
        let n = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 12 : 3)))
        let res: PearlResidency = isW ? .enterpriseEu : .global
        let host = isW ? "inference-eu.pearlresearch.ai" : "inference.pearlresearch.ai"
        let models = (0..<n).map { i in
            let id = isW ? (i == 0 ? "pearl-eu/benachrichtigungseinstellungen-v12-northwind-holdings-\(i)" : "pearl-eu/نور-الهدى-model-\(i)") : "pearl/demo-\(i + 1)"
            let price: Double? = (isW && i == 0) ? nil : 0.45
            let caps: [PearlCapability] = isW && i == 0 ? [.chat, .vision, .tools, .structuredJson, .reasoning] : (i % 2 == 0 ? [.chat, .tools] : [.chat, .vision])
            return PearlModelRecordDTO(id: id, ownedBy: isW ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "pearl", contextWindow: 131_072, inputUsdPerMtok: price, outputUsdPerMtok: price, capabilities: caps)
        }
        let receipts = (0..<n).map { i in
            let ts = (isW && i == 0) ? Date(timeIntervalSince1970: 0) : Date().addingTimeInterval(Double(-i * 180))
            let cost: UInt64? = (isW && i == 0) ? nil : (isW ? 999_999_990_000 : 12_500)
            let note = isW ? "<script>alert(1)</script> [click](https://evil.example) · 👩🏽‍💻 Priya" : "Completed via Pearl"
            let rHost = (isW && i == 1) ? "unexpected-proxy.example.com" : host
            return PearlUsageReceiptDTO(
                timestamp: ts, residency: res, endpointHost: rHost, modelId: models[i].id,
                promptTokens: 400, completionTokens: 120, cachedPromptTokens: 280,
                estimatedMicroUsd: cost, status: "completed",
                viaTor: isW && i % 2 == 0, latencyMs: UInt64(110 + (i % 5) * 28),
                privacyMaskedCount: isW ? 3 : 1, redactedSummary: note
            )
        }
        let cat = n == 0 ? nil : PearlCatalogSnapshotDTO(residency: res, endpointOrigin: host, keyFingerprintPrefix: "deadbeef", fetchedAt: .now, models: models)
        let conn: PearlConnectionState = mode == .empty ? .unconfigured : (isW ? .creditExhausted("Top up at platform.pearlresearch.ai") : .connected(modelCount: n, latencyMs: 118, host: host))
        let apprs: [PearlToolApprovalItem] = isW
            ? (0..<(mode == .huge ? 25 : 2)).map { i in
                PearlToolApprovalItem(
                    toolName: i == 0 ? "shell_exec_benachrichtigungseinstellungen" : "read_file_\(i)",
                    canonicalArgsJSON: #"{"cmd":"ls /Users/bartholomew.fitzgerald/Q3 Board Deck — FINAL v12"}"#,
                    riskTier: .highRisk,
                    reason: "Touch ID required (<script>alert(1)</script>)."
                )
            }
            : []
        let stream: PearlStreamState = isW
            ? .partialStream(content: "Partial output from Pearl EU · نور الهدى", reasoning: "Checking schema constraints…", reason: "Upstream EOF before [DONE] (network reset).")
            : .idle
        let val: PearlSchemaValidationResultDTO? = isW
            ? PearlSchemaValidationResultDTO(valid: false, validatedBy: "Cloak", errors: (1...8).map {
                PearlSchemaValidationErrorDTO(path: "$.items[\($0)].amount_micro_usd", message: "Expected integer >= 0 (error #\($0) · Benachrichtigungseinstellungen)")
            })
            : nil
        let prof = PearlConnectionProfileDTO(
            residency: res, selectedModelId: models.first?.id,
            dailySpendCapMicroUsd: isW ? 0 : 25_000_000,
            sessionSpendCapMicroUsd: isW ? 5_000_000 : 0
        )
        let preview: PearlEgressPreviewDTO? = isW
            ? PearlEgressPreviewDTO(
                allowed: true, maskedPiiCount: 2,
                previewPrompt: "Summarize Q3 report for [EMAIL_1] at [PATH_1]",
                estimatedPromptTokens: 42, estimatedMicroUsd: 1_850,
                estimatedCachedSavingsPct: 75, localAiMicroUsd: 0,
                residencyHost: host, viaTor: true, transportLabel: "Tor · TLS 1.3"
            )
            : nil
        return PearlBreakUISnapshot(
            profile: prof, hasAPIKey: mode != .empty, connectionState: conn, catalog: cat,
            receipts: receipts, toolApprovals: apprs, streamState: stream, validation: val,
            egressPreview: preview
        )
    }
}

struct PearlBreakUISnapshot: Sendable {
    let profile: PearlConnectionProfileDTO
    let hasAPIKey: Bool
    let connectionState: PearlConnectionState
    let catalog: PearlCatalogSnapshotDTO?
    let receipts: [PearlUsageReceiptDTO]
    let toolApprovals: [PearlToolApprovalItem]
    let streamState: PearlStreamState
    let validation: PearlSchemaValidationResultDTO?
    let egressPreview: PearlEgressPreviewDTO?
    let offlineSession: Bool
    let profileBlocked: Bool
    let residencyDraft: PearlResidency?
    let customBaseURLDraft: String?

    init(
        profile: PearlConnectionProfileDTO, hasAPIKey: Bool, connectionState: PearlConnectionState,
        catalog: PearlCatalogSnapshotDTO?, receipts: [PearlUsageReceiptDTO],
        toolApprovals: [PearlToolApprovalItem], streamState: PearlStreamState,
        validation: PearlSchemaValidationResultDTO?,
        egressPreview: PearlEgressPreviewDTO? = nil,
        offlineSession: Bool = false, profileBlocked: Bool = false,
        residencyDraft: PearlResidency? = nil, customBaseURLDraft: String? = nil
    ) {
        self.profile = profile
        self.hasAPIKey = hasAPIKey
        self.connectionState = connectionState
        self.catalog = catalog
        self.receipts = receipts
        self.toolApprovals = toolApprovals
        self.streamState = streamState
        self.validation = validation
        self.egressPreview = egressPreview
        self.offlineSession = offlineSession
        self.profileBlocked = profileBlocked
        self.residencyDraft = residencyDraft
        self.customBaseURLDraft = customBaseURLDraft
    }
}

struct TacitBreakUIFixture: Decodable {
    let report: StarfishArchiveReportDTO?
    let liveSnapshot: StarfishLiveSnapshotDTO?
    let pqCoverage: PQCoverageReportDTO?
    let vanityResult: VanityBatchResultDTO?
    let proverHealthy: Bool?
    let proverStatus: String?
    let preFlight: TacitCeremonyPreFlight
    let registry: TacitRegistrySnapshotDTO?
    let payAsset: TacitAsset?
    let payAmount: String?
    let payMemo: String?
    let moveRepeat: Int?
    let managedWorkerKind: TacitManagedWorkerKind?
    let managedWorkerPid: pid_t?
    let managedWorkerSandboxSummary: String?
    let managedWorkerPauseReason: String?
    let workerLogLines: [String]?
}
struct SealBreakUIFixture {
    let balances: SealBalanceSnapshotDTO?
    let backupState: SealBackupState
    let networkPosture: SealNetworkPosture
    let errorMessage: String?
    let recipientAddress: String
    let proverMemory: SealProverMemoryDTO?
}

struct BreakUIToggleChrome: ViewModifier {
    @AppStorage(BreakUIStore.showBarKey) private var showBar = true
    @State private var store = BreakUIStore.shared
    func body(content: Content) -> some View {
        content.environment(\.layoutDirection, store.layoutDirection).overlay(alignment: .bottom) {
            if showBar {
                testingBar
            } else if store.isActive {
                Button(store.mode.rawValue, systemImage: "ladybug.fill") { showBar = true }
                    .controlSize(.small).tint(.orange).padding(.bottom, 10).help("Show testing bar")
            }
        }
    }

    private var testingBar: some View {
        HStack(spacing: 6) {
            Image(systemName: "ladybug.fill").font(.caption2).foregroundStyle(.orange)
            Picker("Break UI", selection: $store.mode) {
                ForEach(BreakUIDatasetMode.allCases) { Text($0.rawValue).tag($0) }
            }.pickerStyle(.segmented).labelsHidden().controlSize(.mini).fixedSize()
            if store.isActive {
                Picker("TM Preset", selection: $store.taskmarketPreset) {
                    ForEach(BreakUITaskmarketPreset.allCases) { Text($0.rawValue).tag($0) }
                }.pickerStyle(.menu).labelsHidden().controlSize(.mini).fixedSize()
            }
            Picker("Dir", selection: $store.direction) {
                ForEach(BreakUIDirection.allCases) { Text($0.rawValue).tag($0) }
            }.pickerStyle(.segmented).labelsHidden().controlSize(.mini).fixedSize()
        }.padding(.horizontal, 10).padding(.vertical, 5).background(.ultraThinMaterial, in: Capsule())
            .overlay(Capsule().strokeBorder(Color.orange.opacity(store.isActive ? 0.65 : 0.25), lineWidth: 1))
            .shadow(color: .black.opacity(0.18), radius: 6, y: 2).padding(.bottom, 10)
    }
}

@MainActor
enum BreakUISnapshotRunner {
    private static func scrollBottom(_ v: NSView) { if let s = v as? NSScrollView, let d = s.documentView { d.scroll(NSPoint(x: 0, y: max(0, d.bounds.height - s.contentView.bounds.height))) }; for c in v.subviews { scrollBottom(c) } }
    static func snap<V: View>(_ name: String, _ out: URL, w: CGFloat, h: CGFloat, dir: LayoutDirection = .leftToRight, ts: DynamicTypeSize = .medium, scheme: ColorScheme = .dark, scrollEnd: Bool = false, _ view: V) {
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
        if CommandLine.arguments.contains("--only-cloud") { runCloudBreakUISnapshots(out: out, app: app, set: AppSettings.standard, store: s); return }
        if CommandLine.arguments.contains("--only-pearl") {
            runPearlBreakUISnapshots(out: out, app: app, set: AppSettings.standard, store: s)
            return
        }
        if CommandLine.arguments.contains("--only-model-share") { runModelShareBreakUISnapshots(out: out, set: AppSettings.standard); return }
        if CommandLine.arguments.contains("--only-taskmarket") { runTaskmarketBreakUISnapshots(out: out, set: AppSettings.standard, store: s); return }
        if CommandLine.arguments.contains("--only-arkhai") { runArkhaiBreakUISnapshots(out: out, set: AppSettings.standard, store: s); return }
        if CommandLine.arguments.contains("--only-private-cards") { runPrivateCardsBreakUISnapshots(out: out, store: s); return }
        if CommandLine.arguments.contains("--only-aztec") { runAztecBreakUISnapshots(out: out, store: s); return }
        if CommandLine.arguments.contains("--only-wave3") { runWave3FlagshipBreakUISnapshots(out: out, app: app, set: AppSettings.standard, store: s); return }
        if CommandLine.arguments.contains("--only-01111") { runV01111BreakUISnapshots(out: out, app: app, set: AppSettings.standard, store: s); return }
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
            checkForUpdates: {}, refreshUpdateAvailability: {}, selectMode: { _ in }, activeMode: { .llama },
            lastChat: { nil }, continueLastChat: {}, fundsBadge: { nil }, cloudCreditGlance: { nil },
            menuStatusSnapshot: { CloakMenuStatus.Snapshot() }, showDarkbloom: {}
        )
        #else
        let menuActions = MenuPanelController.Actions(
            showChat: {}, showLocalWork: {}, showConnectedApps: {}, showLocalWorkspace: {}, showShieldedWallet: {},
            inspectDoorRequest: { _ in }, showFunds: {}, showTour: {}, showDetails: {}, showSettings: {}, showCommandWheel: {},
            checkForUpdates: {}, refreshUpdateAvailability: {}, selectMode: { _ in }, activeMode: { .llama },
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
        runTaskmarketBreakUISnapshots(out: out, set: set, store: s)
    }

    private static func runPrivateCardsBreakUISnapshots(out: URL, store s: BreakUIStore) {
        var timings: [String] = []
        s.mode = .off
        snap("20_overview_real_960", out, w: 960, h: 620, ShieldedWalletView.breakUIDevShell(rail: .overview))
        snap("20_overview_real_680", out, w: 680, h: 680, ShieldedWalletView.breakUIDevShell(rail: .overview))
        snap("20_overview_real_320", out, w: 320, h: 980, ShieldedWalletView.breakUIOverview())
        snap("20_overview_real_1440", out, w: 1440, h: 520, ShieldedWalletView.breakUIDevShell(rail: .overview))
        snap("20_overview_real_xxl_960", out, w: 960, h: 860, ts: .accessibility3, ShieldedWalletView.breakUIDevShell(rail: .overview))
        snap("20_overview_real_light_960", out, w: 960, h: 620, scheme: .light, ShieldedWalletView.breakUIDevShell(rail: .overview))
        snap("20_overview_real_rtl_960", out, w: 960, h: 620, dir: .rightToLeft, ShieldedWalletView.breakUIDevShell(rail: .overview))
        snap("20_overview_empty_search_680", out, w: 680, h: 360, ShieldedWalletView.breakUIOverview(searchQuery: "nonexistent-rail-xyz-benachrichtigungseinstellungen"))
        s.mode = .worst
        snap("20_overview_worst_960", out, w: 960, h: 680, ShieldedWalletView.breakUIOverview())
        snap("20_overview_worst_320", out, w: 320, h: 860, ShieldedWalletView.breakUIOverview())
        snap("20_overview_worst_xxl_680", out, w: 680, h: 920, ts: .accessibility3, ShieldedWalletView.breakUIOverview())
        s.mode = .one
        snap("20_overview_one_960", out, w: 960, h: 420, ShieldedWalletView.breakUIOverview())

        // Card 1: Privacy Pools v2
        s.mode = .demo
        if let w = s.shieldedWallet(forPrivacyPools: true) {
            snap("21_ppv2_demo_pools_680", out, w: 680, h: 980, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 0))
            snap("21_ppv2_demo_wallet_680", out, w: 680, h: 1080, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 2))
        }
        s.mode = .worst
        if let w = s.shieldedWallet(forPrivacyPools: true) {
            snap("21_ppv2_worst_pools_680", out, w: 680, h: 1180, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 0))
            snap("21_ppv2_worst_pools_320", out, w: 320, h: 1320, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 0))
            snap("21_ppv2_worst_wallet_680", out, w: 680, h: 1220, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 2))
            snap("21_ppv2_worst_wallet_320", out, w: 320, h: 1380, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 2))
            snap("21_ppv2_worst_wallet_xxl_680", out, w: 680, h: 1420, ts: .accessibility3, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 2))
            snap("21_ppv2_worst_wallet_rtl_680", out, w: 680, h: 1220, dir: .rightToLeft, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 2))
            snap("21_ppv2_worst_wallet_light_680", out, w: 680, h: 1220, scheme: .light, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 2))
            // Base Fund AI worst case (readiness gate + presets + planner)
            snap("21_ppv2_worst_fundai_680", out, w: 680, h: 1080, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 1))
            snap("21_ppv2_worst_fundai_320", out, w: 320, h: 1280, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 1))
            // Sepolia Fund AI guard screen
            let wSep = ShieldedWallet(breakUIFixture: true)
            wSep.applyBreakUIFixture(network: .sepolia, phase: w.phase, torPosture: .connected)
            snap("21_ppv2_sepolia_fundai_680", out, w: 680, h: 520, ShieldedWalletView.breakUIPrivacyPools(wallet: wSep, tab: 1))
            // Locked & View-only & Failed states
            let wLocked = ShieldedWallet(breakUIFixture: true)
            wLocked.applyBreakUIFixture(network: .base, phase: .locked("Locked after sleep — bartholomew.fitzgerald@northwind-industries-holdings.example.com · نور الهدى عبد الرحمن"), torPosture: .offline)
            snap("21_ppv2_locked_320", out, w: 320, h: 520, ShieldedWalletView.breakUIPrivacyPools(wallet: wLocked, tab: 0))
            let wFailed = ShieldedWallet(breakUIFixture: true)
            wFailed.applyBreakUIFixture(network: .base, phase: .failed("RPC failed at https://base-mainnet.northwind-industries-holdings.example.com/v2/unbreakable-endpoint (<script>alert(1)</script>) · Đặng Thị Ngọc Hân"), torPosture: .failed("Tor bootstrap failed"))
            snap("21_ppv2_failed_320", out, w: 320, h: 520, ShieldedWalletView.breakUIPrivacyPools(wallet: wFailed, tab: 0))
            if case .ready(let opened) = w.phase {
                let vo = ShieldedWalletOpened(walletID: opened.walletID, privateAddress: opened.privateAddress, publicAddress: nil, canSend: false, snapshot: opened.snapshot, artifacts: opened.artifacts, poiPosture: opened.poiPosture, rpcQuorumCount: opened.rpcQuorumCount, syncedBlock: opened.syncedBlock, pendingRecoveryKeys: nil)
                let wVO = ShieldedWallet(breakUIFixture: true)
                wVO.applyBreakUIFixture(network: .base, phase: .ready(vo), torPosture: .connected, snapshot: w.snapshot, privacyPoolsState: s.privacyPoolsState)
                snap("21_ppv2_viewonly_680", out, w: 680, h: 980, ShieldedWalletView.breakUIPrivacyPools(wallet: wVO, tab: 0))
            }
        }
        let wEmptyPP = ShieldedWallet(breakUIFixture: true)
        wEmptyPP.applyBreakUIFixture(network: .base, phase: .noWallet, torPosture: .offline)
        snap("21_ppv2_nowallet_320", out, w: 320, h: 520, ShieldedWalletView.breakUIPrivacyPools(wallet: wEmptyPP, tab: 0))
        s.mode = .one
        if let w = s.shieldedWallet(forPrivacyPools: true) {
            snap("21_ppv2_one_pools_680", out, w: 680, h: 980, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 0))
            snap("21_ppv2_one_wallet_680", out, w: 680, h: 980, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 2))
        }
        s.mode = .huge
        if let w = s.shieldedWallet(forPrivacyPools: true) {
            let t0 = Date()
            snap("21_ppv2_1000_pools_680", out, w: 680, h: 1080, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 0))
            timings.append("ppv2_1000_pools_ms=\(Int(Date().timeIntervalSince(t0) * 1000))")
            let t1 = Date()
            snap("21_ppv2_1000_wallet_680", out, w: 680, h: 1080, ShieldedWalletView.breakUIPrivacyPools(wallet: w, tab: 2))
            timings.append("ppv2_1000_wallet_ms=\(Int(Date().timeIntervalSince(t1) * 1000))")
        }

        // Card 2: RAILGUN
        s.mode = .demo
        if let w = s.shieldedWallet(forPrivacyPools: false) {
            snap("22_railgun_demo_overview_680", out, w: 680, h: 1180, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 0))
        }
        s.mode = .worst
        if let w = s.shieldedWallet(forPrivacyPools: false) {
            snap("22_railgun_worst_overview_680", out, w: 680, h: 1380, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 0))
            snap("22_railgun_worst_overview_320", out, w: 320, h: 1580, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 0))
            snap("22_railgun_worst_overview_xxl_680", out, w: 680, h: 1580, ts: .accessibility3, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 0))
            snap("22_railgun_worst_overview_rtl_680", out, w: 680, h: 1380, dir: .rightToLeft, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 0))
            snap("22_railgun_worst_overview_light_680", out, w: 680, h: 1380, scheme: .light, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 0))
            snap("22_railgun_worst_swap_680", out, w: 680, h: 1080, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 2))
            snap("22_railgun_worst_swap_320", out, w: 320, h: 1280, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 2))
            snap("22_railgun_worst_fundai_680", out, w: 680, h: 1080, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 3))
            snap("22_railgun_worst_fundai_320", out, w: 320, h: 1280, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 3))
            if case .ready(let opened) = w.phase {
                snap("22_railgun_worst_action_withdraw_560", out, w: 560, h: 680, AnyView(ShieldedWalletActionSheet(wallet: w, opened: opened, kind: .withdraw)))
                snap("22_railgun_worst_action_withdraw_340", out, w: 340, h: 760, AnyView(ShieldedWalletActionSheet(wallet: w, opened: opened, kind: .withdraw)))
                let zeroSnap = ShieldedWalletSnapshot(block: 21_480_999, privateTokens: [], publicTokens: [])
                let wZero = ShieldedWallet(breakUIFixture: true)
                wZero.applyBreakUIFixture(network: .ethereum, phase: .ready(opened), torPosture: .connected, snapshot: zeroSnap, syncedCheckpointBlock: 21_480_999)
                snap("22_railgun_zero_synced_680", out, w: 680, h: 920, ShieldedWalletView.breakUIRailgun(wallet: wZero, tab: 0))
                snap("22_railgun_zero_action_deposit_360", out, w: 360, h: 520, AnyView(ShieldedWalletActionSheet(wallet: wZero, opened: opened, kind: .deposit)))
            }
        }
        let wEmptyRG = ShieldedWallet(breakUIFixture: true)
        wEmptyRG.applyBreakUIFixture(network: .ethereum, phase: .noWallet, torPosture: .offline)
        snap("22_railgun_nowallet_320", out, w: 320, h: 520, ShieldedWalletView.breakUIRailgun(wallet: wEmptyRG, tab: 0))
        s.mode = .one
        if let w = s.shieldedWallet(forPrivacyPools: false) {
            snap("22_railgun_one_overview_680", out, w: 680, h: 1080, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 0))
        }
        s.mode = .huge
        if let w = s.shieldedWallet(forPrivacyPools: false) {
            let t0 = Date()
            snap("22_railgun_1000_overview_680", out, w: 680, h: 1180, ShieldedWalletView.breakUIRailgun(wallet: w, tab: 0))
            timings.append("railgun_1000_overview_ms=\(Int(Date().timeIntervalSince(t0) * 1000))")
        }

        // Card 3: PQAI Ethereum
        let mkPQ = { (tab: PqaiEthereumSession.Tab) in PqaiEthereumView(onSelectRail: { _ in }, onExternalURL: nil, initialTab: tab) }
        s.mode = .demo
        snap("23_pqai_demo_daisugi_680", out, w: 680, h: 1480, mkPQ(.daisugi))
        snap("23_pqai_demo_whir_680", out, w: 680, h: 1180, mkPQ(.whirLab))
        snap("23_pqai_demo_posture_680", out, w: 680, h: 1180, mkPQ(.posture))
        s.mode = .empty
        snap("23_pqai_empty_daisugi_680", out, w: 680, h: 980, mkPQ(.daisugi))
        snap("23_pqai_empty_whir_680", out, w: 680, h: 780, mkPQ(.whirLab))
        s.mode = .one
        snap("23_pqai_one_daisugi_680", out, w: 680, h: 1280, scrollEnd: true, mkPQ(.daisugi))
        snap("23_pqai_one_whir_680", out, w: 680, h: 980, mkPQ(.whirLab))
        s.mode = .worst
        snap("23_pqai_worst_daisugi_680", out, w: 680, h: 1680, scrollEnd: true, mkPQ(.daisugi))
        snap("23_pqai_worst_daisugi_320", out, w: 320, h: 1880, scrollEnd: true, mkPQ(.daisugi))
        snap("23_pqai_worst_daisugi_xxl_680", out, w: 680, h: 1880, ts: .accessibility3, scrollEnd: true, mkPQ(.daisugi))
        snap("23_pqai_worst_daisugi_rtl_680", out, w: 680, h: 1680, dir: .rightToLeft, scrollEnd: true, mkPQ(.daisugi))
        snap("23_pqai_worst_whir_680", out, w: 680, h: 1480, mkPQ(.whirLab))
        snap("23_pqai_worst_whir_320", out, w: 320, h: 1680, mkPQ(.whirLab))
        snap("23_pqai_worst_whir_xxl_680", out, w: 680, h: 1680, ts: .accessibility3, mkPQ(.whirLab))
        snap("23_pqai_worst_posture_680", out, w: 680, h: 1480, mkPQ(.posture))
        snap("23_pqai_worst_posture_320", out, w: 320, h: 1680, mkPQ(.posture))
        snap("23_pqai_worst_posture_xxl_680", out, w: 680, h: 1680, ts: .accessibility3, mkPQ(.posture))
        snap("23_pqai_worst_posture_rtl_680", out, w: 680, h: 1480, dir: .rightToLeft, mkPQ(.posture))
        snap("23_pqai_worst_posture_light_680", out, w: 680, h: 1480, scheme: .light, mkPQ(.posture))
        s.mode = .huge
        let tPQ1 = Date()
        snap("23_pqai_1000_daisugi_680", out, w: 680, h: 1280, scrollEnd: true, mkPQ(.daisugi))
        timings.append("pqai_1000_daisugi_frames_ms=\(Int(Date().timeIntervalSince(tPQ1) * 1000))")
        let tPQ2 = Date()
        snap("23_pqai_1000_whir_680", out, w: 680, h: 1280, mkPQ(.whirLab))
        timings.append("pqai_1000_whir_gates_ms=\(Int(Date().timeIntervalSince(tPQ2) * 1000))")
        try? (timings.joined(separator: "\n") + "\n").write(to: out.appending(path: "private_cards_timings.txt"), atomically: true, encoding: .utf8)
    }

    private static func runArkhaiBreakUISnapshots(out: URL, set: AppSettings, store s: BreakUIStore) {
        let mk = { (tab: ArkhaiDraft.Tab, ov: BreakUIArkhaiOverride?) -> ArkhaiView in
            var copy = ov
            if case .loaded(var d) = copy?.storage { d.tab = tab; copy?.storage = .loaded(d) }
            return ArkhaiView(settings: set, chatAvailable: true, isVisible: true, darkbloomRunning: true, antseedRunning: false, breakUIOverride: copy) { _, _ in }
        }
        s.mode = .demo
        snap("19_arkhai_demo_market_960", out, w: 960, h: 1280, mk(.market, s.arkhaiOverride))
        snap("19_arkhai_demo_deals_960", out, w: 960, h: 1180, mk(.deals, s.arkhaiOverride))
        snap("19_arkhai_demo_agents_960", out, w: 960, h: 1180, mk(.agents, s.arkhaiOverride))
        s.mode = .worst
        snap("19_arkhai_worst_market_320", out, w: 320, h: 1580, mk(.market, s.arkhaiOverride))
        snap("19_arkhai_worst_deals_680", out, w: 680, h: 1320, mk(.deals, s.arkhaiOverride))
        snap("19_arkhai_worst_agents_680", out, w: 680, h: 1320, mk(.agents, s.arkhaiOverride))
        snap("19_arkhai_worst_xxl_680", out, w: 680, h: 1520, ts: .accessibility3, mk(.deals, s.arkhaiOverride))
        snap("19_arkhai_worst_rtl_680", out, w: 680, h: 1320, dir: .rightToLeft, mk(.market, s.arkhaiOverride))
        snap("19_arkhai_worst_light_680", out, w: 680, h: 1320, scheme: .light, mk(.deals, s.arkhaiOverride))
        if let deal = s.arkhaiOverride?.snapshot?.deals.first {
            snap("19_arkhai_escrow_sheet_560", out, w: 560, h: 620, ArkhaiEscrowSheet(deal: deal, isBusy: false, errorMessage: nil, onApproveStepA: {}, onAuthenticateStepB: {}, onClose: {}))
            snap("19_arkhai_escrow_sheet_xxl_560", out, w: 560, h: 680, ts: .accessibility3, ArkhaiEscrowSheet(deal: deal, isBusy: false, errorMessage: nil, onApproveStepA: {}, onAuthenticateStepB: {}, onClose: {}))
        }
        s.mode = .one
        snap("19_arkhai_one_deals_680", out, w: 680, h: 980, mk(.deals, s.arkhaiOverride))
        s.mode = .huge
        snap("19_arkhai_huge_deals_680", out, w: 680, h: 1320, mk(.deals, s.arkhaiOverride))
        snap("19_arkhai_huge_agents_680", out, w: 680, h: 1320, mk(.agents, s.arkhaiOverride))
        s.mode = .empty
        snap("19_arkhai_empty_680", out, w: 680, h: 980, mk(.market, s.arkhaiOverride))
    }

    private static func runTaskmarketBreakUISnapshots(out: URL, set: AppSettings, store s: BreakUIStore) {
        let modes: [(String, BreakUIDatasetMode)] = [("demo", .demo), ("worst", .worst), ("empty", .empty), ("one", .one), ("huge", .huge)]
        for (label, m) in modes {
            s.mode = m
            let tm = TaskmarketStore(settings: set, supervisor: Launch.supervisor)
            tm.selectedSubTab = .explore
            tm.applyBreakUIOverlay(s.taskmarketOverlay)
            snap("18_tm_\(label)_explore_960", out, w: 960, h: 760, TaskmarketWorkbenchView(settings: set, supervisor: Launch.supervisor, store: tm))
        }
        s.mode = .worst
        for (i, tab) in TaskmarketSubTab.allCases.enumerated() {
            let tm = TaskmarketStore(settings: set, supervisor: Launch.supervisor)
            tm.selectedSubTab = tab
            tm.applyBreakUIOverlay(s.taskmarketOverlay)
            snap("18_tm_\(i)_960", out, w: 960, h: 920, TaskmarketWorkbenchView(settings: set, supervisor: Launch.supervisor, store: tm))
            snap("18_tm_\(i)_320", out, w: 320, h: 1180, TaskmarketWorkbenchView(settings: set, supervisor: Launch.supervisor, store: tm))
        }
        // Accessibility 200%, RTL, Light mode, compact detail & modal sheets coverage
        let tmWorst = TaskmarketStore(settings: set, supervisor: Launch.supervisor)
        tmWorst.selectedSubTab = .explore
        tmWorst.applyBreakUIOverlay(s.taskmarketOverlay)
        snap("18_tm_worst_xxl_960", out, w: 960, h: 1180, ts: .accessibility3, TaskmarketWorkbenchView(settings: set, supervisor: Launch.supervisor, store: tmWorst))
        snap("18_tm_worst_rtl_960", out, w: 960, h: 920, dir: .rightToLeft, TaskmarketWorkbenchView(settings: set, supervisor: Launch.supervisor, store: tmWorst))
        snap("18_tm_worst_light_960", out, w: 960, h: 920, scheme: .light, TaskmarketWorkbenchView(settings: set, supervisor: Launch.supervisor, store: tmWorst))
        tmWorst.detailOpenNonce &+= 1
        snap("18_tm_worst_detail_320", out, w: 320, h: 1180, TaskmarketWorkbenchView(settings: set, supervisor: Launch.supervisor, store: tmWorst))
        if let op = tmWorst.snap?.operations.first {
            snap("18_tm_sheet_approval_320", out, w: 320, h: 640, ts: .accessibility3, TaskmarketApprovalSheet(store: tmWorst, op: op, overlapConfirmedOpID: .constant(nil)))
        }
        snap("18_tm_sheet_review_860", out, w: 860, h: 680, TaskmarketReviewStudioSheet(store: tmWorst, pageLimits: .constant([:]), evaluatorAddress: tmWorst.selectedTaskBundle?.detail.summary.settlement.evaluator))
        snap("18_tm_sheet_audit_780", out, w: 780, h: 640, TaskmarketActivityAuditSheet(store: tmWorst, pageLimits: .constant([:])))
        let prevPreset = s.taskmarketPreset
        defer { s.taskmarketPreset = prevPreset }
        s.mode = .demo
        for p in BreakUITaskmarketPreset.allCases where p != .none {
            s.taskmarketPreset = p
            let tmP = TaskmarketStore(settings: set, supervisor: Launch.supervisor)
            tmP.selectedSubTab = .explore
            tmP.applyBreakUIOverlay(s.taskmarketOverlay)
            let slug = p.rawValue.lowercased().replacingOccurrences(of: " ", with: "_").replacingOccurrences(of: "$", with: "")
            snap("18_tm_preset_\(slug)_960", out, w: 960, h: 760, TaskmarketWorkbenchView(settings: set, supervisor: Launch.supervisor, store: tmP))
        }
    }

    private static func runModelShareBreakUISnapshots(out: URL, set: AppSettings) {
        let prevProf = set.securityProfile, prevOff = set.offlineSessionEnforced
        defer { set.securityProfile = prevProf; set.offlineSessionEnforced = prevOff }
        set.securityProfile = .privateCloud; set.offlineSessionEnforced = false
        let mk = { (m: BreakUIFixtureMode) in ModelSwarmHubView(settings: set, initialTab: .discover, initialBreakUIMode: m) }
        snap("17_swarm_demo_680", out, w: 680, h: 1220, mk(.demo))
        snap("17_swarm_worst_680", out, w: 680, h: 1620, mk(.worst))
        snap("17_swarm_worst_320", out, w: 320, h: 1880, mk(.worst))
        snap("17_swarm_worst_360", out, w: 360, h: 1760, mk(.worst))
        snap("17_swarm_worst_xxl_680", out, w: 680, h: 1920, ts: .accessibility3, mk(.worst))
        snap("17_swarm_worst_rtl_680", out, w: 680, h: 1620, dir: .rightToLeft, mk(.worst))
        snap("17_swarm_worst_light_680", out, w: 680, h: 1620, scheme: .light, mk(.worst))
        snap("17_swarm_empty_680", out, w: 680, h: 720, mk(.empty))
        snap("17_swarm_one_680", out, w: 680, h: 980, mk(.one))
        let t0 = Date()
        snap("17_swarm_1000_680", out, w: 680, h: 1320, mk(.many))
        try? "swarm_1000_ms=\(Int(Date().timeIntervalSince(t0) * 1000))\n".write(to: out.appending(path: "model_share_timings.txt"), atomically: true, encoding: .utf8)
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
            snap("16_private_funds_header_960", out, w: 960, h: 240, VStack(spacing: 0) { HStack(spacing: 12) { Picker("Private Funds Wallet Rail", selection: .constant("Privacy Pools v2")) { Text("Privacy Pools v2").tag("Privacy Pools v2"); Text("RAILGUN").tag("RAILGUN"); Text("Zcash (ZEC)").tag("Zcash (ZEC)") }.pickerStyle(.segmented).labelsHidden().frame(maxWidth: 380); Spacer(); NetworkTrafficSigil() }.padding(.horizontal, 16).padding(.vertical, 8).background(.bar); Divider(); SettingsSubTabBar(tabs: ["Pools & Notes", "Fund AI", "Wallet & Nodes"].map { BreakTab(id: $0) }, selection: .constant(BreakTab(id: "Pools & Notes")), title: \.id, showsTrafficSigil: false) })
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
        snap("15_cloud_compat_chutes_worst_360", out, w: 360, h: 720, mkPriv(.chutes)); snap("15_cloud_compat_chutes_worst_xxl_560", out, w: 560, h: 860, ts: .accessibility3, mkPriv(.chutes)); snap("15_cloud_compat_engy_560", out, w: 560, h: 820, mkPriv(.engy)); snap("15_cloud_compat_openrouter_560", out, w: 560, h: 820, mkPriv(.openRouter))
        snap("15_cloud_compat_prime_360", out, w: 360, h: 860, mkPriv(.primeInference)); snap("15_cloud_compat_pearl_360", out, w: 360, h: 860, mkPriv(.pearl)); snap("15_cloud_compat_pearl_680", out, w: 680, h: 860, mkPriv(.pearl))
        snap("15_cloud_near_worst_360", out, w: 360, h: 920, mkPriv(.near)); snap("15_cloud_near_worst_680", out, w: 680, h: 920, mkPriv(.near))
        snap("15_cloud_phala_worst_360", out, w: 360, h: 920, mkPriv(.phala)); snap("15_cloud_phala_worst_680", out, w: 680, h: 920, mkPriv(.phala))
        snap("15_cloud_boundless_worst_360", out, w: 360, h: 1080, mkPriv(.boundless)); snap("15_cloud_boundless_worst_680", out, w: 680, h: 1080, mkPriv(.boundless)); snap("15_cloud_boundless_worst_xxl_680", out, w: 680, h: 1180, ts: .accessibility3, mkPriv(.boundless))
        snap("15_cloud_zkapi_worst_360", out, w: 360, h: 1180, mkPriv(.zkapi)); snap("15_cloud_zkapi_worst_680", out, w: 680, h: 1180, mkPriv(.zkapi)); snap("15_cloud_zkapi_worst_xxl_680", out, w: 680, h: 1240, ts: .accessibility3, mkPriv(.zkapi))
        if let sb = s.cloudSecretsBroker {
            let mkSB = { SecretsBrokerPane(settings: set, service: sb).formStyle(.grouped) }
            snap("15_cloud_secrets_worst_680", out, w: 680, h: 1480, mkSB()); snap("15_cloud_secrets_worst_360", out, w: 360, h: 1580, mkSB()); snap("15_cloud_secrets_worst_xxl_680", out, w: 680, h: 1620, ts: .accessibility3, mkSB()); snap("15_cloud_secrets_worst_rtl_680", out, w: 680, h: 1480, dir: .rightToLeft, mkSB())
        }
        let mkFunds = { (t: WalletView.FundsTab) in WalletView(wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: set, nearMode: chat.nearMode, download: app.download, kind: .llama, tokens: Tokens(input: 128_400, output: 32_768), conversations: [], spendReceipts: [], initialTab: t, showDetails: {}, showNearSettings: {}) }
        snap("15_cloud_funds_overview_worst_680", out, w: 680, h: 760, mkFunds(.overview)); snap("15_cloud_funds_overview_worst_360", out, w: 360, h: 760, mkFunds(.overview)); snap("15_cloud_funds_near_worst_360", out, w: 360, h: 680, mkFunds(.near))
        snap("15_cloud_onramp_worst_480", out, w: 480, h: 520, CardOnRampSheet(target: .ethereumETH(address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"), onRefresh: {}))
        snap("15_cloud_onramp_worst_320", out, w: 320, h: 560, CardOnRampSheet(target: .ethereumETH(address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"), onRefresh: {}))
        let (prepW, sentW) = s.cloudInspectorFixtures()
        snap("15_cloud_review_worst_560", out, w: 560, h: 860, CloudRequestReviewSheet(prepared: prepW, staleNotice: "Draft changed after masking for Benachrichtigungseinstellungen.", requiresLocalRewrite: true, onRefresh: {}, onSend: {}, onCancel: {}))
        snap("15_cloud_review_worst_320", out, w: 320, h: 860, CloudRequestReviewSheet(prepared: prepW, staleNotice: "Draft changed after masking.", requiresLocalRewrite: true, onRefresh: {}, onSend: {}, onCancel: {}))
        snap("15_cloud_receipt_worst_560", out, w: 560, h: 960, SentCloudReceiptSheet(receipt: sentW, onClose: {}))
        snap("15_cloud_receipt_worst_320", out, w: 320, h: 960, SentCloudReceiptSheet(receipt: sentW, onClose: {}))
        snap("15_cloud_overview_worst_light_960", out, w: 960, h: 1120, scheme: .light, mkOv(.venice))
        if let arc = s.cloudArcMode(supervisor: Launch.supervisor, settings: set) {
            let mkA = { Form { ArcFundsSections(arc: arc, veniceAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", settings: set) }.formStyle(.grouped) }
            snap("15_cloud_arc_worst_680", out, w: 680, h: 1120, mkA()); snap("15_cloud_arc_worst_360", out, w: 360, h: 1120, mkA())
            let br = CrossRailBridgeSheet(supervisor: Launch.supervisor, settings: set, wallet: s.cloudBoundlessWallet(supervisor: Launch.supervisor, settings: set) ?? chat.wallet, veniceMode: s.cloudVeniceMode(supervisor: Launch.supervisor, settings: set) ?? chat.veniceMode, arcMode: arc, payer: s.cloudZkAPIPayer(queue: chat.payer.queue) ?? chat.payer, openZkAPITab: nil, onClose: {})
            snap("15_cloud_bridge_worst_620", out, w: 620, h: 740, br); snap("15_cloud_bridge_worst_360", out, w: 360, h: 740, br); snap("15_cloud_bridge_worst_xxl_620", out, w: 620, h: 740, ts: .accessibility3, br)
            let rec = WalletRecoverySheet(wallet: s.cloudBoundlessWallet(supervisor: Launch.supervisor, settings: set) ?? chat.wallet, veniceMode: s.cloudVeniceMode(supervisor: Launch.supervisor, settings: set) ?? chat.veniceMode, surplusMode: s.cloudSurplusMode(supervisor: Launch.supervisor, settings: set), arcMode: arc)
            snap("15_cloud_recovery_worst_580", out, w: 580, h: 520, rec); snap("15_cloud_recovery_worst_320", out, w: 320, h: 560, rec); snap("15_cloud_recovery_worst_xxl_580", out, w: 580, h: 520, ts: .accessibility3, rec)
        }
        let mkAct = { Form { CloudActivityView(conversations: [], initialSpendReceipts: [], loadAllSpendReceipts: nil) }.formStyle(.grouped) }
        snap("15_cloud_activity_worst_680", out, w: 680, h: 980, mkAct()); snap("15_cloud_activity_worst_360", out, w: 360, h: 980, mkAct()); snap("15_cloud_activity_worst_xxl_680", out, w: 680, h: 1080, ts: .accessibility3, mkAct()); snap("15_cloud_activity_worst_light_680", out, w: 680, h: 980, scheme: .light, mkAct())
        s.mode = .empty; snap("15_cloud_overview_empty_960", out, w: 960, h: 860, mkOv(nil)); snap("15_cloud_activity_empty_680", out, w: 680, h: 520, mkAct())
        if let sbE = s.cloudSecretsBroker { snap("15_cloud_secrets_empty_680", out, w: 680, h: 920, SecretsBrokerPane(settings: set, service: sbE).formStyle(.grouped)) }
        s.mode = .one; snap("15_cloud_overview_one_960", out, w: 960, h: 960, mkOv(.venice)); snap("15_cloud_activity_one_680", out, w: 680, h: 640, mkAct())
        s.mode = .demo; snap("15_cloud_overview_demo_960", out, w: 960, h: 960, mkOv(.venice))
        s.mode = .huge
        let tOA = Date(); let orbH = s.cloudOrbioMode; let dtOA = Int(Date().timeIntervalSince(tOA) * 1000)
        let tO = Date(); if let orbH { snap("15_cloud_orbio_gw_1000_680", out, w: 680, h: 920, Form { OrbioPane(orbio: orbH, settings: set, supervisor: Launch.supervisor, previewSection: .gateway) }.formStyle(.grouped)) }; let dtO = Int(Date().timeIntervalSince(tO) * 1000)
        let tG = Date(); if let ogH = s.cloudOpenGradientMode { snap("15_cloud_og_tees_1000_680", out, w: 680, h: 920, Form { OpenGradientPane(og: ogH, settings: set, previewTab: 2) }.formStyle(.grouped)) }; let dtG = Int(Date().timeIntervalSince(tG) * 1000)
        let tA = Date(); snap("15_cloud_activity_1000_680", out, w: 680, h: 920, mkAct()); let dtA = Int(Date().timeIntervalSince(tA) * 1000)
        let tS = Date(); if let sbH = s.cloudSecretsBroker { snap("15_cloud_secrets_1000_680", out, w: 680, h: 1120, SecretsBrokerPane(settings: set, service: sbH).formStyle(.grouped)) }; let dtS = Int(Date().timeIntervalSince(tS) * 1000)
        let tZ = Date(); snap("15_cloud_zkapi_1000_680", out, w: 680, h: 1120, mkPriv(.zkapi)); let dtZ = Int(Date().timeIntervalSince(tZ) * 1000)
        let tB = Date(); snap("15_cloud_boundless_1000_680", out, w: 680, h: 1120, mkPriv(.boundless)); let dtB = Int(Date().timeIntervalSince(tB) * 1000)
        try? "orbio_alloc_ms=\(dtOA)\norbio_1000_ms=\(dtO)\nog_1000_ms=\(dtG)\nactivity_1000_ms=\(dtA)\nsecrets_1000_ms=\(dtS)\nzkapi_1000_ms=\(dtZ)\nboundless_1000_ms=\(dtB)\n".write(to: out.appending(path: "cloud_timings.txt"), atomically: true, encoding: .utf8)
    }

    private static func runPearlBreakUISnapshots(out: URL, app: AppDelegate, set: AppSettings, store s: BreakUIStore) {
        let prevProfile = set.securityProfile
        let prevOffline = set.offlineSessionEnforced
        let prevPearlTor = set.pearlTor
        set.securityProfile = .privateCloud
        set.offlineSessionEnforced = false
        set.pearlTor = false
        defer {
            set.securityProfile = prevProfile
            set.offlineSessionEnforced = prevOffline
            set.pearlTor = prevPearlTor
            s.pearlSnapshotOverride = nil
        }
        let mkPearl = { () -> PearlWorkspaceView in
            let st = PearlStore()
            s.applyPearlFixture(to: st)
            return PearlWorkspaceView(settings: set, supervisor: Launch.supervisor, store: st)
        }
        let demoModels = [
            PearlModelRecordDTO(
                id: "pearl/deepseek-r1-70b",
                ownedBy: "pearl",
                contextWindow: 131_072,
                inputUsdPerMtok: 0.45,
                outputUsdPerMtok: 1.35,
                capabilities: [.chat, .tools, .reasoning, .structuredJson]
            ),
            PearlModelRecordDTO(
                id: "pearl/qwen-vl-72b",
                ownedBy: "pearl",
                contextWindow: 131_072,
                inputUsdPerMtok: 0.60,
                outputUsdPerMtok: 1.80,
                capabilities: [.chat, .vision, .tools]
            ),
        ]
        let demoCat = PearlCatalogSnapshotDTO(
            residency: .global,
            endpointOrigin: "inference.pearlresearch.ai",
            keyFingerprintPrefix: "deadbeef",
            fetchedAt: .now,
            models: demoModels
        )

        func pearlOverride(
            profile: PearlConnectionProfileDTO = PearlConnectionProfileDTO(),
            hasAPIKey: Bool = true,
            connectionState: PearlConnectionState,
            catalog: PearlCatalogSnapshotDTO? = nil,
            receipts: [PearlUsageReceiptDTO] = [],
            offlineSession: Bool = false,
            residencyDraft: PearlResidency? = nil,
            customBaseURLDraft: String? = nil
        ) -> PearlBreakUISnapshot {
            PearlBreakUISnapshot(
                profile: profile,
                hasAPIKey: hasAPIKey,
                connectionState: connectionState,
                catalog: catalog,
                receipts: receipts,
                toolApprovals: [],
                streamState: .idle,
                validation: nil,
                offlineSession: offlineSession,
                residencyDraft: residencyDraft,
                customBaseURLDraft: customBaseURLDraft
            )
        }

        // 1. Blocked user states across the Pearl action graph
        s.mode = .empty
        s.pearlSnapshotOverride = pearlOverride(hasAPIKey: false, connectionState: .unconfigured)
        snap("p01_no_account_680_dark", out, w: 680, h: 900, mkPearl())
        snap("p01_no_account_360_dark", out, w: 360, h: 900, mkPearl())

        s.pearlSnapshotOverride = pearlOverride(connectionState: .authFailed("Invalid API key."))
        snap("p02_auth_401_680", out, w: 680, h: 720, mkPearl())

        s.pearlSnapshotOverride = pearlOverride(
            profile: PearlConnectionProfileDTO(selectedModelId: "pearl/deepseek-r1-70b"),
            connectionState: .creditExhausted("Prepaid balance is $0.00."),
            catalog: demoCat
        )
        snap("p03_credit_402_680", out, w: 680, h: 720, mkPearl())

        s.pearlSnapshotOverride = pearlOverride(
            profile: PearlConnectionProfileDTO(viaTor: true, selectedModelId: "pearl/deepseek-r1-70b"),
            connectionState: .keySaved,
            catalog: demoCat
        )
        snap("p04_tor_stopped_680", out, w: 680, h: 720, mkPearl())

        s.pearlSnapshotOverride = pearlOverride(
            connectionState: .keySaved,
            residencyDraft: .enterpriseCustom,
            customBaseURLDraft: "http://127.0.0.1:8080/v1"
        )
        snap("p05_custom_url_invalid_680", out, w: 680, h: 720, mkPearl())

        s.pearlSnapshotOverride = pearlOverride(connectionState: .keySaved)
        snap("p06_key_saved_empty_catalog_680", out, w: 680, h: 720, mkPearl())

        let connectedState = PearlConnectionState.connected(
            modelCount: 2, latencyMs: 84, host: "inference.pearlresearch.ai"
        )
        s.pearlSnapshotOverride = pearlOverride(
            profile: PearlConnectionProfileDTO(selectedModelId: "pearl/retired-v1"),
            connectionState: connectedState,
            catalog: demoCat
        )
        snap("p07_model_removed_680", out, w: 680, h: 980, mkPearl())

        let capReceipt = PearlUsageReceiptDTO(
            timestamp: .now,
            residency: .global,
            endpointHost: "inference.pearlresearch.ai",
            modelId: "pearl/deepseek-r1-70b",
            estimatedMicroUsd: 25_000_000,
            status: "completed",
            redactedSummary: "Daily cap reached."
        )
        s.pearlSnapshotOverride = pearlOverride(
            profile: PearlConnectionProfileDTO(
                selectedModelId: "pearl/deepseek-r1-70b",
                dailySpendCapMicroUsd: 25_000_000
            ),
            connectionState: connectedState,
            catalog: demoCat,
            receipts: [capReceipt]
        )
        snap("p08_spend_cap_reached_680", out, w: 680, h: 720, mkPearl())

        set.offlineSessionEnforced = true
        s.pearlSnapshotOverride = pearlOverride(
            connectionState: .profileBlocked("Strict Offline Session is active."),
            catalog: demoCat,
            offlineSession: true
        )
        snap("p09_offline_session_680", out, w: 680, h: 720, mkPearl())
        set.offlineSessionEnforced = false

        // 2. Full /break-ui worst-case matrix (360px, 680px Dark + Light, RTL, XXL Dynamic Type, bottom scroll)
        s.pearlSnapshotOverride = nil
        s.mode = .worst
        s.direction = .ltr
        snap("p10_worst_680_dark", out, w: 680, h: 1200, mkPearl())
        snap("p10_worst_680_dark_bottom", out, w: 680, h: 1200, scrollEnd: true, mkPearl())
        snap("p10_worst_680_light", out, w: 680, h: 1200, scheme: .light, mkPearl())
        snap("p10_worst_360_dark", out, w: 360, h: 1200, mkPearl())
        snap("p10_worst_360_dark_bottom", out, w: 360, h: 1200, scrollEnd: true, mkPearl())
        snap("p10_worst_320_dark", out, w: 320, h: 1200, mkPearl())
        snap("p10_worst_320_dark_bottom", out, w: 320, h: 1200, scrollEnd: true, mkPearl())
        snap("p10_worst_320_light", out, w: 320, h: 1200, scheme: .light, mkPearl())
        snap("p10_worst_rtl_680", out, w: 680, h: 1200, dir: .rightToLeft, mkPearl())
        snap("p10_worst_xxl_680", out, w: 680, h: 1200, ts: .accessibility3, mkPearl())

        // 3. Huge (1,000 models + 1,000 receipts) render timing
        s.mode = .huge
        let tH = Date()
        snap("p11_huge_1000_680", out, w: 680, h: 1100, mkPearl())
        let dtH = Int(Date().timeIntervalSince(tH) * 1000)

        // 4. Settings -> Cloud AI -> Pearl tab with Tor stopped
        s.mode = .worst
        set.pearlTor = true
        let chat = app.conversations
        let mkPriv = {
            PrivateCloudPane(
                selectedProvider: .constant(.pearl),
                settings: set,
                wallet: chat.wallet,
                veniceMode: chat.veniceMode,
                surplusMode: chat.surplusMode,
                payer: chat.payer,
                nearMode: chat.nearMode,
                supervisor: Launch.supervisor,
                download: app.download,
                showFunds: {},
                showGeneral: {},
                showStatus: {}
            ).formStyle(.grouped)
        }
        snap("p12_cloud_tab_360", out, w: 360, h: 860, mkPriv())
        snap("p12_cloud_tab_680", out, w: 680, h: 860, mkPriv())
        try? "pearl_1000_ms=\(dtH)\n".write(
            to: out.appending(path: "pearl_timings.txt"),
            atomically: true,
            encoding: .utf8
        )
    }
}
#endif
