import CloakChat
import CloakControl
import CloakDarkbloom
@testable import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import Testing

@Suite
@MainActor
struct UpgradeSuiteTests {
    @Test func localServerDiscoveryEnforcesLoopbackOnlyAndRanksByRecencyAndQuality() async throws {
        #expect(LocalServerDiscovery.isLoopback(URL(string: "http://127.0.0.1:1234")!))
        #expect(LocalServerDiscovery.isLoopback(URL(string: "http://localhost:11234")!))
        #expect(LocalServerDiscovery.isLoopback(URL(string: "http://[::1]:11434")!))
        #expect(!LocalServerDiscovery.isLoopback(URL(string: "https://127.0.0.1:1234")!))
        #expect(!LocalServerDiscovery.isLoopback(URL(string: "http://192.168.1.50:1234")!))
        #expect(!LocalServerDiscovery.isLoopback(URL(string: "http://0.0.0.0:11434")!))
        #expect(!LocalServerDiscovery.isLoopback(URL(string: "https://api.openai.com")!))
        await #expect(throws: LocalServerDiscovery.DiscoveryError.self) {
            _ = try await LocalServerDiscovery.complete(baseURL: URL(string: "https://api.openai.com")!, modelID: "gpt-4o", body: Data("{}".utf8))
        }
        let payload = Data(#"{"object":"list","data":[{"id":"text-embedding-nomic-v1.5"},{"id":"bge-reranker-large"},{"id":"meta/llama-3.3-8b-instruct"},{"id":"qwen/qwen3-4b-instruct"},{"id":"mlx-community/Qwen3.6-35B-A3B-4bit"},{"id":"thinkymachines/Inkling-2-Mini-JANGH2"}]}"#.utf8)
        let parsed = LocalServerDiscovery.parseModels(data: payload, kind: .mlxServe, baseURL: URL(string: "http://127.0.0.1:11234")!)
        #expect(parsed.count == 4)
        #expect(parsed.map(\.modelID) == ["thinkymachines/Inkling-2-Mini-JANGH2", "mlx-community/Qwen3.6-35B-A3B-4bit", "qwen/qwen3-4b-instruct", "meta/llama-3.3-8b-instruct"])
    }

    @Test func smartPrivateRouterSelectsBestReadyRailWithoutSilentFallback() {
        let allReady = PrivateCloudAvailability(nearReady: true, veniceReady: true, boundlessReady: true, zkapiReady: true)
        #expect(SmartPrivateRouter.resolve(preset: .fast, availability: allReady).rail == .near)
        #expect(SmartPrivateRouter.resolve(preset: .coding, availability: allReady).rail == .near)
        #expect(SmartPrivateRouter.resolve(preset: .reasoning, availability: allReady).rail == .zkapi)
        let onlyVenice = PrivateCloudAvailability(veniceReady: true)
        for preset in SmartPrivatePreset.allCases {
            let decision = SmartPrivateRouter.resolve(preset: preset, availability: onlyVenice)
            #expect(decision.ready == true)
            #expect(decision.rail == .venice)
        }
        let veniceAndBoundless = PrivateCloudAvailability(veniceReady: true, boundlessReady: true)
        #expect(SmartPrivateRouter.resolve(preset: .fast, availability: veniceAndBoundless).rail == .venice)
        #expect(SmartPrivateRouter.resolve(preset: .coding, availability: veniceAndBoundless).rail == .boundless)
        let unfundedFast = SmartPrivateRouter.resolve(preset: .fast, availability: PrivateCloudAvailability())
        #expect(unfundedFast.ready == false)
        #expect(unfundedFast.rail == .venice)
        #expect(unfundedFast.summary.contains("Add funds"))
    }

