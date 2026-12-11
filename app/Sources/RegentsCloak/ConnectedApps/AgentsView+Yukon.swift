import AppKit
import CloakChat
import CloakDoor
import IOKit.ps
import SwiftUI

extension AgentsView {
    @ViewBuilder
    func yukonRunnerSection(line: DoorLine) -> some View {
        let cfg = settings.yukonRunnerConfig
        let condition = currentYukonHostCondition(line: line)
        let decision = YukonRunner.evaluate(config: cfg, condition: condition)
        let pill = yukonPill(decision)

        Section {
            LabeledContent {
                Toggle("Compete on Yukon", isOn: yukonBinding(\.enabled)).toggleStyle(.switch).labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Idle-Mac mlx.fast runner")
                    Text(yukonStatusLine(decision: decision, cfg: cfg))
                        .font(.caption).foregroundStyle(decision == .allow ? Color.secondary : .orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            HStack(spacing: 8) {
                Button(yukonInstallingSkill ? "Installing…" : (yukonSkillInstalled ? "Update regents-yukon Skill" : "Install regents-yukon Skill")) {
                    installYukonSkill()
                }.controlSize(.small).disabled(yukonInstallingSkill)
                if yukonSkillInstalled { StatusPill("Skill installed", .ready) }
                Spacer(minLength: 4)
                CopyButton("Copy Guarded Command", side: 22, concealed: true, text: yukonCommandText(cfg)).disabled(decision != .allow)
                Button("Personal Fleets") {
                    if let url = URL(string: "https://regents.sh/keyfleet/personal") { NSWorkspace.shared.open(url) }
                }.controlSize(.small).buttonStyle(.borderless)
            }

            if let yukonNote {
                Text(yukonNote).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }

            DisclosureGroup("Sprint & Guardrail Options", isExpanded: $showYukonOptions) {
                LabeledContent("Benchmark") {
                    TextField("Benchmark", text: yukonBinding(\.benchmark), prompt: Text(YukonRunnerConfig.defaultBenchmark))
                        .labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospaced()).frame(maxWidth: 260)
                }
                LabeledContent("Keyfleet ID") {
                    TextField("Keyfleet ID", text: yukonBinding(\.fleetID), prompt: Text("pf_... or fleet_tech_classic"))
                        .labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospaced()).frame(maxWidth: 220)
                }
                SettingsMenuRow("Anti-basin lens", value: cfg.lens.title, selection: yukonBinding(\.lens)) {
                    ForEach(YukonLens.allCases) { Text($0.title).tag($0) }
                }
                SettingsMenuRow("Agent CLI", value: cfg.agentCLI, selection: yukonBinding(\.agentCLI)) {
                    ForEach(YukonRunnerConfig.supportedAgents, id: \.self) { Text($0).tag($0) }
                }
                Toggle("Pause on battery or Low Power Mode", isOn: yukonBinding(\.pauseOnBattery))
                Toggle("Pause when Mac is thermally throttled", isOn: yukonBinding(\.pauseOnHighThermal))
                Toggle("Overnight window only (11 PM – 7 AM)", isOn: yukonBinding(\.overnightOnly))
                LabeledContent("CLI tools") {
                    HStack(spacing: 6) {
                        StatusPill(yukonTools.yukonPath != nil ? "yukon ready" : "yukon missing", yukonTools.yukonPath != nil ? .ready : .off)
                        StatusPill(yukonTools.regentsPath != nil ? "regents ready" : "regents missing", yukonTools.regentsPath != nil ? .ready : .off)
                    }
                }
            }
        } header: {
            HStack(spacing: 8) {
                Text("Compete on Yukon")
                StatusPill(pill.text, pill.tone)
                InfoButton("About Yukon Runner", note: "Routes coding-agent benchmark runs through Cloak Incognito (127.0.0.1:\(settings.doorPort)) behind your Daily spend cap, Private Data Mask, and battery/thermal/overnight gates. Requires Cloak's All modes profile.")
            }
        } footer: {
            Text("Fail-closed: never runs when Daily spend cap or Private Data Mask is off. Uses regents-yukon so fleet teammates share ActiveGraph dead_ends.")
        }
    }

    func refreshYukonState() async {
        let (tools, installed) = await Task.detached(priority: .utility) {
            (YukonRunner.detectTools(), YukonRunner.isSkillInstalled())
        }.value
        yukonTools = tools; yukonSkillInstalled = installed
    }

    private func yukonBinding<T>(_ kp: WritableKeyPath<YukonRunnerConfig, T>) -> Binding<T> {
        Binding(get: { settings.yukonRunnerConfig[keyPath: kp] }, set: { var next = settings.yukonRunnerConfig; next[keyPath: kp] = $0; settings.yukonRunnerConfig = next })
    }

    private func currentYukonHostCondition(line: DoorLine) -> YukonHostCondition {
        let onBattery = IOPSGetTimeRemainingEstimate() != kIOPSTimeRemainingUnlimited
        let hour = Calendar.current.component(.hour, from: .now)
        return YukonHostCondition(
            onBattery: onBattery, lowPowerMode: ProcessInfo.processInfo.isLowPowerModeEnabled,
            thermalState: ProcessInfo.processInfo.thermalState, hour: hour,
            cloakDoorOpen: !settings.doorPaused && line == .open,
            spendGuardEnabled: settings.spendGuardEnabled, secretTripwireEnabled: settings.doorBlockSecrets,
            securityProfileAllowsCloud: settings.securityProfile.allowsAnyCloud
        )
    }

    private func yukonPill(_ decision: YukonRunDecision) -> (text: String, tone: Tone) {
        switch decision {
        case .allow: ("Ready", .ready)
        case .blocked(.disabled): ("Off", .off)
        case .blocked(.spendCapRequired), .blocked(.secretTripwireRequired), .blocked(.securityProfileBlocked): ("Blocked", .blocked)
        case .blocked: ("Paused", .attention)
        }
    }

    private func yukonStatusLine(decision: YukonRunDecision, cfg: YukonRunnerConfig) -> String {
        switch decision {
        case .allow: "Guardrails clear · Cloak Incognito :\(settings.doorPort) · \(cfg.lens.title)\(cfg.fleetID.isEmpty ? "" : " · \(cfg.fleetID)")"
        case .blocked(let reason): reason.summary
        }
    }

    private func yukonCommandText(_ cfg: YukonRunnerConfig) -> String {
        let toolID = cfg.agentCLI == "claude" ? "claude-code" : cfg.agentCLI
        let key = AgentAutoWirer.wiredAPIKey(toolID: toolID).flatMap { k in door.apps.contains { $0.matches(apiKey: k) } ? k : nil } ?? "<cloak-app-key>"
        return YukonRunner.launchCommand(config: cfg, doorPort: settings.doorPort, apiKey: key, bundleID: Bundle.main.bundleIdentifier ?? "sh.regents.cloak")
    }

    private func installYukonSkill() {
        yukonInstallingSkill = true; yukonNote = nil
        Task { @MainActor in
            defer { yukonInstallingSkill = false }
            do {
                let paths = try await YukonRunner.installSkill()
                yukonSkillInstalled = true
                yukonNote = "Installed regents-yukon to \(paths.map(\.path).joined(separator: ", "))."
            } catch { yukonNote = error.localizedDescription }
        }
    }
}
