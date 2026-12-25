#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import Foundation
import SwiftUI

struct BreakUIWorkShellOverride {
    let darkbloomRunning: Bool
    let antseedRunning: Bool
    let malibuRunning: Bool
    let pendingCounts: [LocalWorkTab: Int]
}

@MainActor
private final class WorkBreakUICache {
    static let shared = WorkBreakUICache()
    private var key: BreakUIDatasetMode?
    var malibu: MalibuStore?
    #if DARKBLOOM
    var darkbloom: DarkbloomMode?
    #endif
    var poidh: PoidhStore?
    var yukon: YukonStore?
    var imd: IMDStore?

    func sync(_ mode: BreakUIDatasetMode) {
        guard key != mode else { return }
        key = mode
        malibu = nil
        #if DARKBLOOM
        darkbloom = nil
        #endif
        poidh = nil
        yukon = nil
        imd = nil
    }
}

extension BreakUIStore {
    private static func decodeWork<T: Decodable>(_ obj: Any) -> T? {
        guard let data = try? JSONSerialization.data(withJSONObject: obj) else { return nil }
        return try? JSONDecoder().decode(T.self, from: data)
    }

    var workShellOverride: BreakUIWorkShellOverride? {
        switch mode {
        case .off: nil
        case .empty:
            BreakUIWorkShellOverride(
                darkbloomRunning: false, antseedRunning: false, malibuRunning: false, pendingCounts: [:]
            )
        case .one:
            BreakUIWorkShellOverride(
                darkbloomRunning: true, antseedRunning: false, malibuRunning: false,
                pendingCounts: [.taskmarket: 1]
            )
        case .demo:
            BreakUIWorkShellOverride(
                darkbloomRunning: true, antseedRunning: false, malibuRunning: true,
                pendingCounts: [.taskmarket: 3, .arkhai: 2]
            )
        case .worst:
            BreakUIWorkShellOverride(
                darkbloomRunning: true, antseedRunning: true, malibuRunning: true,
                pendingCounts: [.taskmarket: 1_284, .arkhai: 128, .bio: 1, .poidh: 99, .yukon: 1_000]
            )
        case .huge:
            BreakUIWorkShellOverride(
                darkbloomRunning: true, antseedRunning: true, malibuRunning: true,
                pendingCounts: [.taskmarket: 1_000, .arkhai: 1_000, .bio: 1_000, .poidh: 1_000]
            )
        }
    }