    @Test func servingQoSEvaluatesThermalBatteryQuietHoursAndEarnToSpend() {
        let p = ServingQoSPolicy.default
        #expect(ServingQoS.evaluate(policy: p, condition: .init(onBattery: false, thermal: .fair, hour: 14)) == .allow)
        #expect(ServingQoS.evaluate(policy: p, condition: .init(onBattery: true, thermal: .serious, hour: 14)) == .pause(reason: .highThermal))
        #expect(ServingQoS.evaluate(policy: p, condition: .init(onBattery: true, thermal: .nominal, hour: 14)) == .pause(reason: .onBattery))
        #expect(ServingQoS.evaluate(policy: p, condition: .init(onBattery: false, lowPowerMode: true, thermal: .nominal, hour: 14)) == .pause(reason: .lowPowerMode))
        #expect(ServingQoS.evaluate(policy: p, condition: .init(onBattery: true, lowPowerMode: true, thermal: .nominal, hour: 14)) == .pause(reason: .onBattery))
        #expect(ServingQoS.evaluate(policy: ServingQoSPolicy(pauseOnBattery: false, pauseOnHighThermal: true), condition: .init(onBattery: false, lowPowerMode: true, thermal: .nominal, hour: 14)) == .allow)
        let workHours = ServingQoSPolicy(pauseOnBattery: false, pauseOnHighThermal: false, quietHoursEnabled: true, quietStartHour: 9, quietEndHour: 18)
        #expect(ServingQoS.evaluate(policy: workHours, condition: .init(onBattery: false, thermal: .nominal, hour: 9)) == .pause(reason: .quietHours(start: 9, end: 18)))
        #expect(ServingQoS.evaluate(policy: workHours, condition: .init(onBattery: false, thermal: .nominal, hour: 18)) == .allow)
        #expect(ServingQoS.isInQuietHours(hour: 22, start: 22, end: 7))
        #expect(ServingQoS.isInQuietHours(hour: 2, start: 22, end: 7))
        #expect(ServingQoS.isInQuietHours(hour: 6, start: 22, end: 7))
        #expect(!ServingQoS.isInQuietHours(hour: 7, start: 22, end: 7))
        #expect(!ServingQoS.isInQuietHours(hour: 21, start: 22, end: 7))
        #expect(ServingQoS.earnToSpendCaption(microUSD: 0) == nil)
        #expect(ServingQoS.earnToSpendCaption(microUSD: 4_999) == nil)
        #expect(ServingNetworkDescriptor.catalog.map(\.id) == ["darkbloom", "antseed", "gonka"])
        #expect(ServingNetworkDescriptor.catalog.first?.status == .active)
        #expect(ServingNetworkDescriptor.catalog.dropFirst().allSatisfy { $0.status == .evaluating })
    }

    @Test func servingQoSBoundarySchedulingHasZeroTimersUnderDefaultPolicy() {
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(secondsFromGMT: 0)!
        let now = utc.date(from: DateComponents(year: 2026, month: 12, day: 1, hour: 21, minute: 30, second: 0))!
        let defaultCond = ServingHostCondition(onBattery: false, thermal: .nominal, hour: 21, idleSeconds: 10, selectedModelMemoryGB: 20.0)
        #expect(ServingQoS.nextQuietHoursBoundary(policy: .default, after: now, calendar: utc) == nil)
        #expect(ServingQoS.nextScheduledEvaluationDelay(policy: .default, condition: defaultCond, now: now, calendar: utc) == nil)

        let overnight = ServingQoSPolicy(quietHoursEnabled: true, quietStartHour: 22, quietEndHour: 7)
        #expect(ServingQoS.nextQuietHoursBoundary(policy: overnight, after: now, calendar: utc) == utc.date(from: DateComponents(year: 2026, month: 12, day: 1, hour: 22, minute: 0, second: 0)))
        #expect(ServingQoS.nextScheduledEvaluationDelay(policy: overnight, condition: defaultCond, now: now, calendar: utc) == 1801.0)
        let at22 = utc.date(from: DateComponents(year: 2026, month: 12, day: 1, hour: 22, minute: 0, second: 0))!
        #expect(ServingQoS.nextQuietHoursBoundary(policy: overnight, after: at22, calendar: utc) == utc.date(from: DateComponents(year: 2026, month: 12, day: 2, hour: 7, minute: 0, second: 0)))
        let emptyQuiet = ServingQoSPolicy(quietHoursEnabled: true, quietStartHour: 9, quietEndHour: 9)
        #expect(ServingQoS.nextQuietHoursBoundary(policy: emptyQuiet, after: now, calendar: utc) == nil)

        let capped = ServingQoSPolicy(pauseOnBattery: true, pauseOnHighThermal: true, inUseComputePercent: 50, inUseMaxRAMGB: 16, idleComputePercent: 100, idleMaxRAMGB: 28, idleAfterMinutes: 5)
        let activeAC = ServingHostCondition(onBattery: false, thermal: .nominal, hour: 14, idleSeconds: 120, selectedModelMemoryGB: 24.0)
        #expect(ServingQoS.nextScheduledEvaluationDelay(policy: capped, condition: activeAC, now: now, calendar: utc) == 181.0)
        let idleAC = ServingHostCondition(onBattery: false, thermal: .nominal, hour: 14, idleSeconds: 310, selectedModelMemoryGB: 24.0)
        #expect(ServingQoS.nextScheduledEvaluationDelay(policy: capped, condition: idleAC, now: now, calendar: utc) == 30.0)
        let activeBattery = ServingHostCondition(onBattery: true, thermal: .nominal, hour: 14, idleSeconds: 120, selectedModelMemoryGB: 24.0)
        #expect(ServingQoS.nextScheduledEvaluationDelay(policy: capped, condition: activeBattery, now: now, calendar: utc) == nil)
    }

