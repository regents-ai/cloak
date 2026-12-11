import CloakChat
import Foundation
import Testing

@Suite("Yukon Runner Guardrails")
struct YukonRunnerTests {
    private func clearCondition(hour: Int = 1) -> YukonHostCondition {
        YukonHostCondition(
            onBattery: false, lowPowerMode: false, thermalState: .nominal, hour: hour,
            cloakDoorOpen: true, spendGuardEnabled: true, secretTripwireEnabled: true,
            securityProfileAllowsCloud: true
        )
    }

    @Test("Fails closed when spend cap, Private Data Mask, Cloak Incognito, or security profile blocks cloud runs")
    func failClosedSafetyGates() {
        let cfg = YukonRunnerConfig(enabled: true, fleetID: "pf_9_lab", lens: .profiler)
        #expect(YukonRunner.evaluate(config: cfg, condition: clearCondition()) == .allow)
        #expect(YukonRunner.evaluate(config: YukonRunnerConfig(enabled: false), condition: clearCondition()) == .blocked(.disabled))

        let noSpend = YukonHostCondition(onBattery: false, hour: 1, cloakDoorOpen: true, spendGuardEnabled: false, secretTripwireEnabled: true, securityProfileAllowsCloud: true)
        #expect(YukonRunner.evaluate(config: cfg, condition: noSpend) == .blocked(.spendCapRequired))

        let noTripwire = YukonHostCondition(onBattery: false, hour: 1, cloakDoorOpen: true, spendGuardEnabled: true, secretTripwireEnabled: false, securityProfileAllowsCloud: true)
        #expect(YukonRunner.evaluate(config: cfg, condition: noTripwire) == .blocked(.secretTripwireRequired))

        let doorClosed = YukonHostCondition(onBattery: false, hour: 1, cloakDoorOpen: false, spendGuardEnabled: true, secretTripwireEnabled: true, securityProfileAllowsCloud: true)
        #expect(YukonRunner.evaluate(config: cfg, condition: doorClosed) == .blocked(.cloakDoorClosed))

        let localOnly = YukonHostCondition(onBattery: false, hour: 1, cloakDoorOpen: true, spendGuardEnabled: true, secretTripwireEnabled: true, securityProfileAllowsCloud: false)
        #expect(YukonRunner.evaluate(config: cfg, condition: localOnly) == .blocked(.securityProfileBlocked))
    }

    @Test("Respects battery, Low Power Mode, thermal throttling, and overnight window boundaries")
    func hardwareAndWindowGates() {
        let cfg = YukonRunnerConfig(enabled: true, overnightOnly: true, windowStartHour: 23, windowEndHour: 7)
        let onBattery = YukonHostCondition(onBattery: true, hour: 2, cloakDoorOpen: true, spendGuardEnabled: true, secretTripwireEnabled: true, securityProfileAllowsCloud: true)
        #expect(YukonRunner.evaluate(config: cfg, condition: onBattery) == .blocked(.onBattery))

        let hot = YukonHostCondition(onBattery: false, thermalState: .serious, hour: 2, cloakDoorOpen: true, spendGuardEnabled: true, secretTripwireEnabled: true, securityProfileAllowsCloud: true)
        #expect(YukonRunner.evaluate(config: cfg, condition: hot) == .blocked(.highThermal))

        #expect(YukonRunner.evaluate(config: cfg, condition: clearCondition(hour: 14)) == .blocked(.outsideWindow(start: 23, end: 7)))
        #expect(YukonRunner.evaluate(config: cfg, condition: clearCondition(hour: 23)) == .allow)
        #expect(YukonRunner.evaluate(config: cfg, condition: clearCondition(hour: 6)) == .allow)
    }

    @Test("Builds Cloak Incognito-routed launch command and atomically validates regents-yukon SKILL.md")
    func launchCommandAndSkillWrite() throws {
        let cfg = YukonRunnerConfig(enabled: true, fleetID: "pf_9_lab", lens: .systems, agentCLI: "claude")
        let cmd = YukonRunner.launchCommand(config: cfg, doorPort: 8742, apiKey: "ck_test_123")
        #expect(cmd.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:8742"))
        #expect(cmd.contains("OPENAI_BASE_URL=http://127.0.0.1:8742/v1"))
        #expect(cmd.contains("regents yukon run --fleet pf_9_lab"))
        #expect(cmd.contains("eigenlabs/mlxfast-inkling2-mini"))

        let tmp = FileManager.default.temporaryDirectory.appending(path: "yukon-skill-test-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tmp) }
        #expect(throws: YukonSkillError.invalidFrontmatter) { try YukonRunner.writeSkill("not a valid skill", home: tmp) }
        let written = try YukonRunner.writeSkill("---\nname: regents-yukon\n---\n# Body\n", home: tmp)
        #expect(written.count == 1)
        #expect(YukonRunner.isSkillInstalled(home: tmp))
    }
}
