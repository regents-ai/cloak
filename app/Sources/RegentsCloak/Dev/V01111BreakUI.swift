#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import CloakSupervisor
import Foundation
import SwiftUI

/// Cloak `0.11.11` 10-Screen `/break-ui` Audit Runner (`--only-01111`).
/// Strictly dev-only (`app/Sources/RegentsCloak/Dev/`), excluded from prod LOC and prod binaries.
extension BreakUISnapshotRunner {
    static func runV01111BreakUISnapshots(
        out: URL,
        app: AppDelegate,
        set: AppSettings,
        store s: BreakUIStore
    ) {
        let auditor = Wave3SnapshotAuditor(out: out)
        let prevMode = s.mode
        let prevProfile = set.securityProfile
        let prevOffline = set.offlineSessionEnforced
        let prevTor = set.tokenTor
        let prevBlackthornTor = set.blackthornTor
        defer {
            s.mode = prevMode
            set.securityProfile = prevProfile
            set.offlineSessionEnforced = prevOffline
            set.tokenTor = prevTor
            set.blackthornTor = prevBlackthornTor
            BlackthornStore.shared.applyBreakUIFixture(snapshot: nil, active: false)
        }

        set.securityProfile = .privateCloud
        set.offlineSessionEnforced = false
        set.tokenTor = false
        set.blackthornTor = false

        // 1. Arcium Blackthorn Confidential Cloud
        let btWorst = makeBlackthornFixture(receiptCount: 80, worst: true)
        let btEmpty = makeBlackthornFixture(receiptCount: 0, worst: false)
        BlackthornStore.shared.applyBreakUIFixture(
            snapshot: btWorst.0,
            bridgeProbe: btWorst.1,
            hasKey: true,
            statusBanner: "Sigstore Fulcio + Rekor log #987654321 verified for bartholomew-fitzgerald/Qwen3.8-235B.",
            errorMessage: "Bridge port 8000 returned HTTP 503 during cold GPU attestation handshake."
        )
        let mkBlackthorn = {
            Form {
                BlackthornPane(settings: set, supervisor: app.supervisor, isVisible: false, showFunds: {})
            }.formStyle(.grouped)
        }
        auditor.capture("01_blackthorn_worst_dark_680", screen: "Blackthorn", w: 680, h: 1240, scheme: .dark, mkBlackthorn())
        auditor.capture("01_blackthorn_worst_light_680", screen: "Blackthorn", w: 680, h: 1240, scheme: .light, mkBlackthorn())
        auditor.capture("01_blackthorn_worst_dark_320", screen: "Blackthorn", w: 320, h: 1420, scheme: .dark, mkBlackthorn())
        auditor.capture("01_blackthorn_worst_rtl_680", screen: "Blackthorn", w: 680, h: 1240, scheme: .dark, dir: .rightToLeft, mkBlackthorn())
        auditor.capture("01_blackthorn_worst_xxl_680", screen: "Blackthorn", w: 680, h: 1420, scheme: .dark, ts: .accessibility2, mkBlackthorn())
        BlackthornStore.shared.applyBreakUIFixture(snapshot: btEmpty.0, bridgeProbe: nil, hasKey: false)
        auditor.capture("01_blackthorn_empty_dark_680", screen: "Blackthorn", w: 680, h: 980, scheme: .dark, mkBlackthorn())
        BlackthornStore.shared.applyBreakUIFixture(snapshot: nil, active: false)

        // 2. Monerium EURe / SEPA Instant
        let monWorst = MoneriumStore(breakUIFixture: true)
        monWorst.applyBreakUIFixture(
            environment: .sandbox,
            preferTor: false,
            status: makeMoneriumFixture(orderCount: 12, worst: true),
            activeWalletAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
            lastAttentionNotice: "Monerium Sandbox connected · IBAN IS42 0133 0000 1234 5678 9012 34 ready."
        )
        let mkMonOverview = { MoneriumWorkspaceView(isVisible: false, store: monWorst, initialTab: .overview) }
        let mkMonSend = { MoneriumWorkspaceView(isVisible: false, store: monWorst, initialTab: .send) }
        let mkMonActivity = { MoneriumWorkspaceView(isVisible: false, store: monWorst, initialTab: .activity) }
        auditor.capture("02_monerium_overview_dark_680", screen: "Monerium", w: 680, h: 1280, scheme: .dark, mkMonOverview())
        auditor.capture("02_monerium_overview_light_680", screen: "Monerium", w: 680, h: 1280, scheme: .light, mkMonOverview())
        auditor.capture("02_monerium_overview_dark_320", screen: "Monerium", w: 320, h: 1480, scheme: .dark, mkMonOverview())
        auditor.capture("02_monerium_overview_rtl_680", screen: "Monerium", w: 680, h: 1280, scheme: .dark, dir: .rightToLeft, mkMonOverview())
        auditor.capture("02_monerium_send_dark_680", screen: "Monerium", w: 680, h: 1180, scheme: .dark, mkMonSend())
        auditor.capture("02_monerium_send_dark_320", screen: "Monerium", w: 320, h: 1360, scheme: .dark, mkMonSend())
        auditor.capture("02_monerium_activity_dark_680", screen: "Monerium", w: 680, h: 1180, scheme: .dark, mkMonActivity())
        let monHuge = MoneriumStore(breakUIFixture: true)
        monHuge.applyBreakUIFixture(
            environment: .sandbox,
            preferTor: false,
            status: makeMoneriumFixture(orderCount: 1_000, worst: true)
        )
        auditor.capture(
            "02_monerium_activity_1000_dark_680",
            screen: "Monerium",
            w: 680,
            h: 1180,
            scheme: .dark,
            isHuge: true,
            MoneriumWorkspaceView(isVisible: false, store: monHuge, initialTab: .activity)
        )
        let monEmpty = MoneriumStore(breakUIFixture: true)
        monEmpty.applyBreakUIFixture(environment: .sandbox, preferTor: false, status: makeMoneriumFixture(orderCount: 0, worst: false))
        auditor.capture(
            "02_monerium_empty_dark_680",
            screen: "Monerium",
            w: 680,
            h: 980,
            scheme: .dark,
            MoneriumWorkspaceView(isVisible: false, store: monEmpty, initialTab: .overview)
        )

        // 3. Model Swarm & NostrFace Hub
        let mkSwarm = { (mode: BreakUIFixtureMode) in
            ModelSwarmHubView(settings: set, initialTab: .discover, initialBreakUIMode: mode)
        }
        auditor.capture("03_swarm_worst_dark_680", screen: "ModelSwarmHub", w: 680, h: 1240, scheme: .dark, mkSwarm(.worst))
        auditor.capture("03_swarm_worst_light_680", screen: "ModelSwarmHub", w: 680, h: 1240, scheme: .light, mkSwarm(.worst))
        auditor.capture("03_swarm_worst_dark_320", screen: "ModelSwarmHub", w: 320, h: 1420, scheme: .dark, mkSwarm(.worst))
        auditor.capture("03_swarm_1000_dark_680", screen: "ModelSwarmHub", w: 680, h: 1180, scheme: .dark, isHuge: true, mkSwarm(.many))

        // 4. Native Wallet-Signer (Clear-Sign + Allowances/Safe/DeFi)
        if let (clearTx, clearPreview) = makeWorstClearSignFixture() {
            let mkClearSign = {
                WalletClearSignSheet(
                    tx: clearTx,
                    preview: clearPreview,
                    isOffline: false,
                    isPreviewOnly: false,
                    initialSigner: .usbHardware,
                    onConfirm: { _, _, _, _ in }
                )
            }
            auditor.capture("04_wallet_clearsign_dark_600", screen: "WalletClearSign", w: 600, h: 780, scheme: .dark, mkClearSign())
            auditor.capture("04_wallet_clearsign_light_600", screen: "WalletClearSign", w: 600, h: 780, scheme: .light, mkClearSign())
            auditor.capture("04_wallet_clearsign_dark_320", screen: "WalletClearSign", w: 320, h: 920, scheme: .dark, mkClearSign())
            auditor.capture("04_wallet_clearsign_xxl_600", screen: "WalletClearSign", w: 600, h: 920, scheme: .dark, ts: .accessibility2, mkClearSign())
        }
        let allowanceWallet = ShieldedWallet(breakUIFixture: true)
        allowanceWallet.applyBreakUIFixture(network: .ethereum, phase: .noWallet, torPosture: .connected)
        let mkAllowances = { WalletAllowanceView(wallet: allowanceWallet) }
        auditor.capture("04_wallet_allowances_dark_680", screen: "WalletAllowances", w: 680, h: 820, scheme: .dark, mkAllowances())
        auditor.capture("04_wallet_allowances_dark_320", screen: "WalletAllowances", w: 320, h: 920, scheme: .dark, mkAllowances())

        // 5. Yukon Multi-Benchmark Solver
        s.mode = .worst
        if let yStore = s.yukonStore {
            let mkYukon = {
                YukonView(
                    store: yStore, settings: set, supervisor: app.supervisor, door: app.door,
                    visible: false, chatAvailable: true, openDraft: { _ in }, onExternalURL: { _ in }
                )
            }
            auditor.capture("05_yukon_worst_dark_760", screen: "Yukon", w: 760, h: 1180, scheme: .dark, mkYukon())
            auditor.capture("05_yukon_worst_light_760", screen: "Yukon", w: 760, h: 1180, scheme: .light, mkYukon())
            auditor.capture("05_yukon_worst_dark_320", screen: "Yukon", w: 320, h: 1320, scheme: .dark, mkYukon())
        }
        s.mode = .huge
        if let yHuge = s.yukonStore {
            auditor.capture(
                "05_yukon_1000_dark_760", screen: "Yukon", w: 760, h: 1180, scheme: .dark, isHuge: true,
                YukonView(
                    store: yHuge, settings: set, supervisor: app.supervisor, door: app.door,
                    visible: false, chatAvailable: true, openDraft: { _ in }, onExternalURL: { _ in }
                )
            )
        }

        // 6. Taskmarket Workbench
        let tmStore = TaskmarketStore(settings: set, supervisor: app.supervisor)
        s.mode = .worst
        tmStore.applyBreakUIOverlay(s.taskmarketOverlay)
        let mkTM = {
            TaskmarketWorkbenchView(settings: set, supervisor: app.supervisor, store: tmStore, isVisible: false)
        }
        auditor.capture("06_taskmarket_worst_dark_920", screen: "Taskmarket", w: 920, h: 980, scheme: .dark, mkTM())
        auditor.capture("06_taskmarket_worst_light_920", screen: "Taskmarket", w: 920, h: 980, scheme: .light, mkTM())
        auditor.capture("06_taskmarket_worst_dark_320", screen: "Taskmarket", w: 320, h: 1120, scheme: .dark, mkTM())
        s.mode = .huge
        tmStore.applyBreakUIOverlay(s.taskmarketOverlay)
        auditor.capture("06_taskmarket_1000_dark_920", screen: "Taskmarket", w: 920, h: 980, scheme: .dark, isHuge: true, mkTM())

        // 7. Local Models, Adaptive KV Spill & Speculative Speed Guard
        s.mode = .worst
        let mkLlama = {
            LlamaPane(
                settings: set, downloads: app.downloads,
                adapterDownloads: app.adapterDownloads, rewording: app.download.model
            ).formStyle(.grouped)
        }
        let mkDraft = {
            LocalPowerToolsSheet(
                settings: set, discovered: [], freeDiskBytes: 100_000_000_000,
                onAdopted: {}, onClose: {}, initialTab: .draft
            )
        }
        let mkAdv = {
            AdvancedPane(settings: set, prompt: app.prompt, supervisor: app.supervisor, door: app.door, updates: app.updates)
                .formStyle(.grouped)
        }
        auditor.capture("07_llama_worst_dark_760", screen: "LocalModels", w: 760, h: 1180, scheme: .dark, mkLlama())
        auditor.capture("07_llama_worst_dark_320", screen: "LocalModels", w: 320, h: 1280, scheme: .dark, mkLlama())
        auditor.capture("07_draft_speedguard_dark_600", screen: "AdaptiveDraft", w: 600, h: 640, scheme: .dark, mkDraft())
        auditor.capture("07_draft_speedguard_dark_320", screen: "AdaptiveDraft", w: 320, h: 720, scheme: .dark, mkDraft())
        auditor.capture("07_advanced_kvspill_dark_680", screen: "AdaptiveKVSpill", w: 680, h: 920, scheme: .dark, mkAdv())
        auditor.capture("07_advanced_kvspill_dark_320", screen: "AdaptiveKVSpill", w: 320, h: 1040, scheme: .dark, mkAdv())

        // 8. Private Rails: Aztec + Zama + SEAL
        s.mode = .worst
        if let azW = s.aztecWallet {
            auditor.capture(
                "08_aztec_worst_dark_680", screen: "Aztec", w: 680, h: 1180, scheme: .dark,
                AztecWalletView(previewWallet: azW, onOpenEvmWallet: {}, initialTab: .assets)
            )
            auditor.capture(
                "08_aztec_worst_dark_320", screen: "Aztec", w: 320, h: 1320, scheme: .dark,
                AztecWalletView(previewWallet: azW, onOpenEvmWallet: {}, initialTab: .assets)
            )
        }
        auditor.capture("08_zama_dark_680", screen: "Zama", w: 680, h: 1080, scheme: .dark, ZamaWorkspaceView())
        auditor.capture("08_zama_dark_320", screen: "Zama", w: 320, h: 1240, scheme: .dark, ZamaWorkspaceView())
        auditor.capture("08_seal_worst_dark_680", screen: "Seal", w: 680, h: 1180, scheme: .dark, SealWorkspaceView())
        auditor.capture("08_seal_worst_dark_320", screen: "Seal", w: 320, h: 1360, scheme: .dark, SealWorkspaceView())

        // 9. IMD + POIDH
        s.mode = .worst
        if let imdS = s.imdStore {
            let mkIMD = {
                IMDWorkspaceView(
                    store: imdS, settings: set, supervisor: app.supervisor,
                    connection: .hidden, chatAvailable: true, onExternalURL: { _ in }, openDraft: { _ in }
                )
            }
            auditor.capture("09_imd_worst_dark_760", screen: "IMD", w: 760, h: 1180, scheme: .dark, mkIMD())
            auditor.capture("09_imd_worst_dark_320", screen: "IMD", w: 320, h: 1320, scheme: .dark, mkIMD())
        }
        if let pStore = s.poidhStore {
            let pPolicy = PoidhPolicyContext(
                dataDir: Launch.layout.support.path, securityProfile: .privateCloud,
                offlineSessionEnforced: false, preferTor: false, torSocksProxy: nil,
                privateTerms: [], approvedFolders: [], useMemory: false, syncHermesMemory: false,
                projectName: nil, projectNotes: nil
            )
            let mkPoidh = {
                PoidhWorkspaceView(
                    store: pStore, projectID: nil, connection: .hidden, policy: pPolicy,
                    readLiveContext: { PoidhLiveAuthContext(connection: .hidden, policy: pPolicy) },
                    chatAvailable: true, onExternalURL: { _ in }, onOpenPrivateFunds: {}, openChat: { _, _, _ in }
                )
            }
            auditor.capture("09_poidh_worst_dark_760", screen: "POIDH", w: 760, h: 1180, scheme: .dark, mkPoidh())
            auditor.capture("09_poidh_worst_dark_320", screen: "POIDH", w: 320, h: 1320, scheme: .dark, mkPoidh())
        }

        // 10. Bio + Visa
        s.mode = .worst
        let mkBio = {
            BioWorkspaceView(
                settings: set, supervisor: app.supervisor, isVisible: false,
                openNotebook: { _ in }, openDraft: { _ in }, onExternalURL: { _ in }
            )
        }
        auditor.capture("10_bio_worst_dark_820", screen: "Bio", w: 820, h: 1180, scheme: .dark, mkBio())
        auditor.capture("10_bio_worst_dark_320", screen: "Bio", w: 320, h: 1320, scheme: .dark, mkBio())
        auditor.capture("10_visa_worst_dark_760", screen: "Visa", w: 760, h: 1180, scheme: .dark, VisaBreakPreview(settings: set, mode: .worst))
        auditor.capture("10_visa_worst_dark_320", screen: "Visa", w: 320, h: 1320, scheme: .dark, VisaBreakPreview(settings: set, mode: .worst))
        auditor.capture("10_visa_1000_dark_760", screen: "Visa", w: 760, h: 1180, scheme: .dark, isHuge: true, VisaBreakPreview(settings: set, mode: .huge))

        let report = auditor.writeReport()
        if CommandLine.arguments.contains("--assert-01111") && !report.passed {
            exit(1)
        }
    }