    var malibuStore: MalibuStore? {
        let cache = WorkBreakUICache.shared
        cache.sync(mode)
        guard mode != .off else { return nil }
        if let existing = cache.malibu { return existing }
        let store = MalibuStore(breakUIFixture: true)
        let isW = mode == .worst || mode == .huge
        let count = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 6 : 2)))
        let worstID = "bartholomew-fitzgerald/Qwen3.8-235B-A22B-Instruct-UD-Q4_K_XL-FINAL-v12-Benachrichtigungseinstellungen"
        let modelsArr: [[String: Any]] = (0..<count).map { i in
            let id = isW && i == 0 ? worstID : (isW && i == 1 ? "نور-الهدى/model-<script>alert(1)</script>" : "malibu/glm-5.3-flash-\(i + 1)")
            return [
                "id": id,
                "provider_count": mode == .one ? 1 : (isW ? 999_999 : 24 + i),
                "ready_provider_count": mode == .one ? 1 : (isW && i == 0 ? 0 : 18 + i),
                "total_slots": mode == .one ? 1 : (isW ? 1_284_000 : 96),
                "slots_free": mode == .one ? 1 : (isW && i == 0 ? 0 : 42),
                "max_context_tokens": isW ? 2_000_000 : 131_072,
                "available": !(isW && i == 0),
            ]
        }
        let statusObj: [String: Any] = [
            "status": mode == .empty ? "offline" : (isW ? "degraded" : "ok"),
            "degraded": isW,
            "pool": [
                "total_providers": mode == .empty ? 0 : (mode == .one ? 1 : (isW ? 999_999 : 48)),
                "ready": mode == .empty ? 0 : (mode == .one ? 1 : (isW ? 12_345 : 36)),
                "busy": mode == .empty ? 0 : (mode == .one ? 0 : (isW ? 888_888 : 10)),
                "degraded": isW ? 98_766 : 2,
                "draining": isW ? 420 : 0,
                "unavailable": isW ? 12 : 0,
            ],
            "models": modelsArr,
        ]
        let status: MalibuStatusResponse? = mode == .empty ? nil : Self.decodeWork(statusObj)
        var stats: [String: MalibuModelStatRow] = [:]
        for (i, m) in (status?.models ?? []).prefix(25).enumerated() {
            let rowObj: [String: Any] = [
                "model": m.id,
                "ttft_p50_ms": isW && i == 0 ? 999_999.4 : 240.0 + Double(i * 10),
                "ttft_p95_ms": isW && i == 0 ? -42.0 : 510.0,
                "decode_tok_per_s_p50": isW && i == 0 ? -5.4 : 84.6,
                "uptime_24h_pct": isW && i == 0 ? 142.3 : 99.8,
                "cache_hit_rate_pct": isW && i == 0 ? -12.5 : 74.2,
                "sample_count_24h": mode == .one ? 1 : (isW ? 1_284_000 : 1_420),
            ]
            if let row: MalibuModelStatRow = Self.decodeWork(rowObj) { stats[m.id] = row }
        }
        let catalog: MalibuModelsResponse? = mode == .empty ? nil : Self.decodeWork([
            "data": [["id": modelsArr.first?["id"] ?? "glm-5.3-flash"]],
            "hash_verification": ["status": isW ? "partial_mismatch" : "all_verified", "verified_count": 1, "total_count": max(1, count)],
            "compute_integrity": ["status": "unavailable"],
            "relay_blind_request_encryption": ["status": "required_unavailable"],
        ])
        let staged: MalibuStagedScript? = mode == .empty ? nil : MalibuStagedScript(
            kind: .install,
            sourceURL: MalibuEndpoints.installScriptURL,
            stagedPath: "/Users/bartholomew.fitzgerald/Library/Application Support/Cloak/malibu-staging/install.sh",
            byteCount: mode == .one ? 1 : (isW ? 987_654 : 18_420),
            sha256Hex: String(repeating: "a9", count: 32),
            syntaxCheckPassed: !isW,
            syntaxCheckOutput: isW ? "bash: line 42: syntax error near unexpected token `<script>alert(1)</script>`" : "",
            dryRunOutput: isW ? String(repeating: "DRY-RUN checking /Users/bartholomew.fitzgerald/macprovider/very/deep/unbreakable/path...\n", count: 14) : "Would install macprovider-cli to ~/macprovider",
            previewLines: isW ? "#!/bin/bash\n# نور الهدى · Benachrichtigungseinstellungen\nset -euo pipefail\necho 'install'" : "#!/bin/bash\nset -euo pipefail\necho 'Malibu host installer'"
        )
        let probe = MalibuStore.LocalHostProbe(
            binaryProbe: .notFound,
            launchAgentInstalled: mode != .empty,
            configInstalled: mode != .empty,
            installDirPresent: mode != .empty,
            installManifestPresent: mode != .empty,
            controlSocketPresent: mode == .demo || isW,
            checkedAt: .now
        )
        store.applyBreakUIFixture(
            status: status,
            statsByModel: stats,
            modelsCatalog: catalog,
            disclosures: MalibuDisclosureSummary.evaluate(from: catalog),
            lastUpdated: mode == .empty ? nil : (isW ? Date(timeIntervalSince1970: 0) : .now),
            networkError: isW ? "HTTP 429 rate limited — bartholomew.fitzgerald@northwind-industries-holdings.example.com (<script>alert(1)</script>)" : nil,
            rateLimitRetryAfter: isW ? "120" : nil,
            localProbe: probe,
            hasInviteKey: mode != .empty,
            hasApiKey: mode == .demo || isW,
            lastCLIAction: mode == .empty ? nil : .statusJSON,
            lastCLIOutput: isW ? String(repeating: #"{"status":"degraded","host":"northwind-holdings-01.example.com","err":"نور الهدى <script>alert(1)</script>"}"# + "\n", count: 12) : (mode == .empty ? "" : #"{"running":true,"status":"ready"}"#),
            lastCLIExitCode: mode == .empty ? nil : (isW ? 124 : 0),
            cliVersion: mode == .empty ? nil : (isW ? "macprovider-cli 0.9.99-rc12+Benachrichtigungseinstellungen" : "macprovider-cli 0.4.2"),
            hostDaemonRunning: mode == .demo || isW,
            stagedScript: staged,
            installerMessage: isW ? "Fetched script failed bash -n syntax check — execution disabled." : (mode == .one ? "1 byte staged." : nil)
        )
        cache.malibu = store
        return store
    }

    #if DARKBLOOM
    var darkbloomMode: DarkbloomMode? {
        let cache = WorkBreakUICache.shared
        cache.sync(mode)
        guard mode != .off else { return nil }
        if let existing = cache.darkbloom { return existing }
        let m = DarkbloomMode(parts: DarkbloomMode.Parts(
            systemFits: { true },
            cloakMemory: { 4_294_967_296 },
            loadChosenModel: { nil },
            saveChosenModel: { _ in }
        ))
        let isW = mode == .worst || mode == .huge
        let count = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 6 : 3)))
        let models: [DarkbloomSnapshot.Model] = (0..<count).map { i in
            DarkbloomSnapshot.Model(
                id: isW && i == 0 ? "bartholomew-fitzgerald/Qwen3.8-235B-A22B-UD-Q4_K_XL-FINAL-v12" : "darkbloom/qwen3-\(i + 1)",
                displayName: isW && i == 0 ? "Aleksandra Wiśniewska-Kowalczyk · Benachrichtigungseinstellungen <script>alert(1)</script>" : (isW && i == 1 ? "نور الهدى · 👩🏽‍💻 Priya" : "Qwen3 8B MLX #\(i + 1)"),
                sizeGb: isW && i == 0 ? 24.5 : 4.8,
                memoryGb: isW && i == 0 ? 28.0 : 6.2,
                quantization: "Q4_K_M",
                description: isW ? "Long unbreakable https://darkbloom.example/models/a/very/long/path/without/spaces/2026/12/14/weights.safetensors" : "Fast Apple Silicon model.",
                contextLength: isW && i == 0 ? 2_000_000 : 131_072,
                downloaded: i == 0 || i == 2,
                serving: i == 0 && mode != .empty,
                loaded: i == 0 && mode != .empty,
                eligible: true,
                network: true,
                registration: i == 0 ? "routable" : nil
            )
        }
        let ops: [DarkbloomSnapshot.Operation] = isW && count >= 2 ? [
            DarkbloomSnapshot.Operation(id: "op-dl-1", action: "download", state: "running", message: "Downloading shard 16/16", cancellable: true, model: models[1].id, progress: 1.42),
        ] : []
        let snap = DarkbloomSnapshot(
            version: isW ? "0.10.26-rc12+Benachrichtigungseinstellungen" : "0.10.26",
            linked: mode != .empty,
            state: mode == .empty ? "stopped" : "running",
            providerStatus: mode == .empty ? "offline" : (mode == .worst ? "untrusted" : "online"),
            models: models,
            operations: ops,
            memory: DarkbloomSnapshot.Memory(totalGb: 48, pinBudgetGb: 36),
            endpoint: mode == .empty ? nil : DarkbloomSnapshot.Endpoint(baseUrl: "http://127.0.0.1:41234/v1", authenticated: true),
            account: mode == .empty ? nil : DarkbloomSnapshot.Account(
                signedIn: mode != .worst,
                email: isW ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "researcher@regents.sh",
                displayName: isW ? "Aleksandra Wiśniewska-Kowalczyk · نور الهدى" : "Sean"
            ),
            machine: DarkbloomSnapshot.Machine(
                id: "this-mac",
                name: isW ? "Mac-Studio-Benachrichtigungseinstellungen-01.local" : "MacBook Pro",
                chip: isW ? "Apple M4 Max · Super Ultra Mega Long Chip Name" : "Apple M4 Max",
                memoryGb: 128,
                status: mode == .worst ? "untrusted" : "online",
                version: "0.10.26"
            ),
            settings: mode == .empty ? nil : DarkbloomSnapshot.Settings(
                revision: "rev-breakui-42",
                name: isW ? "Mac-Studio-Benachrichtigungseinstellungen-01" : "Sean's MacBook Pro",
                autoUpdate: true,
                idleMinutes: isW ? 45 : 60,
                schedule: DarkbloomSchedule(enabled: true, windows: [DarkbloomSchedule.Window(days: ["mon", "tue", "wed", "thu", "fri"], start: "22:00", end: "07:00")]),
                startupPreload: true
            ),
            activity: mode == .empty ? nil : DarkbloomSnapshot.Activity(
                startedAt: Date.now.timeIntervalSince1970 - (isW ? 86_400 : 1_800),
                requests: mode == .one ? 1 : (isW ? 1_284_000 : 42),
                processedTokens: mode == .one ? 1 : (isW ? 987_654_321 : 128_400),
                earningsMicroUsd: mode == .one ? 0 : (isW ? 12_345_678_900_000 : 4_250_000)
            ),
            metrics: mode == .empty ? nil : DarkbloomSnapshot.Metrics(
                tokensPerSecond: isW ? 1_284.5 : 74.2,
                requestsServed: mode == .one ? 1 : (isW ? 1_284_000 : 42),
                activeRequests: mode == .one ? 1 : (isW ? 999 : 2),
                uptimeSeconds: mode == .one ? 1 : (isW ? 999_999 : 3_600)
            ),
            readiness: mode == .worst
                ? "Awaiting attestation for Aleksandra Wiśniewska-Kowalczyk · نور الهدى · Đặng Thị Ngọc Hân\n"
                    + "<script>alert(1)</script> — bartholomew.fitzgerald@northwind-industries-holdings.example.com "
                    + "— https://darkbloom.example/verify/very/long/unbreakable/token/path/2026"
                : nil,
            pair: mode == .worst ? DarkbloomSnapshot.Pair(model: models.first?.id, state: "serving_cluster_peer", leads: true) : nil,
            autopilot: mode == .empty || mode == .worst ? nil : DarkbloomSnapshot.Autopilot(
                enabled: true,
                paused: mode == .one,
                selected: models.prefix(4).map(\.id),
                pinned: models.prefix(mode == .one ? 1 : 2).map(\.id),
                phase: mode == .huge ? "rebalancing_benachrichtigungseinstellungen_extreme_phase_name" : "serving"
            )
        )
        let prices = DarkbloomPricing(prices: models.prefix(10).map {
            DarkbloomPricing.Price(model: $0.id, inputPrice: isW ? 99_999_000 : 150_000, outputPrice: isW ? 199_999_000 : 450_000)
        })
        let fleetCount = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 50 : (isW ? 4 : 2)))
        let fleetMachines: [DarkbloomSnapshot.Machine] = (0..<fleetCount).map { i in
            DarkbloomSnapshot.Machine(
                id: "mac-\(i)",
                name: isW && i == 0 ? "Aleksandra-Benachrichtigungseinstellungen-Mac-Studio-01.local" : (isW && i == 1 ? "" : "MacBook Pro #\(i + 1)"),
                chip: isW && i == 0 ? "Apple M4 Max · 40-core GPU · 128 GB" : "Apple M4 Max",
                memoryGb: 128,
                status: i == 0 ? "online" : (i == 1 && isW ? "untrusted" : "idle"),
                version: "0.10.25",
                models: models.first.map { [$0.id] } ?? [],
                lifetimeMicroUsd: mode == .one ? 100 : (isW ? 9_876_543_210_000 : 12_450_000),
                dayMicroUsd: mode == .one ? 100 : (isW ? 1_234_567_890_000 : 3_420_000),
                requests24h: mode == .one ? 1 : (isW ? 987_654 : 180),
                hourlyTokens: (0..<24).map { h in isW ? (h == 12 ? 9_999_999 : (h % 3 == 0 ? -5 : 42_000)) : ((h + i) % 5 == 0 ? 12_500 : 2_400) }
            )
        }
        let earnings: DarkbloomCloudEarnings? = mode == .empty ? nil : DarkbloomCloudEarnings(
            linked: true,
            balanceMicroUsd: mode == .one ? 0 : (isW ? 12_345_678_900_000 : 14_820_000),
            lifetimeMicroUsd: mode == .one ? 0 : (isW ? 99_999_999_990_000 : 84_500_000),
            weekMicroUsd: mode == .one ? 0 : (isW ? 1_234_567_890_000 : 9_120_000),
            localDayMicroUsd: mode == .one ? 0 : (isW ? 987_654_321_000 : 2_100_000),
            settledRecords: mode == .one ? 0 : (isW ? 1_284_000 : 38),
            earningsComplete: !isW,
            error: isW ? "Partial cloud ledger sync (<script>alert(1)</script>)" : nil,
            machines: fleetMachines
        )
        let setup = DarkbloomSetup(
            job: mode == .empty ? nil : DarkbloomSetup.Job(
                mode: isW ? .network : .both,
                bind: isW ? "0.0.0.0" : "127.0.0.1",
                models: models.first.map { [$0.id] } ?? [],
                loaded: true, running: true, runsAtLoad: true,
                allowWhileInUse: true, meFirstIdleMinutes: 5, computePercent: 75
            ),
            listens: isW ? "0.0.0.0:41234" : "127.0.0.1:41234",
            route: isW ? "darkbloom-cloud" : "this-mac"
        )
        let found = Darkbloom.Found(
            binary: URL(filePath: "/Users/sean/.darkbloom/bin/darkbloom"),
            version: isW ? "0.10.26-rc12+Benachrichtigungseinstellungen" : "0.10.26",
            flags: ["--me-first", "--compute-percent"]
        )
        let hwTopology: DarkbloomHardware.Topology? = mode == .empty ? nil : DarkbloomHardware.Topology(
            chip: isW ? "Apple M4 Max · Benachrichtigungseinstellungen · نور الهدى" : "Apple M4 Max",
            model: "Mac16,5",
            gpu: DarkbloomHardware.Topology.GPU(cores: isW ? -1 : 40, groups: [20, 20], maxMhz: 1578),
            ane: DarkbloomHardware.Topology.ANE(present: true),
            memory: DarkbloomHardware.Topology.Memory(totalGb: isW ? Double.nan : 128, peakBandwidthGbps: isW ? 99_999.5 : 546)
        )
        let hwSample: DarkbloomHardware.Sample? = mode == .empty ? nil : DarkbloomHardware.Sample(
            sampledAt: Date.now.timeIntervalSince1970,
            intervalMs: 1000,
            cpu: DarkbloomHardware.Sample.CPU(load: mode == .one ? [0.42] : (isW ? [1.42, -0.5, .nan, 0.88] : [0.18, 0.25, 0.40, 0.31, 0.12, 0.09, 0.22, 0.65, 0.44, 0.30, 0.15, 0.11, 0.08, 0.05, 0.04, 0.03])),
            gpu: DarkbloomHardware.Sample.GPU(utilization: isW ? 1.42 : 0.64, frequencyMhz: isW ? 99_999 : 1398, powerW: isW ? 9_999.9 : 28.4, providerShare: isW ? 1.5 : 0.58, memoryInUseGb: isW ? -4.2 : 24.6),
            ane: DarkbloomHardware.Sample.ANE(active: isW ? .nan : 0.12, bandwidthGbps: 4.1, powerW: isW ? -1 : 0.8),
            memory: DarkbloomHardware.Sample.Memory(usedGb: 46.2, wiredGb: 26.8, pressure: isW ? "critical_benachrichtigungseinstellungen_overflow_test" : "normal", bandwidthGbps: isW ? 99_999.9 : 312.4),
            thermal: DarkbloomHardware.Sample.Thermal(state: isW ? "serious_benachrichtigungseinstellungen_overflow" : "nominal"),
            provider: DarkbloomHardware.Sample.Provider(running: true)
        )
        let networkData: DarkbloomNetwork? = mode == .empty ? nil : DarkbloomNetwork(
            totalTokens: 1_807_771_542_332,
            totalRequests: 4_820_000,
            totalMacs: 1_420,
            modelEarnings: DarkbloomNetwork.ModelEarnings(models: models.prefix(4).enumerated().map { idx, mod in
                DarkbloomNetwork.ModelEarning(
                    id: mod.id,
                    earningsMicroUsd: UInt64(max(1, 5 - idx)) * 12_000_000,
                    byChip: [DarkbloomNetwork.ChipEarning(
                        chip: snap.machine?.chip ?? "Apple M4 Max",
                        machines: mode == .one ? 1 : (isW ? 999 : 48),
                        medianMicroUsdPerMachineDay: isW ? 987_654_321_000 : UInt64(max(1, 5 - idx)) * 2_450_000
                    )]
                )
            })
        )
        let dayCount = mode == .empty ? 0 : (mode == .one ? 1 : (isW ? 35 : 7))
        let insightsData: DarkbloomInsights? = mode == .empty ? nil : DarkbloomInsights(
            window: dayCount > 7 ? "30d" : "7d",
            days: (0..<dayCount).map { d in
                DarkbloomInsights.Day(
                    id: String(format: "2026-12-%02d", (d % 28) + 1),
                    workMicroUsd: isW ? 123_456_789_000 : UInt64((d + 1) * 420_000),
                    baseRewardMicroUsd: isW ? 99_000_000 : 120_000,
                    jobs: mode == .one ? 1 : UInt64((d + 1) * 14),
                    promptTokens: UInt64((d + 1) * 45_000),
                    completionTokens: UInt64((d + 1) * 18_000)
                )
            }
        )
        let reqCount = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 12 : 6)))
        let historyData: DarkbloomRequestHistory? = mode == .empty ? nil : DarkbloomRequestHistory(
            observedAt: Date.now.timeIntervalSince1970,
            records: (0..<reqCount).map { i in
                DarkbloomRequestHistory.Record(
                    id: "req-\(i)",
                    model: isW && i == 0 ? "bartholomew-fitzgerald/Qwen3.8-235B-A22B-UD-Q4_K_XL-FINAL-v12 <script>alert(1)</script>" : (isW && i == 1 ? "" : "darkbloom/qwen3-1"),
                    outcome: isW && i == 1 ? "" : (i % 4 == 3 ? "failed" : (i % 2 == 0 ? "settled" : "completed")),
                    startedAt: Date.now.timeIntervalSince1970 - Double(i * 120),
                    completedAt: Date.now.timeIntervalSince1970 - Double(i * 120) + 2.4,
                    settledAt: i % 2 == 0 ? Date.now.timeIntervalSince1970 - Double(i * 120) + 5.0 : nil,
                    inputTokens: isW ? (i == 1 ? -10 : 987_654) : 1_420,
                    outputTokens: isW ? (i == 1 ? -5 : 432_100) : 640,
                    durationMs: isW ? (i == 1 ? -100 : 987_654) : 1_840,
                    earningsMicroUsd: i % 4 == 3 ? nil : (isW ? 12_345_678_900 : 42_500)
                )
            }
        )
        let coolingData: DarkbloomCooling? = mode == .empty ? nil : DarkbloomCooling(
            supported: true,
            enabled: isW,
            controlAvailable: true,
            mode: isW ? "custom_benachrichtigungseinstellungen_extreme_fan_profile" : "automatic",
            temperature: isW ? 98.6 : 64.2,
            speed: 75,
            threshold: 55,
            fans: isW
                ? [
                    DarkbloomCooling.Fan(name: "Left Exhaust Benachrichtigungseinstellungen <script>alert(1)</script>", rpm: 6_200, maxRpm: .nan),
                    DarkbloomCooling.Fan(name: "", rpm: -50, maxRpm: 5_777),
                ]
                : [
                    DarkbloomCooling.Fan(name: "Left Fan", rpm: 1_820, maxRpm: 5_777),
                    DarkbloomCooling.Fan(name: "Right Fan", rpm: 1_810, maxRpm: 5_777),
                ]
        )
        m.applyBreakUIFixture(
            found: found,
            snapshot: snap,
            pricing: mode == .empty ? nil : prices,
            cloudEarnings: earnings,
            setup: setup,
            alsoServe: mode != .empty,
            lastHeartbeat: isW ? Date.now.addingTimeInterval(-7_200) : .now,
            connectedSince: mode == .empty ? nil : Date.now.addingTimeInterval(-3_600),
            diagnosticTitle: isW ? "darkbloom doctor" : nil,
            diagnosticOutput: isW ? String(repeating: "CHECK OK · Benachrichtigungseinstellungen · 0x71C7656EC7ab88b098defB751B7401B5f6d8976F\n", count: 16) : nil,
            hardwareTopology: hwTopology,
            hardwareSample: hwSample,
            network: networkData,
            insights: insightsData,
            requestHistory: historyData,
            cooling: coolingData,
            latestRelease: isW ? DarkbloomRelease(version: "0.10.26", publishedAt: "2026-12-14T20:00:00Z") : nil
        )
        cache.darkbloom = m
        return m
    }
    #endif

    var poidhStore: PoidhStore? {
        let cache = WorkBreakUICache.shared
        cache.sync(mode)
        guard mode != .off else { return nil }
        if let existing = cache.poidh { return existing }
        let store = PoidhStore()
        let isW = mode == .worst || mode == .huge
        let count = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 6 : 4)))
        let nowUnix = Int(Date.now.timeIntervalSince1970)
        var items: [[String: Any]] = (0..<count).map { i in
            let num = 1_200 + i
            let onChain = num - 986
            let title: String
            let desc: String
            let wei: String
            let usd: Double
            let album: String?
            let created: Int
            if isW && i == 0 {
                title = "Aleksandra Wiśniewska-Kowalczyk · [Claim](https://evil.example) <script>alert(1)</script> نور الهدى · Benachrichtigungseinstellungen"
                desc = "Deliver verified proof to bartholomew.fitzgerald@northwind-industries-holdings.example.com — https://poidh.example/very/long/unbreakable/url/path/without/any/spaces/at/all/2026/12/14/bounty.json · Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya"
                wei = "123456789000000000000000000"
                usd = 12_345_678.9
                album = "customer-feedback-from-enterprise-onboarding"
                created = 0
            } else if isW && i == 1 {
                title = "Compare target #2 — 👩🏽‍💻 Priya · Multi-contributor Base bounty with stacked Vietnamese diacritics Đặng Thị Ngọc Hân"
                desc = "Second side-by-side bounty in Compare mode with empty lines and trailing unicode."
                wei = "1"
                usd = 0.0
                album = "نور-الهدى"
                created = nowUnix - 10
            } else {
                title = i == 0 ? "Fix duplicate bookings" : "POIDH Base Bounty #\(i + 1)"
                desc = "Submit a pull request and a test showing that two clicks create only one booking."
                wei = mode == .one ? "1000000000000000" : "\(25 * (i + 1))000000000000000"
                usd = mode == .one ? 3.42 : Double(85 * (i + 1))
                album = i % 2 == 0 ? "publicgoods" : "base"
                created = nowUnix - (i * 86_400 * 3)
            }
            var row: [String: Any] = [
                "id": num, "chainId": 8453, "onChainId": onChain,
                "url": "https://poidh.xyz/base/bounty/\(num)",
                "title": title, "description": desc, "amount": wei,
                "priceUsd": usd, "createdAt": "\(created)",
                "issuer": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
                "inProgress": true, "isCanceled": false, "isVoting": isW && i == 0,
                "isMultiplayer": i % 2 == 1 || (isW && i == 0), "hasClaims": i % 2 == 0, "hasParticipants": i % 2 == 1,
            ]
            if isW && i == 0 {
                row["deadline"] = nowUnix + 3_600
                row["claims"] = [
                    [
                        "claimId": 10676, "isAccepted": false,
                        "uri": "https://broken.example/404-proof.png",
                        "issuerAddress": "0x3333333333333333333333333333333333333333",
                        "farcasterHandle": "aleksandra_long_handle",
                        "title": "Proof #1 — Benachrichtigungseinstellungen · نور الهدى",
                        "description": "Test report with a broken preview link to verify Retry UI.",
                    ],
                ]
                row["comments"] = [
                    [
                        "commentId": 1,
                        "authorAddress": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
                        "farcasterHandle": "issuer_fc",
                        "body": String(repeating: "Detailed issuer clarification covering expected behavior and tests. ", count: 32),
                        "upvotes": 1_284_000,
                        "createdAt": "\(nowUnix - 7_200)",
                    ],
                    [
                        "commentId": 2, "parentId": 1,
                        "authorAddress": "0x2222222222222222222222222222222222222222",
                        "authorName": "aleksandra-wisniewska.base.eth",
                        "body": "Confirming 1-upvote reply alignment with long ENS author.",
                        "upvotes": 1,
                        "createdAt": "\(nowUnix - 30)",
                    ],
                ]
            } else if mode == .one {
                row["claims"] = [[
                    "claimId": 1, "isAccepted": false,
                    "issuerAddress": "0x3333333333333333333333333333333333333333",
                    "title": "Single Proof", "description": "Verifies 1-item pluralization.",
                ]]
                row["comments"] = [[
                    "commentId": 1,
                    "authorAddress": "0x2222222222222222222222222222222222222222",
                    "body": "Single comment with 1 upvote.",
                    "upvotes": 1,
                    "createdAt": "\(nowUnix - 120)",
                ]]
            }
            if let album { row["album"] = album }
            return row
        }
        if isW {
            items.append(["url": "https://poidh.xyz/degen/bounty/42"])
            items.append(["url": "https://poidh.xyz/base/bounty/1999", "title": ""])
        }
        let pagePayload: [String: Any] = isW ? ["items": items, "nextCursor": "cursor-page-2"] : ["items": items]
        let page: PoidhPage = (mode == .empty ? PoidhPage() : Self.decodeWork(pagePayload)) ?? PoidhPage()
        let pinID: PoidhID? = isW && page.rows.count >= 2 ? page.rows[0].id : nil
        let focusID: PoidhID? = isW && page.rows.count >= 2 ? page.rows[1].id : nil

        let wallet: PoidhWalletStatusDTO? = Self.decodeWork(
            mode == .empty
                ? [
                    "configured": false,
                    "keyStoredInVault": false,
                    "secretBacking": "macOS Keychain",
                    "secretBackingOsManaged": true,
                    "livePolicyEpoch": 1,
                ]
                : [
                    "configured": true,
                    "walletAddress": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
                    "keyStoredInVault": true,
                    "secretBacking": "macOS Keychain",
                    "secretBackingOsManaged": true,
                    "livePolicyEpoch": 1,
                ]
        )
        var balances: [PoidhID.Network: PoidhChainBalanceDTO] = [:]
        if mode != .empty, let bal: PoidhChainBalanceDTO = Self.decodeWork([
            "network": "base", "chainId": 8453,
            "address": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
            "balanceWei": mode == .one ? "0" : (isW ? "12345678900000000000000000" : "250000000000000000"),
            "balanceEth": mode == .one ? "0 ETH" : (isW ? "12,345,678.9 ETH" : "0.25 ETH"),
            "pendingWithdrawalWei": mode == .one ? "0" : "80000000000000000",
            "pendingWithdrawalEth": mode == .one ? "0 ETH" : "0.08 ETH",
            "hasWithdrawable": mode != .one, "isEoa": true,
            "rpcEndpoint": "https://base-rpc.publicnode.com",
            "verifiedViaTor": true, "checkedAtUtc": "2026-12-15T00:00:00Z",
        ]) {
            balances[.base] = bal
        }
        if isW, let arbZero: PoidhChainBalanceDTO = Self.decodeWork([
            "network": "arbitrum", "chainId": 42161,
            "address": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
            "balanceWei": "0", "balanceEth": "0 ETH",
            "pendingWithdrawalWei": "0", "pendingWithdrawalEth": "0 ETH",
            "hasWithdrawable": false, "isEoa": true,
            "rpcEndpoint": "https://arbitrum-one-rpc.publicnode.com",
            "verifiedViaTor": true, "checkedAtUtc": "2026-12-15T00:00:00Z",
        ]) {
            balances[.arbitrum] = arbZero
        }
        let iso = ISO8601DateFormatter()
        let futureExpiry = iso.string(from: Date.now.addingTimeInterval(900))
        let pastExpiry = iso.string(from: Date.now.addingTimeInterval(-900))
        var ops: [PoidhOpRecordDTO] = []
        if mode != .empty {
            func opRow(
                id: String, status: String, kind: String, label: String, net: String, chainId: Int,
                valueWei: String = "0", valueEth: String = "0 ETH", nonce: Int,
                expires: String, proposedBy: String? = nil, rationale: String? = nil,
                epoch: Int? = nil, txHash: String? = nil, block: Int? = nil, lastError: String? = nil
            ) -> [String: Any] {
                var obj: [String: Any] = [
                    "opId": id, "status": status, "actionKind": kind, "actionLabel": label,
                    "network": net, "chainId": chainId,
                    "contractAddress": "0x5555Fa783936C260f77385b4E153B9725feF1719",
                    "payerAddress": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
                    "canonicalBountyUrl": "https://poidh.xyz/base/bounty/1200",
                    "selector": "0xabcdef01", "calldataHex": "0xabcdef01",
                    "valueWei": valueWei, "valueEth": valueEth, "nonce": nonce, "gasLimit": 210_000,
                    "maxPriorityFeePerGasWei": "1000000", "maxFeePerGasWei": "20000000",
                    "estimatedMaxFeeWei": "4200000000000", "estimatedMaxFeeEth": "0.0000042 ETH",
                    "summaryLines": ["Bounty: Base #1200", "Simulated on POIDH v3."],
                    "reviewedIntentHash": "0x" + String(repeating: "ab", count: 32),
                    "rpcEndpoint": "https://base-rpc.publicnode.com", "verifiedViaTor": true,
                    "createdAtUtc": "2026-12-15T00:00:00Z", "expiresAtUtc": expires, "updatedAtUtc": "2026-12-15T00:00:00Z",
                ]
                if let proposedBy { obj["proposedBy"] = proposedBy }
                if let rationale { obj["proposalRationale"] = rationale }
                if let epoch { obj["policyEpoch"] = epoch }
                if let txHash { obj["txHash"] = txHash }
                if let block { obj["blockNumber"] = block }
                if let lastError { obj["lastError"] = lastError }
                return obj
            }
            let opRows: [[String: Any]] = isW ? [
                opRow(
                    id: "prop-live-1", status: "prepared", kind: "createClaim",
                    label: "Submit proof claim", net: "base", chainId: 8453,
                    nonce: 7, expires: futureExpiry,
                    proposedBy: "Claude Code · Aleksandra Wiśniewska-Kowalczyk",
                    rationale: "Found a job on Base with no submissions and checked the test report locally "
                        + "(<script>alert(1)</script>).",
                    epoch: 1
                ),
                opRow(
                    id: "prop-stale-2", status: "prepared", kind: "joinOpenBounty",
                    label: "Join open bounty", net: "base", chainId: 8453,
                    valueWei: "50000000000000000", valueEth: "0.05 ETH",
                    nonce: 8, expires: futureExpiry,
                    proposedBy: "Codex Agent",
                    rationale: "Prepared before security profile changed (stale PolicyEpoch).",
                    epoch: 99
                ),
                opRow(
                    id: "prop-expired-3", status: "prepared", kind: "voteClaim",
                    label: "Vote Yes on claim", net: "arbitrum", chainId: 42161,
                    nonce: 9, expires: pastExpiry,
                    proposedBy: "Codex Agent",
                    rationale: "Expired quote must only offer Dismiss.",
                    epoch: 1
                ),
                opRow(
                    id: "op-dispatching-4", status: "dispatching", kind: "withdraw",
                    label: "Withdraw pending ETH", net: "base", chainId: 8453,
                    nonce: 6, expires: futureExpiry,
                    txHash: "0x" + String(repeating: "12", count: 32)
                ),
                opRow(
                    id: "op-submitted-5", status: "submitted", kind: "createClaim",
                    label: "Submit proof claim", net: "arbitrum", chainId: 42161,
                    nonce: 5, expires: futureExpiry,
                    txHash: "0x" + String(repeating: "34", count: 32)
                ),
                opRow(
                    id: "op-confirmed-6", status: "confirmed", kind: "createOpenBounty",
                    label: "Create open bounty", net: "base", chainId: 8453,
                    valueWei: "100000000000000000", valueEth: "0.1 ETH",
                    nonce: 4, expires: pastExpiry,
                    txHash: "0x" + String(repeating: "56", count: 32),
                    block: 29_421_880
                ),
                opRow(
                    id: "op-reverted-7", status: "reverted", kind: "resolveVote",
                    label: "Resolve vote", net: "base", chainId: 8453,
                    nonce: 3, expires: pastExpiry,
                    txHash: "0x" + String(repeating: "78", count: 32),
                    block: 29_420_110,
                    lastError: "Contract reverted: VotingOngoing()"
                ),
                opRow(
                    id: "op-failed-8", status: "failedPreSend", kind: "withdraw",
                    label: "Withdraw pending ETH", net: "ethereum", chainId: 1,
                    nonce: 2, expires: pastExpiry,
                    lastError: "RPC rejected: insufficient funds for gas * price + value"
                ),
            ] : []
            ops = Self.decodeWork(opRows) ?? []
        }
        let draftCount = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 60 : (isW ? 12 : 2)))
        let draftsArr: [[String: Any]] = (0..<draftCount).map { i in
            [
                "draftId": "draft-\(i)", "network": "base", "isOpen": i % 2 == 0,
                "name": isW && i == 0 ? "Benachrichtigungseinstellungen — نور الهدى · 👩🏽‍💻 Priya" : "Draft Bounty #\(i + 1)",
                "description": isW ? String(repeating: "Detailed job requirements and tests. ", count: 12) : "Include the pull request and test results.",
                "amountWei": "50000000000000000", "amountEth": "0.05 ETH",
                "createdAtUtc": "2026-12-15T00:00:00Z", "updatedAtUtc": "2026-12-15T00:00:00Z",
            ]
        }
        let drafts: [PoidhLocalDraftDTO] = Self.decodeWork(draftsArr) ?? []
        var quotes: [PoidhID.Network: PoidhEthUsdQuoteDTO] = [:]
        if let q: PoidhEthUsdQuoteDTO = Self.decodeWork([
            "network": "base", "priceUsd": 3_420.5, "updatedAtUnix": UInt64(nowUnix),
            "aggregatorAddress": "0x71041dddad3595F9CEd3DCCCFBe3D1F4b0a16Bb7", "verifiedViaTor": true,
        ]) {
            quotes[.base] = q
        }
        let pinning: PoidhPinningStatusDTO? = mode == .empty ? nil : Self.decodeWork(
            isW
                ? [
                    "configured": true, "provider": "localKubo",
                    "endpointDisplay": "http://127.0.0.1:5001",
                    "secretBacking": "macOS Keychain", "secretBackingOsManaged": true,
                ]
                : [
                    "configured": mode == .demo, "provider": "pinataJwt",
                    "endpointDisplay": "Pinata IPFS (pinata.cloud)",
                    "secretBacking": "macOS Keychain", "secretBackingOsManaged": true,
                ]
        )
        let nftCount = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 60 : (isW ? 6 : 2)))
        let nftsArr: [[String: Any]] = (0..<nftCount).map { i in
            [
                "claimId": 20_000 + i,
                "bountyId": 1_200 + (i % 4),
                "chainId": 8453,
                "title": isW && i == 0 ? "Aleksandra Wiśniewska-Kowalczyk · نور الهدى · Claim NFT #\(i + 1)" : "Claim NFT #\(i + 1)",
                "uri": isW && i == 0 ? "https://broken.example/404-nft.png" : "ipfs://QmExampleNftHash\(i)",
            ]
        }
        let account: PoidhAccountActivityDTO? = mode == .empty ? nil : Self.decodeWork([
            "address": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
            "poidhScore": mode == .one ? 1 : (isW ? 1_284_000 : 142),
            "profile": [
                "address": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
                "name": isW ? "aleksandra-wisniewska-kowalczyk.base.eth" : "builder.base.eth",
                "farcasterHandle": isW ? "thisisaverylongusernamethatisallowed" : "builder",
            ],
            "summary": [
                "bountiesCreated": mode == .one ? 1 : (isW ? 1_284_000 : 4),
                "claimsSubmitted": mode == .one ? 1 : (isW ? 9_999 : 12),
                "claimsWon": mode == .one ? 1 : (isW ? 420 : 5),
                "nftsHeld": nftCount,
            ],
            "bounties": [[
                "bountyId": 1200, "chainId": 8453,
                "title": isW ? "Aleksandra Wiśniewska-Kowalczyk · Đặng Thị Ngọc Hân" : "Sample Created Bounty",
                "statusLabel": "Open", "url": "https://poidh.xyz/base/bounty/1200",
                "priceUsd": isW ? 12_345_678.9 : 175.0,
                "album": isW ? "customer-feedback-from-enterprise-onboarding" : "publicgoods",
                "relationship": "issuer",
            ]],
            "claims": [[
                "claimId": 10676, "chainId": 8453, "title": "Duplicate booking fix",
                "description": "Submitted a fix and a passing regression test.", "isAccepted": true, "claimStatus": "accepted",
            ]],
            "nfts": nftsArr,
        ])
        let mediaErrs: [String: String] = isW ? [
            "https://broken.example/404-proof.png": "HTTP 404 — proof media unavailable on origin",
            "https://broken.example/404-nft.png": "HTTP 404 — NFT media unavailable on origin",
        ] : [:]

        store.applyBreakUIFixture(
            page: page,
            pin: pinID,
            focus: focusID,
            withdrawalError: isW ? "RPC quorum failed on Base (8453) for 0x71C7656EC7ab88b098defB751B7401B5f6d8976F — <script>alert(1)</script>" : nil,
            proofError: isW ? "1 secret finding detected in Q3 Board Deck — FINAL v12 [approved by legal].pdf" : nil,
            walletStatus: wallet,
            walletBalances: balances,
            ops: ops,
            drafts: drafts,
            ethUsdRates: quotes,
            pinningStatus: pinning,
            accountActivity: account,
            mediaErrors: mediaErrs
        )
        cache.poidh = store
        return store
    }

    var yukonStore: YukonStore? {
        let cache = WorkBreakUICache.shared
        cache.sync(mode)
        guard mode != .off else { return nil }
        if let existing = cache.yukon { return existing }
        let store = YukonStore()
        let isW = mode == .worst || mode == .huge
        let count = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 4 : 2)))
        let evalUUID = "11111111-1111-4111-8111-111111111111"
        let tracksArr: [[String: Any]] = (0..<count).map { i in
            let id = UUID().uuidString
            let pareto = isW && i == 0
            return [
                "id": id,
                "name": isW && i == 0 ? "northwind/benachrichtigungseinstellungen-pareto-v12" : "regents/kernel-bench-\(i + 1)",
                "status": i == 2 ? "paused" : "open",
                "title": isW && i == 0 ? "Aleksandra Wiśniewska-Kowalczyk · نور الهدى <script>alert(1)</script> [Pareto](https://evil.test)" : "Metal FlashAttention Benchmark #\(i + 1)",
                "requirements": isW ? "Apple Silicon Metal 4 + 48 GB unified RAM · bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "Apple Silicon arm64",
                "measure": pareto ? "Pareto latency vs accuracy" : "Median latency (ms)",
                "evalKey": pareto ? "\(evalUUID):pareto:-+" : "\(evalUUID):scalar:-",
                "page": "bench-\(i + 1)",
                "pilot": i % 2 == 0 ? "arm" : "inkling",
                "description": isW && i == 0
                    ? "L1\nL2\nL3\nL4\nL5\nL6\nL7\nL8\nL9\nL10 short lines under 240 chars · Đặng Thị Ngọc Hân · 王秀英"
                    : "Optimize Metal kernel dispatch and KV cache stride.",
                "sourceUrl": "https://github.com/Layr-Labs/labinius-fast-challenge",
                "closesAt": isW && i == 1 ? "1970-01-01T00:00:01Z" : "2028-01-01T00:00:00Z",
                "crypto": i % 3 == 0,
                "linuxRequired": i % 4 == 3,
                "canInspect": true,
                "editablePaths": ["solution-arm/kernel.metal"],
                "objectives": pareto ? [["name": "Latency (ms)", "direction": "-"], ["name": "Recall", "direction": "+"]] : NSNull(),
                "maxSubmissionBytes": 16_777_216,
                "bestScoreValue": isW && i == 0 ? 12.345 : 18.4,
                "higherIsBetter": false,
                "summaryLines": [
                    isW
                        ? "Best verified: 12.345 ms · 1,284 submissions · Paramètres de confidentialité"
                        : "Best verified: 18.4 ms",
                ],
                "ruleLines": [["text": "Deterministic output required.", "mono": false]],
            ]
        }
        let tracks: [YukonTrack] = Self.decodeWork(tracksArr) ?? []
        var byTrack: [UUID: YukonTrackState] = [:]
        var stagedOps: [YukonSubmissionOpDTO] = []
        var unsavedReceipt: YukonReceipt?
        if let first = tracks.first {
            let subCount = mode == .huge ? 1_000 : (mode == .one ? 1 : (isW ? 12 : 3))
            let subsArr: [[String: Any]] = (0..<subCount).map { i in
                let subID = UUID().uuidString
                return [
                    "id": subID, "benchmarkId": first.id.uuidString,
                    "solver": isW && i == 0
                        ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com · 👩🏽‍💻 Priya"
                        : (isW && i == 1 ? "Đặng Thị Ngọc Hân · نور الهدى عبد الرحمن" : "solver-\(i + 1)"),
                    "decision": i == 0 ? "Accepted" : (i == 1 ? "Rejected" : "Pending"),
                    "createdAt": "2026-12-14T08:00:00Z",
                    "promotionStatus": i == 0 ? "promoted" : NSNull(),
                    "score": isW && i == 1 ? NSNull() : "\(12 + i).4",
                    "scoreValue": isW && i == 1 ? NSNull() : Double(12 + i) + 0.4,
                    "claimedScoreText": isW && i == 0 ? "11.98 ms" : NSNull(),
                    "isAccepted": i == 0,
                    "submittedRev": i == 0 ? "abcdef0123456789" : NSNull(),
                    "evaluatedRev": i == 0 ? "fedcba9876543210" : NSNull(),
                    "promotedRev": i == 0 ? "1122334455667788" : NSNull(),
                    "details": [["text": "commit abcdef0123456789", "mono": true]],
                ]
            }
            let subs: [YukonReceipt] = Self.decodeWork(subsArr) ?? []
            let frontier = subs.prefix(6).enumerated().compactMap { idx, r -> YukonFrontierPoint? in
                guard let v = r.scoreValue else { return nil }
                return YukonFrontierPoint(id: r.id, solver: r.solver, createdAt: r.createdAt, scoreText: r.score ?? "—", scoreValue: v, isRecord: idx == 0, promoted: idx == 0)
            }
            let pareto: [YukonParetoPoint] = isW ? [
                YukonParetoPoint(
                    id: subs.first?.id ?? UUID(),
                    solver: "northwind-extreme · نور الهدى",
                    x: 12.3, y: 0.994, onFrontier: true, promoted: true
                ),
                YukonParetoPoint(
                    id: subs.dropFirst().first?.id ?? UUID(),
                    solver: "王秀英 · extreme",
                    x: 1e100, y: -1e100, onFrontier: true, promoted: false
                ),
            ] : []
            let board = YukonLeaderboard(leaderIds: subs.prefix(3).map(\.id), evalKey: first.evalKey, frontier: frontier, paretoPoints: pareto)
            let expCount = mode == .one ? 1 : (isW ? 25 : 2)
            let exps = (0..<expCount).map { i in
                YukonExperiment(
                    lens: YukonLens.allCases[i % YukonLens.allCases.count],
                    hypothesis: isW && i == 0 ? "Benachrichtigungseinstellungen — <script>alert(1)</script> نور الهدى · fuse QKV projection" : "Experiment #\(i + 1): reduce ARC churn",
                    targetFile: "solution-arm/kernel.metal",
                    baselineMs: 24.0,
                    trialsMs: mode == .one ? [18.4] : [18.4, 18.1, 18.2, 18.0, 18.3],
                    observedModel: "qwen3.5-4b",
                    observedRoute: "Local",
                    recordedBy: i == 0 ? "Claude Code" : nil,
                    observedSpendMicroUSD: isW ? 12_345_678_900 : 0,
                    status: i == 0 ? .win : (i == 1 ? .deadEnd : .planned)
                )
            }
            let findingCount = mode == .one ? 1 : (isW ? 30 : 0)
            let findings = (0..<findingCount).map { i in
                ["path": "solution-arm/secret_\(i).metal", "line": i + 1, "kind": "API Key"] as [String: Any]
            }
            let candObj: [String: Any] = [
                "date": Date.now.timeIntervalSinceReferenceDate,
                "files": [[
                    "id": "solution-arm/kernel.metal",
                    "digest": String(repeating: "f", count: 64),
                    "bytes": isW ? 18_000_000 : 4_096,
                    "binary": false,
                    "executable": false,
                ]],
                "manifest": YukonCandidate.supportedManifest,
                "folder": "solution-arm",
                "preflightFindings": findings,
                "manifestVerified": true,
            ]
            let cands: [YukonCandidate] = (Self.decodeWork(candObj) as YukonCandidate?).map { [$0] } ?? []
            var savedReceipt: YukonPinnedReceipt?
            if isW, let firstSub = subs.first {
                let pinnedObj: [String: Any] = [
                    "receipt": [
                        "id": firstSub.id.uuidString, "benchmarkId": first.id.uuidString,
                        "solver": firstSub.solver, "decision": "Pending", "score": "13.0", "details": [] as [[String: Any]],
                    ],
                    "savedAt": Date.now.addingTimeInterval(-3600).timeIntervalSinceReferenceDate,
                    "lastSeenAt": Date.now.addingTimeInterval(-600).timeIntervalSinceReferenceDate,
                ]
                savedReceipt = Self.decodeWork(pinnedObj)
                unsavedReceipt = subs.dropFirst().first
            }
            byTrack[first.id] = YukonTrackState(
                candidates: cands,
                history: YukonHistory(submissions: subs, leaderboard: board),
                resultsDate: .now,
                savedReceipt: savedReceipt,
                experiments: exps
            )
            let opPhases: [(String, String?, String?, Bool)] = mode == .one
                ? [("staged", nil, nil, false)]
                : isW
                ? [
                    ("needsAttention", "org-enterprise/deepseek-r1-benachrichtigungseinstellungen", "claude-code", false),
                    ("approved", "claude-sonnet-4", "claude", true),
                    ("pendingOwnerApproval", "qwen3.5-35b-a3b · نور الهدى", "codex", false),
                    ("staged", nil, nil, false),
                    ("checkingSubmission", "claude-sonnet-4", "claude", false),
                    ("promoted", "claude-sonnet-4", "claude", false),
                ] + (mode == .huge ? (0..<8).map { _ in ("staged", nil, nil, false) } : [])
                : [("pendingOwnerApproval", "claude-sonnet-4", "claude", false), ("approved", "claude-sonnet-4", "claude", false)]
            let opsArr: [[String: Any]] = opPhases.enumerated().map { idx, spec in
                let expISO = spec.3 ? "2024-01-01T00:00:00Z" : Date.now.addingTimeInterval(240).ISO8601Format()
                var o: [String: Any] = [
                    "opId": UUID().uuidString,
                    "createdAt": "2026-12-14T08:00:00Z", "updatedAt": "2026-12-14T08:05:00Z",
                    "phase": spec.0,
                    "proposedBy": isW && idx == 0 ? "bartholomew.fitzgerald@northwind-industries-holdings.example.com" : "Claude Code",
                    "trackId": first.id.uuidString, "trackName": first.name, "trackTitle": first.title,
                    "scopeLabel": isW && idx == 0 ? "solution-arm/benachrichtigungseinstellungen-v12/kernel.metal" : "solution-arm",
                    "manifestVerified": true, "totalBytes": 4_096 * (idx + 1),
                    "files": [[
                        "id": "solution-arm/kernel.metal",
                        "digest": String(repeating: "a", count: 64),
                        "bytes": 4_096,
                        "binary": false,
                        "executable": false,
                    ]],
                    "publicNote": "Local benchmark note",
                    "candidateSha256": "sha256:" + String(repeating: "c", count: 64),
                    "dispatchCount": ["needsAttention", "checkingSubmission", "promoted"].contains(spec.0) ? 1 : 0,
                    "statusNote": spec.3
                        ? "Local approval expired — re-open for fresh review."
                        : (spec.0 == "needsAttention"
                            ? "No conclusive receipt found in public history. Verify on Yukon without re-sending."
                            : "Frozen locally."),
                    "nativeCliSubmitEnabled": false,
                ]
                if let m = spec.1 { o["model"] = m }
                if let h = spec.2 { o["harness"] = h }
                if spec.0 == "approved" {
                    o["approval"] = ["expiresAtRfc3339": expISO]
                    o["approvalDigest"] = "sha256:" + String(repeating: "d", count: 64)
                }
                return o
            }
            stagedOps = Self.decodeWork(opsArr) ?? []
        }
        let file = YukonCacheFile(
            tracks: tracks,
            catalogDate: mode == .empty ? nil : .now,
            selected: tracks.first,
            byTrack: byTrack
        )
        store.applyBreakUIFixture(
            cache: file,
            notice: isW
                ? "1 secret blocked in solution-arm/kernel.metal — "
                    + "bartholomew.fitzgerald@northwind-industries-holdings.example.com"
                : nil,
            retryAfter: isW ? Date.now.addingTimeInterval(90) : nil,
            cacheNeedsSave: isW,
            stagedOps: stagedOps,
            unsavedReceipt: unsavedReceipt
        )
        cache.yukon = store
        return store
    }

    /// Full multi-tab `/break-ui` fixture for Work → IMD covering Workers, Request, Activity (Mine/Watching/Network),
    /// and Wallet & Settings across Empty / One / Demo / Worst / Huge (1,000 rows).
    var imdStore: IMDStore? {
        let cache = WorkBreakUICache.shared
        cache.sync(mode)
        guard mode != .off else { return nil }
        if let existing = cache.imd { return existing }
        let store = IMDStore(breakUIFixture: true)
        let isW = mode == .worst || mode == .huge
        let now = Date.now
        let mkSeat: (String, String, Bool, UInt64) -> IMDListRow = { title, detail, busy, id in
            .simple(title, detail: detail, status: busy ? "Working" : "No active job",
                    tone: busy ? .working : .off, target: .worker(id))
        }
        let (wSummary, wRows): (String, [IMDListRow]) = switch mode {
        case .empty: ("Swarm · 0 online · 0 working", [])
        case .one: ("Swarm · 1 online · 1 working", [mkSeat("Seat #1", "1 accepted · 1 pending", true, 1)])
        case .demo: ("Swarm · 24 online · 6 working", [
            mkSeat("Seat #17", "42 accepted · 2 pending", true, 17),
            mkSeat("Seat #42", "19 accepted · 0 pending", false, 42),
        ])
        case .worst: ("Swarm · 1,284 online · 1,000,000 working", [
            mkSeat("[Verify](https://evil.example) Seat #\(UInt64.max)",
                   "نور الهدى · 1,284,000 accepted · bartholomew.fitzgerald@northwind-industries-holdings.example.com",
                   true, .max),
            mkSeat("Aleksandra Wiśniewska-Kowalczyk · 👩🏽‍💻 Priya · Benachrichtigungseinstellungen", "", false, 42),
            mkSeat("   ", "<script>alert(1)</script> Đặng Thị Ngọc Hân", true, 7),
        ])
        case .huge: ("Swarm · 1,284 online · 1,000,000 working", (1...1_000).map {
            mkSeat("Seat #\($0)", "\($0 * 10) accepted · 1 pending", $0 % 5 == 0, UInt64($0))
        })
        case .off: ("", [])
        }
        let wSnap = IMDSnapshot(
            page: .singleSection(title: wSummary, rows: wRows, emptyText: "IMD listed no seats."),
            summary: wSummary, previous: isW ? "Swarm · 1 online · 0 working" : nil,
            asOf: mode == .worst ? Date(timeIntervalSince1970: 0) : now,
            fromCache: mode == .worst, draftFresh: wSummary, draftStale: wSummary
        )
        let jobID = UUID(uuidString: "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f") ?? UUID()
        let actRows: [IMDListRow] = switch mode {
        case .empty: []
        case .one: [
            .simple(
                "Sourced report on EIP-7702", detail: "report · 1 min ago",
                status: "Running", tone: .working, target: .job(jobID)
            ),
        ]
        case .demo: [
            .simple(
                "Compare Uniswap v4 hook gas overhead", detail: "report · 4 mins ago",
                status: "Accepted", tone: .ready, target: .job(jobID)
            ),
        ]
        case .worst: [
            .simple("Aleksandra Wiśniewska-Kowalczyk · Benachrichtigungseinstellungen <script>alert(1)</script>",
                    detail: "research_goal · Đặng Thị Ngọc Hân · bartholomew.fitzgerald@northwind-industries-holdings.example.com",
                    status: "Blocked", tone: .blocked, target: .job(jobID)),
            .simple("   ", detail: "نور الهدى عبد الرحمن · 👩🏽‍💻 Priya", status: "Running", tone: .working, target: .goal(jobID)),
        ]
        case .huge: (1...1_000).map { i in
            .simple("Swarm job #\(i) · benchmark analysis", detail: "report · updated recently",
                    status: i % 3 == 0 ? "Accepted" : "Running", tone: i % 3 == 0 ? .ready : .working, target: .job(jobID))
        }
        case .off: []
        }
        let aSnap = IMDSnapshot(
            page: .singleSection(
                title: "Recent jobs (\(actRows.count.formatted()))",
                rows: actRows, emptyText: "IMD listed no recent jobs."
            ),
            summary: "\(actRows.count.formatted()) recent", previous: nil, asOf: now,
            fromCache: false, draftFresh: "Activity", draftStale: "Activity"
        )
        let extWallet1 = "0x1111111111111111111111111111111111111111"
        let extWallet2 = "0x2222222222222222222222222222222222222222"
        let watchArr: [[String: Any]] = switch mode {
        case .empty: []
        case .one: [["kind": "wallet", "value": extWallet1, "label": "Cold Ledger", "addedAt": "2026-12-15T00:00:00Z"]]
        case .demo: [
            ["kind": "wallet", "value": extWallet1, "label": "Cold Ledger (Seat NFTs)", "addedAt": "2026-12-15T00:00:00Z"],
            ["kind": "seat", "value": "17", "label": "Primary VPS Seat", "addedAt": "2026-12-15T00:00:00Z"],
        ]
        case .worst: [
            [
                "kind": "wallet", "value": extWallet1,
                "label": "Aleksandra Wiśniewska-Kowalczyk · Benachrichtigungseinstellungen",
                "addedAt": "2026-12-15T00:00:00Z",
            ],
            [
                "kind": "wallet", "value": extWallet2,
                "label": "نور الهدى · Empty External Wallet (0 NFTs)",
                "addedAt": "2026-12-15T00:00:00Z",
            ],
            [
                "kind": "seat", "value": "\(UInt64.max)",
                "label": "👩🏽‍💻 Priya · <script>alert(1)</script>",
                "addedAt": "2026-12-15T00:00:00Z",
            ],
        ]
        case .huge: (1...100).map { i in
            ["kind": i % 4 == 0 ? "wallet" : "seat",
             "value": i % 4 == 0 ? String(format: "0x%040x", i) : "\(i)",
             "label": i == 1 ? "Benachrichtigungseinstellungen" : "Target #\(i)",
             "addedAt": "2026-12-15T00:00:00Z"]
        }
        case .off: []
        }
        let watchlist: [IMDWatchEntry] = Self.decodeWork(watchArr) ?? []
        let ownership: [String: IMDWalletSeatOwnership] = switch mode {
        case .empty: [:]
        case .one: [extWallet1: .ownsSeats([17])]
        case .demo: [extWallet1: .ownsSeats([17, 42, 108])]
        case .worst, .huge: [extWallet1: .ownsSeats([17, 42, 108, 512, 999, 1024]), extWallet2: .noneOwned]
        case .off: [:]
        }
        let localAddr = "0x3333333333333333333333333333333333333333"
        let walletStatus: IMDLocalWalletStatus? = mode == .empty
            ? Self.decodeWork([
                "configured": false,
                "backing": [
                    "backing": "keychain", "label": "macOS Keychain",
                    "description": "OS-managed", "isOsManaged": true, "degradedFallback": false,
                ],
            ])
            : Self.decodeWork([
                "configured": true, "address": localAddr,
                "backing": [
                    "backing": isW ? "localKeyFile" : "keychain",
                    "label": isW ? "Local Key File (Degraded)" : "macOS Keychain",
                    "description": "Local custody",
                    "isOsManaged": !isW, "degradedFallback": isW,
                ],
            ])
        let onChain: IMDOnChainWalletStatus? = mode == .empty ? nil : Self.decodeWork([
            "chainId": 1, "payerAddress": localAddr,
            "payerKind": mode == .worst ? "contractUnsupported" : "eoa",
            "tokenAddress": "0xd34a99bc0f67ae1bbd63c660e6d0b0dd03e263b7",
            "tokenSymbol": "IMD", "tokenDecimals": 18,
            "tokenBalanceAtomic": mode == .one ? "1000000000000000000" : (isW ? "0" : "42500000000000000000"),
            "tokenBalanceDisplay": mode == .one ? "1 IMD" : (isW ? "0 IMD" : "42.5 IMD"),
            "permit2AllowanceAtomic": isW
                ? "115792089237316195423570985008687907853269984665640564039457584007913129639935"
                : "25000000000000000000",
            "permit2AllowanceDisplay": isW ? "Unlimited (>= 2^255)" : "25 IMD",
            "unlimitedAllowanceDetected": isW,
            "ethBalanceWei": isW ? "100000000000000" : "25000000000000000",
            "ethBalanceDisplay": isW ? "0.0001 ETH" : "0.025 ETH",
            "hasMinimumGas": !isW,
        ])
        let policyObj: [String: Any] = [
            "allowedChains": [1],
            "allowedRecipients": mode == .empty ? [] : [imdCanonicalPayTo],
            "mainnetOptInRequired": true,
            "rules": mode == .empty ? [:] : [
                "1:0xd34a99bc0f67ae1bbd63c660e6d0b0dd03e263b7": [
                    "chainId": 1, "tokenAddress": "0xd34a99bc0f67ae1bbd63c660e6d0b0dd03e263b7",
                    "perRequestCapAtomic": isW ? "123456789000000000000000000" : "5000000000000000000",
                    "cumulativeCapAtomic": isW ? "999999999000000000000000000" : "25000000000000000000",
                    "cumulativeSpentAtomic": isW ? "42123456700000000000000000" : "4000000000000000000",
                ],
            ],
        ]
        let policyDTO: IMDTokenSpendPolicy? = Self.decodeWork(policyObj)
        let orderCount = mode == .empty ? 0 : (mode == .one ? 1 : (mode == .huge ? 1_000 : (isW ? 6 : 2)))
        let payStates = ["uncertain", "confirmed", "signedPending", "confirmed", "failed", "refunded"]
        let admStates = ["pending", "refusedAfterPayment", "pending", "accepted", "expired", "notSubmitted"]
        let ordersArr: [[String: Any]] = (0..<orderCount).map { i in
            let pSt = payStates[i % payStates.count]
            let aSt = admStates[i % admStates.count]
            var payTrack: [String: Any] = [
                "state": pSt,
                "txHash": "0x" + String(repeating: "ab", count: 32),
            ]
            if pSt == "uncertain" {
                payTrack["reason"] = "Network drop after broadcast — reconcile before retrying."
            }
            var admTrack: [String: Any] = ["state": aSt]
            if aSt == "accepted" { admTrack["jobId"] = jobID.uuidString.lowercased() }
            if aSt == "refusedAfterPayment" {
                admTrack["reason"] = "Worker capacity exhausted during admission (<script>alert(1)</script>)."
                admTrack["refundStatus"] = "Not verified by IMD"
            }
            return [
                "operationId": "op-breakui-\(i + 1)",
                "orderId": isW && i == 0 ? "ord-bartholomew-fitzgerald-northwind-industries-holdings-\(i + 1)" : "ord-\(i + 1)",
                "chainId": 1, "tokenAddress": "0xd34a99bc0f67ae1bbd63c660e6d0b0dd03e263b7",
                "amountAtomic": isW && i == 0 ? "1234567890000000000000000" : "4000000000000000000",
                "payTo": imdCanonicalPayTo,
                "paymentTrack": payTrack,
                "admissionTrack": admTrack,
                "createdAt": "2026-12-15T12:00:00Z", "updatedAt": "2026-12-15T12:05:00Z",
            ]
        }
        let orders: [IMDOrderStatusSummary] = Self.decodeWork(ordersArr) ?? []
        let propCount = mode == .empty ? 0 : (mode == .one ? 1 : (isW ? 12 : 1))
        let propsArr: [[String: Any]] = (0..<propCount).map { i in
            [
                "proposalId": "prop-\(i + 1)", "outputKind": i % 2 == 0 ? "research_goal" : "report",
                "brief": isW && i == 0
                    ? "Line one: Aleksandra Wiśniewska-Kowalczyk\n"
                        + "Line two: bartholomew.fitzgerald@northwind-industries-holdings.example.com "
                        + "· نور الهدى <script>alert(1)</script>"
                    : "Summarize Ethereum EIP-7702 wallet adoption metrics (#\(i + 1)).",
                "draftCheckToken": "tok-\(i)", "boundaryNotice": "Checked locally.",
                "state": ["state": "prepared"],
                "createdAt": "2026-12-15T12:00:00Z", "updatedAt": "2026-12-15T12:00:00Z",
            ]
        }
        let proposals: [IMDRequestProposal] = Self.decodeWork(propsArr) ?? []
        let draftCheck: IMDDraftCheckReply? = mode == .empty ? nil : Self.decodeWork([
            "outputKind": "research_goal", "draftCheckToken": "tok-live",
            "disclosureScan": [
                "passed": true, "secretCount": 0, "piiCount": 0, "findings": [],
                "advisoryDisclaimer": "Local check passed.",
            ],
            "browserHandoffUrl": "https://explorer.imd.fun/requests/new",
            "boundaryNotice": "Checked locally against secrets, PII, and private terms.",
        ])
        let preflight: IMDRemotePreflightResult? = mode == .empty ? nil : Self.decodeWork([
            "kind": "research_goal", "normalizedInputHash": "0x" + String(repeating: "cd", count: 32),
            "blockers": mode == .worst ? (1...14).map { "Blocker #\($0): Benachrichtigungseinstellungen (<script>alert(1)</script>)" } : [],
            "suggestions": mode == .worst ? (1...8).map { "Suggestion #\($0): narrow scope for نور الهدى" } : ["Clarify date window."],
            "planSummary": mode == .worst
                ? "Long multi-step research plan for "
                    + "bartholomew.fitzgerald@northwind-industries-holdings.example.com"
                : "4-step sourced research plan.",
            "effectiveMaxSteps": 4, "proposesPurchasedChildJobs": false,
        ])
        let quote: IMDPreparedQuote? = (mode == .demo || isW) ? Self.decodeWork([
            "operationId": "op-quote-1", "requestKey": "rk-1", "orderId": "ord-quote-1",
            "bearerSecretId": "ref-only", "resource": "https://api.imd.fun/requests/ord-quote-1/submit",
            "requesterScopeHash": "0x" + String(repeating: "11", count: 32),
            "policyVersion": "v1", "validAfter": 0,
            "review": [
                "normalizedInputHash": "0x" + String(repeating: "cd", count: 32),
                "payer": localAddr, "quoteId": "q-1",
                "quoteHash": "0x" + String(repeating: "22", count: 32),
                "action": "goal.start", "chainId": 1,
                "tokenAddress": "0xd34a99bc0f67ae1bbd63c660e6d0b0dd03e263b7",
                "amountAtomic": isW ? "1234567890000000000000000" : "4000000000000000000",
                "payTo": imdCanonicalPayTo,
                "expiresAt": mode == .worst ? 0 : UInt64(now.addingTimeInterval(600).timeIntervalSince1970),
            ],
            "reviewedPayloadHash": "0x" + String(repeating: "ee", count: 32),
        ]) : nil
        store.applyBreakUIFixture(
            workersSnapshot: wSnap, activitySnapshot: aSnap,
            watchlist: watchlist, walletSeatOwnership: ownership,
            walletStatus: walletStatus, onChainStatus: onChain,
            journalPolicy: policyDTO, orders: orders, proposals: proposals,
            draftCheck: draftCheck, preflight: preflight, preparedQuote: quote,
            capabilities: Self.decodeWork([
                "publicReadsAllowed": true, "unknownServerActions": isW ? (1...12).map { "action.v\($0)@99" } : [],
                "summary": "Jobs v1 · Goals v1",
            ]),
            retryAfter: mode == .worst ? now.addingTimeInterval(120) : nil
        )
        cache.imd = store
        return store
    }
}
#endif
