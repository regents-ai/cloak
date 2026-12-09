import AppKit
import CloakChat
import CloakDoor
import CloakFFI
import SwiftUI

extension AgentsView {
    @ViewBuilder
    func hermesPrivacySection(line: DoorLine) -> some View {
        let status = hermesStatus
        let profile = activeHermesProfile(status)
        let isProtected = profile?.providerWired == true
        let pill = hermesPill(status: status, profile: profile)

        Section {
            LabeledContent {
                Toggle("Privacy On for Hermes", isOn: Binding(
                    get: { isProtected },
                    set: { setHermesPrivacy(enabled: $0) }
                ))
                .toggleStyle(.switch)
                .labelsHidden()
                .disabled(hermesBusy)
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text(isProtected ? "Privacy On" : "Turn on privacy for Hermes")
                    Text(hermesSubtitle(status: status, profile: profile, line: line))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            if isProtected {
                HStack(spacing: 6) {
                    StatusPill("Prompt cache preserved", .ready)
                    if profile?.contextMcpWired == true { StatusPill("Context MCP", .ready) }
                    if profile?.localAuxEnabled == true { StatusPill("Local aux $0", .ready) }
                    Spacer(minLength: 4)
                    if profile?.contextMcpWired == true {
                        Button("Permissions…") { AppDelegate.current?.showPermissions() }.controlSize(.small)
                    }
                }
            } else if status?.detected != true {
                HStack(spacing: 8) {
                    Text("Works with Hermes Desktop 1.0 and the Hermes CLI.").font(.caption).foregroundStyle(.secondary)
                    Spacer(minLength: 4)
                    Button("Get Hermes…") {
                        if let url = URL(string: "https://hermesagent.com") { NSWorkspace.shared.open(url) }
                    }.controlSize(.small).buttonStyle(.borderless)
                }
            }

            if let hermesNote {
                Text(hermesNote).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let hermesError {
                Text(hermesError).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }

            DisclosureGroup("Options & Cloud Audit", isExpanded: $showHermesOptions) {
                if let profiles = status?.profiles, profiles.count > 1 {
                    SettingsMenuRow("Hermes profile", value: hermesSelectedProfile, selection: $hermesSelectedProfile) {
                        ForEach(profiles) { p in Text(p.isActive ? "\(p.name) (active)" : p.name).tag(p.name) }
                    }
                    .onChange(of: hermesSelectedProfile) { _, _ in syncHermesTogglesFromStatus() }
                }

                LabeledContent {
                    Toggle("Keep background tasks on Local AI ($0)", isOn: $hermesLocalAux)
                        .toggleStyle(.switch).labelsHidden().disabled(hermesBusy)
                        .onChange(of: hermesLocalAux) { _, _ in
                            if isProtected { setHermesPrivacy(enabled: true) }
                        }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Keep background tasks on Local AI ($0)")
                        Text("Routes Hermes context compression & session search to your local model via cloak-local-only.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }

                LabeledContent {
                    Toggle("Permissioned Desktop Vault (MCP)", isOn: $hermesWireMCP)
                        .toggleStyle(.switch).labelsHidden().disabled(hermesBusy)
                        .onChange(of: hermesWireMCP) { _, _ in
                            if isProtected { setHermesPrivacy(enabled: true) }
                        }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Permissioned Desktop Vault (MCP)")
                        Text("Exposes Cloak's localhost Context MCP with per-scope approval prompts. Never exposes wallets or keys.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }

                LabeledContent {
                    Toggle("Share Cloak memory with Hermes", isOn: $settings.localSyncHermesMemory)
                        .toggleStyle(.switch).labelsHidden()
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Share Cloak memory with Hermes")
                        Text("Syncs USER.md and MEMORY.md on this Mac between Cloak and Hermes.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }

                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        Button(hermesAuditing ? "Auditing…" : "Audit Profile for Cloud Migration") {
                            runHermesCloudAudit()
                        }.controlSize(.small).disabled(hermesAuditing)
                        Spacer(minLength: 4)
                        Text("Read-only · skips .env").font(.caption2).foregroundStyle(.secondary)
                    }
                    if let report = hermesAuditReport {
                        HStack(spacing: 6) {
                            Image(systemName: report.clean ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                                .foregroundStyle(report.clean ? .green : .orange)
                            Text(report.summary).font(.caption).foregroundStyle(report.clean ? Color.secondary : .orange)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        ForEach(report.findings.prefix(6)) { finding in
                            Text("• \(finding.relativePath): \(finding.detail)")
                                .font(.caption2).foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
            }
        } header: {
            HStack(spacing: 8) {
                Text("Hermes Agent 1.0")
                StatusPill(pill.text, pill.tone)
                InfoButton(
                    "About Hermes Privacy",
                    note: "Protects local Hermes Desktop & CLI traffic through CloakDoor (Secret Tripwire, prompt-cache-safe session PII shielding, Tor, and spend caps) with a reversible backup of ~/.hermes/config.yaml. Remote Hermes Cloud inference runs on Nous servers — use the Cloud Migration Audit before migrating a profile."
                )
            }
        } footer: {
            Text("One switch writes a reversible Cloak provider into Hermes config.yaml and installs the native provider plugin. Turning it off restores your previous model and settings.")
        }
    }

    func refreshHermesState() async {
        let openAIBase = door.address, mcpURL = door.contextMCPURL
        let homePath = FileManager.default.homeDirectoryForCurrentUser.path
        let fetched = await Task.detached(priority: .utility) {
            try? CloakFFI.hermesStatus(home: homePath, openAIBaseURL: openAIBase, contextMCPURL: mcpURL)
        }.value
        hermesStatus = fetched
        if let fetched {
            if !fetched.profiles.contains(where: { $0.name == hermesSelectedProfile }) {
                hermesSelectedProfile = fetched.activeProfile
            }
            syncHermesTogglesFromStatus()
        }
    }

    private func activeHermesProfile(_ status: HermesInstallationStatusDTO?) -> HermesProfileStatusDTO? {
        guard let status else { return nil }
        return status.profiles.first(where: { $0.name == hermesSelectedProfile })
            ?? status.profiles.first(where: { $0.isActive })
            ?? status.profiles.first
    }

    private func syncHermesTogglesFromStatus() {
        guard let prof = activeHermesProfile(hermesStatus) else { return }
        if prof.providerWired {
            hermesLocalAux = prof.localAuxEnabled
            hermesWireMCP = prof.contextMcpWired
        }
    }

    private func hermesPill(status: HermesInstallationStatusDTO?, profile: HermesProfileStatusDTO?) -> (text: String, tone: Tone) {
        if hermesBusy { return ("Updating…", .working) }
        if profile?.providerWired == true { return ("Protected", .ready) }
        if status?.detected == true { return ("Ready", .off) }
        return ("Not installed", .off)
    }

    private func hermesSubtitle(status: HermesInstallationStatusDTO?, profile: HermesProfileStatusDTO?, line: DoorLine) -> String {
        let surface: String = switch (status?.hasDesktopApp == true, status?.hasCli == true) {
        case (true, true): "Desktop + CLI detected"
        case (true, false): "Hermes Desktop detected"
        case (false, true): "Hermes CLI detected"
        case (false, false): status?.detected == true ? "Hermes config detected" : "Not detected yet (writes ~/.hermes/config.yaml)"
        }
        let profName = profile?.name ?? hermesSelectedProfile
        let rail = line == .open ? "CloakDoor :\(settings.doorPort)" : "Start Cloak to open :\(settings.doorPort)"
        return "\(surface) · Profile: \(profName) · \(rail)"
    }

    private func setHermesPrivacy(enabled: Bool) {
        hermesBusy = true; hermesError = nil; hermesNote = nil
        let targetProfile = hermesSelectedProfile
        let localAux = hermesLocalAux, wireMCP = hermesWireMCP
        let baseURL = door.baseURL, openAIBase = door.address, mcpURL = door.contextMCPURL
        let homePath = FileManager.default.homeDirectoryForCurrentUser.path
        Task { @MainActor in
            defer { hermesBusy = false }
            do {
                if enabled {
                    let apiKey: String
                    if let existingKey = AgentAutoWirer.wiredAPIKey(toolID: "hermes"),
                       door.apps.contains(where: { $0.matches(apiKey: existingKey) }) {
                        apiKey = existingKey
                    } else {
                        if let stale = door.apps.first(where: { $0.name == "Hermes" }) { door.remove(stale.id) }
                        guard let fresh = await door.add("Hermes") else {
                            hermesError = door.problem ?? "Couldn't create a Cloak API key for Hermes."
                            return
                        }
                        apiKey = fresh
                    }
                    let opts = HermesWireOptionsDTO(
                        profileName: targetProfile,
                        switchActiveModel: true,
                        wireContextMcp: wireMCP,
                        localAuxEnabled: localAux,
                        installPlugin: true
                    )
                    let outcome = try await Task.detached(priority: .userInitiated) {
                        try CloakFFI.wireHermes(options: opts, apiKey: apiKey, baseURL: baseURL, openAIBaseURL: openAIBase, contextMCPURL: mcpURL, home: homePath)
                    }.value
                    hermesNote = "Protected Hermes (\(outcome.profileName)) — open Hermes Desktop or run `hermes`."
                } else {
                    _ = try await Task.detached(priority: .userInitiated) {
                        try CloakFFI.unwireHermes(profileName: targetProfile, home: homePath)
                    }.value
                    if let existing = door.apps.first(where: { $0.name == "Hermes" }) { door.remove(existing.id) }
                    hermesNote = "Restored previous Hermes config for profile \(targetProfile)."
                }
                await refreshHermesState()
                await refreshDetectedTools()
            } catch {
                hermesError = "Hermes update failed: \(error.localizedDescription)"
            }
        }
    }

    private func runHermesCloudAudit() {
        hermesAuditing = true; hermesError = nil
        let targetProfile = hermesSelectedProfile
        let homePath = FileManager.default.homeDirectoryForCurrentUser.path
        Task { @MainActor in
            defer { hermesAuditing = false }
            do {
                hermesAuditReport = try await Task.detached(priority: .userInitiated) {
                    try CloakFFI.auditHermesCloudMigration(profileName: targetProfile, home: homePath)
                }.value
            } catch {
                hermesError = "Cloud audit failed: \(error.localizedDescription)"
            }
        }
    }
}