    @Test func servingResourceLimitsEnforceInUseVsIdleRAMAndCLIFlags() {
        #expect(ServingQoS.maxConfigurableRAMGB(totalRAMGB: 16) == 12)
        #expect(ServingQoS.maxConfigurableRAMGB(totalRAMGB: 32) == 28)
        #expect(ServingQoS.maxConfigurableRAMGB(totalRAMGB: 48) == 44)
        #expect(ServingQoS.defaultIdleMaxRAMGB(totalRAMGB: 48) == 40)
        #expect(ServingQoS.defaultInUseMaxRAMGB(totalRAMGB: 48) == 16)
        let capped = ServingQoSPolicy(pauseOnBattery: false, pauseOnHighThermal: false, inUseComputePercent: 50, inUseMaxRAMGB: 16, idleComputePercent: 100, idleMaxRAMGB: 28, idleAfterMinutes: 5)
        #expect(ServingQoS.effectiveIdleRAMBudgetGB(policy: capped, hardwareRoomGB: 36.0) == 28.0)
        #expect(ServingQoS.effectiveIdleRAMBudgetGB(policy: capped, hardwareRoomGB: 20.0) == 20.0)
        #expect(ServingQoS.effectiveIdleRAMBudgetGB(policy: .default, hardwareRoomGB: 36.0) == 36.0)
        #expect(!ServingQoS.shouldServeWhileInUse(policy: .default, modelMemoryGB: 10.0))
        #expect(ServingQoS.shouldServeWhileInUse(policy: capped, modelMemoryGB: 14.0))
        #expect(!ServingQoS.shouldServeWhileInUse(policy: capped, modelMemoryGB: 24.0))
        #expect(ServingQoS.evaluate(policy: capped, condition: .init(onBattery: false, thermal: .nominal, hour: 14, idleSeconds: 30, selectedModelMemoryGB: 24.0)) == .pause(reason: .exceedsInUseRAMLimit(modelGB: 24.0, limitGB: 16)))
        #expect(ServingQoS.evaluate(policy: capped, condition: .init(onBattery: false, thermal: .nominal, hour: 14, idleSeconds: 305, selectedModelMemoryGB: 24.0)) == .allow)
        let allFlags: Set<String> = ["--local", "--local-endpoint", "--me-first", "--no-me-first", "--me-first-idle", "--route", "--bind", "--model"]
        #expect(Darkbloom.startArguments(model: "m1", alsoServe: true) == ["start", "--me-first", "--route", "this-mac", "--bind", "127.0.0.1", "--model", "m1"])
        #expect(Darkbloom.startArguments(model: "m1", alsoServe: true, allowWhileInUse: false, meFirstIdleMinutes: 10, availableFlags: allFlags) == ["start", "--me-first", "--me-first-idle", "10", "--route", "this-mac", "--bind", "127.0.0.1", "--model", "m1"])
        #expect(Darkbloom.startArguments(model: "m1", alsoServe: true, allowWhileInUse: true, meFirstIdleMinutes: 5, availableFlags: allFlags) == ["start", "--local-endpoint", "--no-me-first", "--route", "this-mac", "--bind", "127.0.0.1", "--model", "m1"])
    }