    private static func decodeFixture<T: Decodable>(_ obj: Any) -> T? {
        guard let data = try? JSONSerialization.data(withJSONObject: obj) else { return nil }
        return try? JSONDecoder().decode(T.self, from: data)
    }

    private static func makeBlackthornFixture(
        receiptCount: Int,
        worst: Bool
    ) -> (BlackthornStatusSnapshotDTO?, BlackthornBridgeProbeDTO?) {
        let sha = String(repeating: "a9", count: 32)
        let sha384 = String(repeating: "b7", count: 48)
        let receipts: [[String: Any]] = (0..<receiptCount).map { i in
            [
                "id": "bt-\(i + 1)",
                "timestamp": "2026-12-21T20:15:\(String(format: "%02d", i % 60))Z",
                "model": i == 0 && worst
                    ? "bartholomew-fitzgerald/Qwen3.8-235B-A22B-Instruct-Benachrichtigungseinstellungen-v12"
                    : "nvidia/Nemotron-3-Super-120B-A12B",
                "promptTokens": i == 0 && worst ? 987_654 : 1_420,
                "cachedPromptTokens": i == 0 && worst ? 654_321 : 900,
                "completionTokens": i == 0 && worst ? 128_000 : 480,
                "estimatedMicroUsd": i == 0 && worst ? 99_999_999 : 4_250,
                "policySha256": sha,
                "weightsSha256": sha,
                "gpuHardware": i == 0 && worst ? "8x NVIDIA H200 SXM5 141GB (Confidential Computing · نور الهدى)" : "NVIDIA H200",
                "mpcPartyCount": 7,
                "verified": i != 1,
            ]
        }
        let att: [String: Any]? = worst ? [
            "verified": true,
            "verifiedAt": "2026-12-21T20:10:00Z",
            "host": "blackthorn-confidential-inference-gateway.arcium.com",
            "viaTor": false,
            "cpuTeeInTrustChain": false,
            "trustModelSummary": "GPU-only NVIDIA Hopper CC + Arcium 7-party Cerberus MPC root; host CPU excluded from TCB.",
            "policy": [
                "policySha256": sha,
                "gpuRootSha384": sha384,
                "secretLabel": "arcium-blackthorn-nemotron-120b-prod-v2",
                "requiresMeasurements": true,
                "pinnedProgramWrites": 42,
                "pinnedLaunchWrites": 19,
                "modelWeightsSha256": sha,
                "memoryRegionCount": 128,
            ],
            "transparencyLogged": true,
            "transparencyReleaseDate": "2026-12-18",
            "transparencySourceRevision": "git-commit-995a53ff0123456789abcdef",
            "transparencyModelName": "bartholomew-fitzgerald/Qwen3.8-235B-A22B-Benachrichtigungseinstellungen",
            "rekorLogIndex": 987_654_321,
            "rekorIntegratedTime": 1_797_880_000,
            "sigstoreVerified": true,
            "sigstoreSigner": "https://github.com/arcium-hq/blackthorn-transparency/.github/workflows/release.yml@refs/heads/main",
            "mpcPartyCount": 7,
            "mpcRosterMatchesPinned": true,
            "checks": [
                ["name": "Sigstore Fulcio + Rekor", "ok": true, "detail": "Signed transparency bundle verified offline."],
                ["name": "GPU Measurement Policy", "ok": true, "detail": "All 128 memory regions match pinned SHA-384."],
                ["name": "MPC Party Roster", "ok": false, "detail": "Node #7 reported transient clock skew (Benachrichtigungseinstellungen)."],
            ],
            "cliChecks": [
                ["name": "blackthorn verify", "ok": true, "detail": "NVIDIA H200 Driver 575.57.08 / VBIOS 96.00.A5.00.01"],
            ],
            "cliGpuDevice": "NVIDIA H200 SXM5 141GB HBM3e",
            "cliDriverVersion": "575.57.08",
            "cliVbiosVersion": "96.00.A5.00.01",
            "summary": "Verified GPU CC + Sigstore Rekor #987654321 · 7-party MPC.",
        ] : nil
        var stateDict: [String: Any] = [
            "revision": 12,
            "config": [
                "bridgePort": 8000,
                "attestationHost": "blackthorn.arcium.com",
                "selectedModelId": "nvidia/Nemotron-3-Super-120B-A12B",
                "viaTorAttestation": false,
                "requireVerifiedAttestation": true,
                "dailySpendCapMicroUsd": 25_000_000,
                "perRequestCapMicroUsd": 2_500_000,
            ],
            "lastBridgeModels": worst
                ? [
                    "nvidia/Nemotron-3-Super-120B-A12B",
                    "bartholomew-fitzgerald/Qwen3.8-235B-A22B-Instruct-Benachrichtigungseinstellungen",
                ]
                : [],
            "lastBridgeCheckedAt": "2026-12-21T20:14:00Z",
            "receipts": receipts,
        ]
        if let att { stateDict["lastAttestation"] = att }
        let snapObj: [String: Any] = [
            "state": stateDict,
            "spend": [
                "utcDay": "2026-12-21",
                "settledTodayMicroUsd": worst ? 18_450_000 : 0,
                "dailyCapMicroUsd": 25_000_000,
                "remainingTodayMicroUsd": worst ? 6_550_000 : 25_000_000,
                "totalRequests": worst ? 1_284 : 0,
                "totalCachedTokens": worst ? 9_876_543 : 0,
            ],
            "cli": [
                "installed": worst,
                "path": worst ? ("/Users/bartholomew.fitzgerald/Library/Application Support/Regents Cloak/bin/blackthorn" as Any) : NSNull(),
                "version": worst ? ("0.4.2-sigstore" as Any) : NSNull(),
                "supportsFullAttestation": worst,
                "platformNote": "Native macOS arm64 binary verified via Sigstore bundle.",
            ],
            "bridge": [
                "running": worst,
                "managed": worst,
                "port": 8000,
                "pid": worst ? (42_190 as Any) : NSNull(),
                "liveModels": worst ? ["nvidia/Nemotron-3-Super-120B-A12B"] : [],
                "lastError": NSNull(),
            ],
            "nativeCliSupported": true,
            "knownModels": [
                [
                    "id": "nvidia/Nemotron-3-Super-120B-A12B",
                    "displayName": "Nemotron 3 Super 120B A12B (Confidential H200)",
                    "weightsSha256": sha,
                    "contextTokens": 131_072,
                    "maxOutputTokens": 16_384,
                    "defaultTemperature": "0.6",
                    "hardware": "8x NVIDIA H200 SXM5",
                    "huggingfaceUrl": "https://huggingface.co/nvidia/Nemotron-3-Super-120B-A12B",
                    "textOnly": true,
                    "supportsTools": true,
                    "supportsStreaming": true,
                    "supportsPrefixCache": true,
                ],
            ],
        ]
        let probeObj: [String: Any] = [
            "reachable": worst,
            "baseUrl": "http://127.0.0.1:8000/v1",
            "models": worst ? ["nvidia/Nemotron-3-Super-120B-A12B"] : [],
            "checkedAt": "2026-12-21T20:14:00Z",
            "detail": "Bridge healthy on 127.0.0.1:8000 (1 live model).",
        ]
        return (decodeFixture(snapObj), decodeFixture(probeObj))
    }