    @Test func doorLocalRouteServesZeroCostCompletionsWithPrivacyShieldAndNoRemoteSpend() async throws {
        let folder = try Self.tempDir("cloak-door-local")
        defer { try? FileManager.default.removeItem(at: folder) }
        final class Recorder: @unchecked Sendable { var localBodies: [String] = [], rewordCalls = 0, payCalls = 0 }
        let recorder = Recorder()
        let door = Self.makeDoor(
            in: folder,
            reword: { texts throws(RewriteStop) in recorder.rewordCalls += 1; return texts },
            queue: PayQueue { _, _ in recorder.payCalls += 1; throw POSIXError(.EIO) },
            macRoute: { .local },
            localModels: { Data(#"{"object":"list","data":[{"id":"inkling-2-mini-jangh2"}]}"#.utf8) },
            localComplete: { body in
                recorder.localBodies.append(String(decoding: body, as: UTF8.self))
                return Data(#"{"id":"chatcmpl-local-1","object":"chat.completion","created":1795750000,"model":"inkling-2-mini-jangh2","choices":[{"index":0,"message":{"role":"assistant","content":"Reviewed [ENTITY_1] locally."},"finish_reason":"stop"}]}"#.utf8)
            },
            privacyPolicy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: ["Mira Vale"]) })
        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let check = await door.verifyConnection()
        #expect(check.ok == true)
        #expect(check.modelCount == 1)
        let pass = try #require(await door.add("Claude Code Local"))

        let secretKey = "sk-ant-" + "api03-abcdefghijklmnopqrstuvwxyz0123456789"
        let blocked = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", auth: "Bearer \(pass)", body: #"{"model":"claude-sonnet-4-6","messages":[{"role":"user","content":"use \#(secretKey)"}]}"#)
        #expect(blocked.status == 400)
        #expect(blocked.body.contains("secret_blocked"))
        #expect(recorder.localBodies.isEmpty)

        let ok = try await Self.httpPost(port: door.port, path: "/v1/messages", auth: pass, useAnthropicHeader: true, body: #"{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":"Summarize Mira Vale notes."}]}"#)
        #expect(ok.status == 200)
        #expect(recorder.rewordCalls == 0)
        #expect(recorder.payCalls == 0)
        #expect(recorder.localBodies.count == 1)
        #expect(recorder.localBodies[0].contains("[ENTITY_1]"))
        #expect(!recorder.localBodies[0].contains("Mira Vale"))
        #expect(ok.body.contains("Reviewed Mira Vale locally."))
        #expect(door.spendSnapshot.spentTodayMicroUSD == 0)
    }

    @Test func projectProfileIsolatesFoldersMergesPrivateTermsAndOverridesDoorModel() throws {
        let profile = ProjectProfile(
            name: "Acme Client Audit", approvedFolders: ["/Users/dev/acme-repo", "/Users/dev/acme-repo", ""],
            privateTerms: "Acme Corp, cedar-relay\nalice.eth", route: .local,
            doorModelOverride: "inkling-2-mini-jangh2", localNotes: "Client audit rules: check ERC-20 overflow paths only.")
        #expect(profile.approvedFolders == ["/Users/dev/acme-repo"])
        #expect(profile.parsedPrivateTerms == ["Acme Corp", "cedar-relay", "alice.eth"])
        #expect(profile.localContextBlock?.contains("[Project Profile: Acme Client Audit]") == true)
        #expect(ProjectProfileResolver.effectiveApprovedFolders(active: profile, globalFolders: ["/Users/dev/personal-notes"]) == ["/Users/dev/acme-repo"])
        #expect(ProjectProfileResolver.effectiveApprovedFolders(active: nil, globalFolders: ["/Users/dev/personal-notes"]) == ["/Users/dev/personal-notes"])
        let parsed = PrivacyShieldPolicy.parsePrivateTerms(ProjectProfileResolver.mergedPrivateTermsRaw(active: profile, globalTermsRaw: "GlobalSecret"))
        #expect(parsed.contains("GlobalSecret"))
        #expect(parsed.contains("Acme Corp"))
        #expect(parsed.contains("cedar-relay"))
        #expect(parsed.contains("alice.eth"))
        #expect(ProjectProfileResolver.effectiveDoorModel(active: profile, globalModel: "qwen/qwen3-coder") == "inkling-2-mini-jangh2")
        #expect(ProjectProfileResolver.effectiveDoorModel(active: nil, globalModel: "qwen/qwen3-coder") == "qwen/qwen3-coder")
        #expect(try JSONDecoder().decode([ProjectProfile].self, from: JSONEncoder().encode([profile])) == [profile])
    }

    @Test func securityProfileEnforcesThreeTierCapabilitiesAndRefusalMessages() throws {
        #expect(!SecurityProfile.localOnly.allowsAnyCloud)
        #expect(!SecurityProfile.localOnly.allowsNear)
        #expect(!SecurityProfile.localOnly.allowsTokenInference)
        #expect(!SecurityProfile.localOnly.allowsZkAPI)
        #expect(!SecurityProfile.localOnly.allowsNetworkServing)
        #expect(!SecurityProfile.localOnly.allowsCloudIntegrations)
        #expect(!SecurityProfile.localOnly.enforcesTorAndCover)
        #expect(SecurityProfile.anonCloud.allowsAnyCloud)
        #expect(SecurityProfile.anonCloud.allowsZkAPI)
        #expect(!SecurityProfile.anonCloud.allowsNear)
        #expect(!SecurityProfile.anonCloud.allowsTokenInference)
        #expect(!SecurityProfile.anonCloud.allowsNetworkServing)
        #expect(!SecurityProfile.anonCloud.allowsCloudIntegrations)
        #expect(SecurityProfile.anonCloud.enforcesTorAndCover)
        #expect(SecurityProfile.anonCloud.enforcesPromptRewriting)
        #expect(SecurityProfile.privateCloud.allowsAnyCloud)
        #expect(SecurityProfile.privateCloud.allowsNear)
        #expect(SecurityProfile.privateCloud.allowsTokenInference)
        #expect(SecurityProfile.privateCloud.allowsZkAPI)
        #expect(SecurityProfile.privateCloud.allowsNetworkServing)
        #expect(SecurityProfile.privateCloud.allowsCloudIntegrations)
        #expect(!SecurityProfile.privateCloud.enforcesTorAndCover)
        #expect(!SecurityProfile.privateCloud.enforcesPromptRewriting)
        #expect(try JSONDecoder().decode([SecurityProfile].self, from: JSONEncoder().encode(SecurityProfile.allCases)) == SecurityProfile.allCases)
    }

    @Test func doorEnforcesSecurityProfileFailClosedWithHTTP403() async throws {
        let folder = try Self.tempDir("cloak-door-profile")
        defer { try? FileManager.default.removeItem(at: folder) }
        final class Recorder: @unchecked Sendable { var rewordCalls = 0, nearCalls = 0, veniceCalls = 0 }
        let recorder = Recorder()
        let door = Self.makeDoor(
            in: folder,
            reword: { texts throws(RewriteStop) in recorder.rewordCalls += 1; return texts },
            macRoute: { .near },
            routeAllowed: { $0 == .local ? nil : SecurityProfile.localOnly.refusalMessage(for: "NEAR AI") },
            nearComplete: { _ in recorder.nearCalls += 1; return Data("{}".utf8) },
            veniceComplete: { _, _ in recorder.veniceCalls += 1; return Data("{}".utf8) })
        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let pass = try #require(await door.add("Blocked Client"))
        let resp = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", auth: "Bearer \(pass)", body: #"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"Hello"}]}"#)
        #expect(resp.status == 403)
        #expect(resp.body.contains("security_profile_blocked"))
        #expect(resp.body.contains("Local only"))
        #expect(recorder.rewordCalls == 0)
        #expect(recorder.nearCalls == 0)
        #expect(recorder.veniceCalls == 0)
    }

    @Test func doorNearRouteServesAnthropicMessagesWithPrivacyShieldAndNoRewrite() async throws {
        let folder = try Self.tempDir("cloak-door-near")
        defer { try? FileManager.default.removeItem(at: folder) }
        final class Recorder: @unchecked Sendable { var nearBodies: [String] = [], rewordCalls = 0 }
        let recorder = Recorder()
        let door = Self.makeDoor(
            in: folder,
            reword: { texts throws(RewriteStop) in recorder.rewordCalls += 1; return texts },
            macRoute: { .near },
            nearModels: { Data(#"{"object":"list","data":[{"id":"Qwen/Qwen3.8-27B","object":"model","owned_by":"near-ai"}]}"#.utf8) },
            nearComplete: { body in
                recorder.nearBodies.append(String(decoding: body, as: UTF8.self))
                return Data(#"{"id":"chatcmpl-near-1","object":"chat.completion","created":1795750100,"model":"Qwen/Qwen3.8-27B","choices":[{"index":0,"message":{"role":"assistant","content":"TEE verified reply for [ENTITY_1]."},"finish_reason":"stop"}]}"#.utf8)
            },
            privacyPolicy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: ["Cedar Vault"]) })
        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let check = await door.verifyConnection()
        #expect(check.ok == true)
        #expect(check.modelCount == 1)
        let pass = try #require(await door.add("Claude Code NEAR"))
        let resp = try await Self.httpPost(port: door.port, path: "/v1/messages", auth: pass, useAnthropicHeader: true, body: #"{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":"Audit Cedar Vault enclave."}]}"#)
        #expect(resp.status == 200)
        #expect(recorder.rewordCalls == 0)
        #expect(recorder.nearBodies.count == 1)
        #expect(recorder.nearBodies[0].contains("Qwen/Qwen3.8-27B"))
        #expect(recorder.nearBodies[0].contains("[ENTITY_1]"))
        #expect(!recorder.nearBodies[0].contains("Cedar Vault"))
        #expect(resp.body.contains("TEE verified reply for Cedar Vault."))
        let nearReceipt = try #require(door.spendSnapshot.recentReceipts.first)
        #expect(nearReceipt.effectiveFundingKind == .accountCredit)
        #expect(nearReceipt.network == nil)
        #expect(nearReceipt.provider == "near")
        #expect(nearReceipt.asset == "NEAR credits")
    }

    @Test func doorVeniceRouteServesCompletionsWithPrivacyShieldRewriterAndBaseUSDCLedger() async throws {
        let folder = try Self.tempDir("cloak-door-venice")
        defer { try? FileManager.default.removeItem(at: folder) }
        final class Recorder: @unchecked Sendable { var veniceBodies: [String] = [], identities: [String] = [], rewordCalls = 0 }
        let recorder = Recorder()
        let door = Self.makeDoor(
            in: folder,
            reword: { texts throws(RewriteStop) in recorder.rewordCalls += 1; return texts.map { "Paraphrased: \($0)" } },
            macRoute: { .venice },
            veniceModels: { Data(#"{"object":"list","data":[{"id":"qwen3-coder-480b","object":"model","owned_by":"venice-ai","pricing":{"input":1.0,"output":3.0}}]}"#.utf8) },
            veniceComplete: { body, identity in
                recorder.veniceBodies.append(String(decoding: body, as: UTF8.self))
                recorder.identities.append(identity)
                return Data(#"{"id":"chatcmpl-venice-1","object":"chat.completion","created":1795750200,"model":"qwen3-coder-480b","choices":[{"index":0,"message":{"role":"assistant","content":"Venice handled [ENTITY_1]."},"finish_reason":"stop"}],"usage":{"prompt_tokens":1000,"completion_tokens":2000}}"#.utf8)
            },
            preferredVeniceModel: { "qwen3-coder-480b" },
            spendLedger: SpendLedger(file: folder.appending(path: "spend.json")),
            spendPolicy: { SpendPolicy(enabled: true, dailyLimitMicroUSD: 1_000_000, perCallLimitMicroUSD: 100_000) },
            requestMaxMicroUSD: { _ in 25_000 },
            privacyPolicy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: ["Helios Corp"]) })
        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let pass = try #require(await door.add("OpenCode Venice"))
        let resp = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", auth: "Bearer \(pass)", body: #"{"model":"claude-sonnet-4-6","messages":[{"role":"user","content":"Check Helios Corp config."}]}"#)
        #expect(resp.status == 200)
        #expect(recorder.rewordCalls == 1)
        #expect(recorder.veniceBodies.count == 1)
        #expect(recorder.identities.count == 1)
        #expect(recorder.veniceBodies[0].contains("qwen3-coder-480b"))
        #expect(recorder.veniceBodies[0].contains("Paraphrased:"))
        #expect(recorder.veniceBodies[0].contains("[ENTITY_1]"))
        #expect(!recorder.veniceBodies[0].contains("Helios Corp"))
        #expect(recorder.veniceBodies[0].contains(#""max_tokens":"#))
        #expect(resp.body.contains("Venice handled Helios Corp."))
        #expect(door.spendSnapshot.spentTodayMicroUSD == 7_000)
        #expect(door.spendSnapshot.recentReceipts.first?.network == .base)
        #expect(door.spendSnapshot.recentReceipts.first?.asset == "USDC")
    }

    @Test func doorSpendGuardEnforcesProtocolCapsUncappedUsageAndNeverReleasesOnParseFailure() async throws {
        let folder = try Self.tempDir("cloak-door-spend-audit")
        defer { try? FileManager.default.removeItem(at: folder) }
        final class StateBox: @unchecked Sendable { var veniceCalls = 0; var replyBody = "" }
        let state = StateBox()
        let door = Self.makeDoor(
            in: folder, macRoute: { .venice },
            veniceModels: { Data(#"{"object":"list","data":[{"id":"expensive-model","pricing":{"input":10.0,"output":30.0}},{"id":"high-cap-model","oaRequestLimitMicroUsd":1000000,"pricing":{"input":1.0,"output":2.0}}]}"#.utf8) },
            veniceComplete: { _, _ in state.veniceCalls += 1; return Data(state.replyBody.utf8) },
            spendLedger: SpendLedger(file: folder.appending(path: "spend.json")),
            spendPolicy: { SpendPolicy(enabled: true, dailyLimitMicroUSD: 1_000_000, perCallLimitMicroUSD: 100_000) },
            requestMaxMicroUSD: { _ in 50_000 })
        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let pass = try #require(await door.add("Budget Client"))

        let tooBig = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", auth: "Bearer \(pass)", body: #"{"model":"expensive-model","max_tokens":10000,"messages":[{"role":"user","content":"Write a book"}]}"#)
        #expect(tooBig.status == 402)
        #expect(tooBig.body.contains("budget_limit_exceeded"))
        #expect(state.veniceCalls == 0)

        let protoCapBlocked = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", auth: "Bearer \(pass)", body: #"{"model":"high-cap-model","max_tokens":100,"messages":[{"role":"user","content":"Hi"}]}"#)
        #expect(protoCapBlocked.status == 402)
        #expect(state.veniceCalls == 0)

        state.replyBody = #"{"id":"chatcmpl-big","object":"chat.completion","created":1795750300,"model":"expensive-model","choices":[{"index":0,"message":{"role":"assistant","content":"Big reply"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5000,"completion_tokens":10000}}"#
        let ok = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", auth: "Bearer \(pass)", body: #"{"model":"expensive-model","max_tokens":2000,"messages":[{"role":"user","content":"Small prompt"}]}"#)
        #expect(ok.status == 200)
        #expect(state.veniceCalls == 1)
        #expect(door.spendSnapshot.spentTodayMicroUSD == 350_000)

        state.replyBody = "not-valid-json-after-payment"
        let badParse = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", auth: "Bearer \(pass)", body: #"{"model":"expensive-model","max_tokens":2000,"messages":[{"role":"user","content":"Trigger bad parse"}]}"#)
        #expect(badParse.status == 502)
        #expect(state.veniceCalls == 2)
        #expect(door.spendSnapshot.recentReceipts.first?.status == .ambiguous)
        #expect(door.spendSnapshot.spentTodayMicroUSD > 350_000)
    }

    @Test func diagnosticReportRedactsBeforeTruncationAndEnforcesLiveTimeout() {
        let rawLine = "\(String(repeating: "x", count: 232)) alice.secret@private-domain.example trailing info"
        let processed = DiagnosticReport.redactAndTruncateLogLines([rawLine], maxLines: 10, maxLineLength: 240)
        #expect(processed.count == 1)
        #expect(!processed[0].contains("alice"))
        #expect(!processed[0].contains("private-domain"))
        #expect(processed[0].contains("<redacted-email>") || processed[0].hasSuffix("…"))

        let start = ContinuousClock.now
        let result = DiagnosticReport.runProcessWithTimeout(executableURL: URL(fileURLWithPath: "/bin/sleep"), arguments: ["10"], timeoutSeconds: 0.25)
        let elapsed = start.duration(to: .now)
        #expect(result.timedOut == true)
        #expect(elapsed < .seconds(2), "Expected timeout abort well under 2s, took \(elapsed)")
    }

    @Test func privacyShieldScans128KBNoisyPayloadQuickly() {
        let noisyLine = String(repeating: "const configValue = computeMetric(alpha, beta, gamma); ", count: 4) + "\n"
        let payload = String(repeating: noisyLine, count: 600)
        let start = ContinuousClock.now
        let findings = PrivacyShield.detectSecrets(in: payload)
        let elapsed = start.duration(to: .now)
        #expect(findings.isEmpty)
        #expect(elapsed < .milliseconds(50), "Expected fast bounded scan on 128 KB payload, took \(elapsed)")
    }

    // MARK: - Helpers

    private static func tempDir(_ prefix: String) throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appending(path: "\(prefix)-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    private static func makeDoor(
        in folder: URL,
        reword: @escaping @Sendable ([String]) async throws(RewriteStop) -> [String] = { texts throws(RewriteStop) in texts },
        queue: PayQueue = PayQueue { _, _ in throw POSIXError(.EIO) },
        macRoute: (@Sendable () -> Door.MacRoute)? = nil,
        routeAllowed: @escaping @Sendable (Door.MacRoute) -> String? = { _ in nil },
        localModels: @escaping @Sendable () async throws -> Data = { Data(#"{"object":"list","data":[{"id":"cloak-local"}]}"#.utf8) },
        localComplete: (@Sendable (Data) async throws -> Data)? = nil,
        nearModels: @escaping @Sendable () async throws -> Data = { Data(#"{"object":"list","data":[{"id":"Qwen/Qwen3.8-27B","object":"model","owned_by":"near-ai"}]}"#.utf8) },
        nearComplete: (@Sendable (Data) async throws -> Data)? = nil,
        veniceModels: (@Sendable () async throws -> Data)? = nil,
        veniceComplete: (@Sendable (Data, String) async throws -> Data)? = nil,
        preferredVeniceModel: @escaping @Sendable () -> String? = { nil },
        spendLedger: SpendLedger = SpendLedger(),
        spendPolicy: @escaping @Sendable () -> SpendPolicy = { .disabled },
        requestMaxMicroUSD: @escaping @Sendable (Payment) -> UInt64 = { _ in 50_000 },
        privacyPolicy: @escaping @Sendable () -> PrivacyShieldPolicy = { .disabled }
    ) -> Door {
        let key = SymmetricKey(size: .bits256)
        return Door(
            file: folder.appending(path: "apps"), wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: reword, queue: queue, exchange: { _, _ in throw POSIXError(.EIO) }, wallet: { nil }, key: { Data() },
                sealing: { key }, macRoute: macRoute, routeAllowed: routeAllowed, localModels: localModels, localComplete: localComplete,
                nearModels: nearModels, nearComplete: nearComplete, veniceModels: veniceModels, veniceComplete: veniceComplete,
                preferredVeniceModel: preferredVeniceModel, spendLedger: spendLedger, spendPolicy: spendPolicy,
                requestMaxMicroUSD: requestMaxMicroUSD, privacyPolicy: privacyPolicy),
            port: { 0 })
    }

    private static func httpPost(port: UInt16, path: String, auth: String, useAnthropicHeader: Bool = false, body: String) async throws -> (status: Int, body: String) {
        var req = URLRequest(url: URL(string: "http://127.0.0.1:\(port)\(path)")!)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.setValue(auth, forHTTPHeaderField: useAnthropicHeader ? "x-api-key" : "Authorization")
        req.httpBody = Data(body.utf8)
        let config = URLSessionConfiguration.ephemeral
        config.connectionProxyDictionary = [:]
        let session = URLSession(configuration: config)
        defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: req)
        return ((response as? HTTPURLResponse)?.statusCode ?? 0, String(decoding: data, as: UTF8.self))
    }
}