    private static func makeMoneriumFixture(orderCount: Int, worst: Bool) -> MoneriumStatusDTO? {
        let addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let ibans: [[String: Any]] = worst ? [
            [
                "iban": "IS420133000012345678901234", "bic": "EURIISREXXX", "address": addr, "chain": "chiado",
                "profile": "prof-1", "state": "approved",
                "name": "Aleksandra Wiśniewska-Kowalczyk · Northwind Treasury", "emailNotifications": true,
            ],
            [
                "iban": "DE89370400440532013000", "bic": "COBADEFFXXX", "address": addr, "chain": "base",
                "profile": "prof-1", "state": "pending",
                "name": "نور الهدى عبد الرحمن · Benachrichtigungseinstellungen GmbH", "emailNotifications": false,
            ],
            [
                "iban": "FR7630006000011234567890189", "bic": "AGRIFRPPXXX", "address": addr, "chain": "ethereum",
                "profile": "prof-1", "state": "approved", "name": "👩🏽‍💻 Priya Operations", "emailNotifications": true,
            ],
        ] : []
        let balances: [[String: Any]] = worst ? [
            ["chain": "gnosis", "address": addr, "currency": "eur", "amount": "1234567.89", "amountCents": 123_456_789],
            ["chain": "base", "address": addr, "currency": "eur", "amount": "42.50", "amountCents": 4_250],
            ["chain": "ethereum", "address": addr, "currency": "eur", "amount": "0.01", "amountCents": 1],
        ] : []
        let states = ["processed", "placed", "pending", "rejected"]
        let chains = ["gnosis", "base", "ethereum", "polygon"]
        let orders: [[String: Any]] = (0..<orderCount).map { i in
            let isFirst = i == 0 && worst
            return [
                "id": "ord-\(String(format: "%06d", i + 1))",
                "profile": "prof-1",
                "kind": i % 2 == 0 ? "redeem" : "issue",
                "state": states[i % states.count],
                "amount": isFirst ? "999999.99" : "\(15 + (i % 400)).50",
                "currency": "eur",
                "chain": chains[i % chains.count],
                "address": addr,
                "counterpart": [
                    "identifier": ["standard": "iban", "iban": "DE89370400440532013000"],
                    "details": [
                        "name": isFirst
                            ? "Aleksandra Wiśniewska-Kowalczyk · Benachrichtigungseinstellungen Holdings GmbH"
                            : "Northwind Vendor #\(i + 1)",
                    ],
                ],
                "memo": isFirst ? "Invoice #2026-12-21 · نور الهدى · <script>alert(1)</script>" : "SEPA Instant #\(i + 1)",
                "txHash": "0x" + String(repeating: "cd", count: 32),
                "placedAt": "2026-12-21T19:00:00Z",
                "updatedAt": "2026-12-21T19:02:00Z",
            ]
        }
        let statusObj: [String: Any] = [
            "environment": "sandbox",
            "apiBase": "https://api.monerium.dev",
            "apiVersionHeader": "application/vnd.monerium.api-v2+json",
            "configuredClientId": worst ? ("sandbox-cloak-demo-client-id-01111" as Any) : NSNull(),
            "clientIdSource": worst ? ("custom" as Any) : NSNull(),
            "useTor": false,
            "loopbackListening": worst,
            "lastOauthError": worst ? ("invalid_client: register redirect http://127.0.0.1:47814/oauth/monerium/callback" as Any) : NSNull(),
            "egress": [
                "allowed": true,
                "useTor": false,
                "environment": "sandbox",
                "productionOptInRequired": false,
                "code": "ok",
                "reason": NSNull(),
                "privacyNotice": "Monerium is a KYC-linked EMI fiat rail; shielded privacy pools always remain Tor-only.",
            ],
            "session": [
                "environment": "sandbox",
                "connected": worst,
                "hasPendingOauth": false,
                "clientId": worst ? "sandbox-cloak-demo-client-id-01111" : "",
                "expiresAtUnix": worst ? (1_797_950_000 as Any) : NSNull(),
                "userId": worst ? ("usr_01111" as Any) : NSNull(),
                "email": worst ? ("bartholomew.fitzgerald+treasury@northwind-industries-holdings.eu" as Any) : NSNull(),
                "name": worst ? ("Aleksandra Wiśniewska-Kowalczyk" as Any) : NSNull(),
                "defaultProfile": worst ? ("prof-1" as Any) : NSNull(),
                "profileState": worst ? ("approved" as Any) : NSNull(),
            ],
            "journal": [
                "schemaVersion": 1,
                "ibans": ibans,
                "balances": balances,
                "orders": orders,
                "intents": [],
                "drafts": [],
                "knownIbans": worst ? ["DE89370400440532013000"] : [],
                "lastSyncedAt": worst ? ("2026-12-21T20:15:00Z" as Any) : NSNull(),
            ],
            "dailySpend": [
                "environment": "sandbox",
                "utcDay": "2026-12-21",
                "usedCents": worst ? 185_000 : 0,
                "limitCents": 250_000,
                "remainingCents": worst ? 65_000 : 250_000,
                "usedFormatted": worst ? "€1,850.00" : "€0.00",
                "limitFormatted": "€2,500.00",
                "remainingFormatted": worst ? "€650.00" : "€2,500.00",
            ],
            "supportedChains": [
                ["chain": "gnosis", "wireChain": "chiado", "displayName": "Gnosis", "chainId": 10_200, "eureContract": "0x7a47605930002CC2Cd2c3c408D1F33fc2a18aB71"],
                ["chain": "base", "wireChain": "basesepolia", "displayName": "Base", "chainId": 84_532, "eureContract": "0x29F37F6adCa168B79B8d9567eab9BE3fBF21db85"],
                ["chain": "ethereum", "wireChain": "sepolia", "displayName": "Ethereum", "chainId": 11_155_111, "eureContract": "0x67b34b93ac295c985e856E5B8A20D83026b580Eb"],
                ["chain": "polygon", "wireChain": "amoy", "displayName": "Polygon", "chainId": 80_002, "eureContract": "0xeD5D0B6C5BEFfDd607639094397C223536B0Bae7"],
            ],
        ]
        return decodeFixture(statusObj)
    }
}
#endif
