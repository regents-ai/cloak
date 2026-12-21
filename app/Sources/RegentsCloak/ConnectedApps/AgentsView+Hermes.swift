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
        let firewallOn = settings.doorBlockSecrets || settings.doorMaskEntities
        let hermesApp = door.apps.first { $0.name.caseInsensitiveCompare("Hermes") == .orderedSame }
        let pill = hermesPill(
            status: status,
            profile: profile,
            line: line,
            firewallOn: firewallOn,
            hasHermesApp: hermesApp != nil,
            hermesAppPaused: hermesApp?.policy.isPaused == true
        )

        Section {
            SubtitledLabeledToggle(
                isProtected ? "Privacy On" : "Turn on privacy for Hermes",
                toggleLabel: "Privacy On for Hermes",
                subtitle: hermesSubtitle(status: status, profile: profile, line: line),
                isOn: Binding(get: { isProtected }, set: { setHermesPrivacy(enabled: $0) }),
                disabled: hermesBusy
            )

            if isProtected {
                HStack(spacing: 6) {
                    if let liveCache = hermesLiveCacheBadge {
                        CalmStatusLabel(liveCache, .ready)
                    } else if pill.tone == .ready {
                        CalmStatusLabel("Prompt cache preserved", .ready)
                    }
                    if profile?.contextMcpWired == true { CalmStatusLabel("Context MCP", pill.tone == .ready ? .ready : .off, sep: true) }
                    if profile?.localAuxEnabled == true { CalmStatusLabel("Local aux $0", pill.tone == .ready ? .ready : .off, sep: true) }
                    if let activeCount = hermesRemoteMCP?.activeLeases.count, activeCount > 0 {
                        CalmStatusLabel("Remote MCP (\(activeCount))", .ready, sep: true)
                    }
                    Spacer(minLength: 4)
                    if profile?.contextMcpWired == true {
                        Button("Permissions…") { AppDelegate.current?.showPermissions() }.controlSize(.small)
                    }
                }
            } else if status?.detected != true {
                HStack(spacing: 8) {
                    Text("Works with Hermes Desktop 1.0 and the Hermes CLI.").font(.caption).foregroundStyle(.secondary)
                    Spacer(minLength: 4)
                    CloakExternalLink("Get Hermes…", url: URL(string: "https://hermesagent.com")!)
                        .controlSize(.small).buttonStyle(.borderless).disabled(!settings.regentsOnline)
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

                SubtitledLabeledToggle(
                    "Keep background tasks on Local AI ($0)",
                    subtitle: "Routes Hermes context compression & session search to your local model via cloak-local-only.",
                    isOn: Binding(
                        get: { hermesLocalAux },
                        set: { next in
                            hermesLocalAux = next
                            if isProtected { setHermesPrivacy(enabled: true) }
                        }
                    ),
                    disabled: hermesBusy
                )

                SubtitledLabeledToggle(
                    "Permissioned Desktop Vault (MCP)",
                    subtitle: "Exposes Cloak's localhost Context MCP with per-scope approval prompts. Never exposes wallets or keys.",
                    isOn: Binding(
                        get: { hermesWireMCP },
                        set: { next in
                            hermesWireMCP = next
                            if isProtected { setHermesPrivacy(enabled: true) }
                        }
                    ),
                    disabled: hermesBusy
                )

                SubtitledLabeledToggle(
                    "Share Cloak memory with Hermes",
                    subtitle: "Syncs USER.md and MEMORY.md on this Mac between Cloak and Hermes.",
                    isOn: $settings.localSyncHermesMemory
                )

                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        Button(hermesAuditing ? "Auditing…" : "Audit Profile for Cloud Migration") {
                            runHermesCloudAudit()
                        }.controlSize(.small).disabled(hermesAuditing)
                        Button(hermesExportingBundle ? "Exporting…" : "Export Scrubbed Bundle…") {
                            exportHermesCloudBundle()
                        }.controlSize(.small).disabled(hermesExportingBundle)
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
                    if let exp = hermesBundleExport {
                        HStack(spacing: 6) {
                            Image(systemName: "checkmark.seal.fill").foregroundStyle(.green)
                            Text("\(exp.summary) (sha256:\(exp.bundleSha256.prefix(10)))")
                                .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 4)
                            Button("Reveal") { NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: exp.outputDir)]) }
                                .controlSize(.mini).buttonStyle(.borderless)
                        }
                    }
                }

                DisclosureGroup("Remote & Cloud Agent MCP Bridge", isExpanded: $showHermesRemoteMCP) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Issues a short-lived, MCP-only token (`cloak-rmcp-…`) for ANY remote or cloud agent (Hermes Cloud, Cloud Codex, Cloud Claude, or a VPS harness) over SSH reverse tunnel or Tailscale Serve. Cannot call LLM/billing endpoints or read host paths; every call prompts Permission Center and scrubs secrets before leaving this Mac.")
                            .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        if let blocked = hermesRemoteMCP?.blockedReason {
                            Label(blocked, systemImage: "lock.fill").font(.caption).foregroundStyle(.orange)
                        } else {
                            HStack(spacing: 8) {
                                TextField("Agent label", text: $hermesRemoteLabel, prompt: Text("Cloud Agent (e.g. Cloud Codex, Hermes Cloud)")).labelsHidden().textFieldStyle(.roundedBorder).frame(maxWidth: 220)
                                Picker("Expiry", selection: $hermesRemoteTTLMinutes) {
                                    Text("15 min").tag(UInt32(15)); Text("1 hour").tag(UInt32(60)); Text("4 hours").tag(UInt32(240))
                                }.pickerStyle(.segmented).frame(maxWidth: 200)
                                Spacer(minLength: 4)
                                Button(hermesRemoteBusy ? "Creating…" : "Issue Token") { createHermesRemoteLease() }
                                    .controlSize(.small).buttonStyle(.borderedProminent).disabled(hermesRemoteBusy)
                            }
                            HStack(spacing: 10) {
                                Toggle("Context", isOn: $hermesRemoteAllowContext).toggleStyle(.checkbox).font(.caption)
                                Toggle("Memory", isOn: $hermesRemoteAllowMemory).toggleStyle(.checkbox).font(.caption)
                                Toggle("Drafts", isOn: $hermesRemoteAllowDrafts).toggleStyle(.checkbox).font(.caption)
                            }
                            let remoteDomains = hermesRemoteDomains.filter(\.remoteSafe)
                            if !remoteDomains.isEmpty {
                                VStack(alignment: .leading, spacing: 5) {
                                    Text("Domain MCP Grants (Read / Propose only — never autonomous spend)")
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(.secondary)
                                    ForEach(remoteDomains) { domain in
                                        let readBinding = Binding<Bool>(
                                            get: { hermesRemoteDomainGrants[domain.domainId]?.read ?? false },
                                            set: { enabled in
                                                var g = hermesRemoteDomainGrants[domain.domainId] ?? RemoteMCPDomainGrantDTO()
                                                g.read = enabled
                                                if !enabled { g.propose = false }
                                                hermesRemoteDomainGrants[domain.domainId] = g
                                            }
                                        )
                                        let proposeBinding = Binding<Bool>(
                                            get: { hermesRemoteDomainGrants[domain.domainId]?.propose ?? false },
                                            set: { enabled in
                                                var g = hermesRemoteDomainGrants[domain.domainId] ?? RemoteMCPDomainGrantDTO()
                                                g.propose = enabled
                                                if enabled { g.read = true }
                                                hermesRemoteDomainGrants[domain.domainId] = g
                                            }
                                        )
                                        HStack(spacing: 10) {
                                            Text(verbatim: domain.displayName).font(.caption).frame(width: 112, alignment: .leading)
                                            if domain.readToolCount > 0 {
                                                Toggle("Read (\(domain.readToolCount))", isOn: readBinding).toggleStyle(.checkbox).font(.caption)
                                            }
                                            if domain.allowsRemotePropose {
                                                Toggle("Propose (\(domain.proposeToolCount))", isOn: proposeBinding).toggleStyle(.checkbox).font(.caption)
                                            }
                                            Spacer(minLength: 0)
                                        }
                                    }
                                }
                                .padding(8)
                                .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                            }
                            if let created = hermesRemoteLeaseCreated {
                                VStack(alignment: .leading, spacing: 4) {
                                    HStack(spacing: 6) {
                                        Text("One-time Remote MCP Bridge ready (expires in \(created.lease.remainingMinutes)m)").font(.caption.weight(.semibold))
                                        Spacer()
                                        CopyButton("Copy SSH Tunnel", side: 20, text: created.sshTunnelCommand)
                                        CopyButton("Copy Tailscale", side: 20, text: created.tailscaleServeCommand)
                                        if let mcpJson = created.remoteMcpJsonSnippet, !mcpJson.isEmpty { CopyButton("Copy MCP JSON", side: 20, concealed: true, text: mcpJson) }
                                        CopyButton("Copy YAML", side: 20, concealed: true, text: created.remoteHermesYamlSnippet)
                                    }
                                    Text(created.sshTunnelCommand).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                                    Text(created.remoteMcpJsonSnippet ?? created.remoteHermesYamlSnippet).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                                }.padding(8).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
                            }
                            if let leases = hermesRemoteMCP?.activeLeases, !leases.isEmpty {
                                ForEach(leases) { lease in
                                    HStack(spacing: 6) {
                                        Text("\(lease.label) · \(lease.tokenPrefix)… · \(lease.remainingMinutes)m left · \(lease.callCount) calls\(lease.secretsRedactedCount > 0 ? " · \(lease.secretsRedactedCount) scrubbed" : "")")
                                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                                        Spacer()
                                        Button("Revoke") { revokeHermesRemoteLease(lease.id) }.controlSize(.mini).buttonStyle(.borderless)
                                    }
                                }
                            }
                        }
                    }.padding(.top, 4)
                }
            }
        } header: {
            HStack(spacing: 8) {
                Text("Hermes Agent 1.0")
                CalmStatusLabel(pill.text, pill.tone, sep: true)
                InfoButton(
                    "About Hermes Privacy",
                    note: "Protects local Hermes Desktop & CLI traffic through Cloak Incognito (Private Data Mask, prompt-cache-safe Rewrite + Rehydration, Tor, and spend caps) with a reversible backup of ~/.hermes/config.yaml. Remote Hermes Cloud inference runs on Nous servers — use the Cloud Migration Audit before migrating a profile."
                )
            }
        } footer: {
            Text("One switch writes a reversible Cloak provider into Hermes config.yaml and installs the native provider plugin. Turning it off restores your previous model and settings.")
        }
    }

    private var hermesLiveCacheBadge: String? {
        let hermesReqs = door.requests.filter { door.sender(of: $0).localizedCaseInsensitiveContains("hermes") }
        let cached = hermesReqs.compactMap(\.cachedPromptTokens).reduce(0, +)
        guard cached > 0 else { return nil }
        let prompt = hermesReqs.compactMap(\.promptTokens).reduce(0, +)
        let pct = prompt > 0 ? min(100, (cached * 100) / max(prompt, cached)) : nil
        let k = cached >= 1_000 ? String(format: "%.1fk", Double(cached) / 1000.0) : "\(cached)"
        return pct.map { "Cache \($0)% · \(k) tok" } ?? "Cached \(k) tok"
    }

    func refreshHermesState() async {
        hermesRefreshGen &+= 1
        let gen = hermesRefreshGen
        let openAIBase = door.address, mcpURL = door.contextMCPURL
        let homePath = FileManager.default.homeDirectoryForCurrentUser.path
        let dataDir = Launch.layout.support.path
        let profileRaw = settings.effectiveSecurityProfile.rawValue
        let offline = settings.offlineSessionEnforced
        let (fetched, remote, catalog) = await Task.detached(priority: .utility) {
            (
                try? CloakFFI.hermesStatus(home: homePath, openAIBaseURL: openAIBase, contextMCPURL: mcpURL),
                try? CloakFFI.hermesRemoteMCPStatus(dataDir: dataDir, securityProfile: profileRaw, offlineSessionEnforced: offline),
                try? CloakFFI.appPlatformDomainCatalog()
            )
        }.value
        guard gen == hermesRefreshGen else { return }
        hermesStatus = fetched
        hermesRemoteMCP = remote
        if let catalog { hermesRemoteDomains = catalog.domains }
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

    private func hermesPill(
        status: HermesInstallationStatusDTO?,
        profile: HermesProfileStatusDTO?,
        line: DoorLine,
        firewallOn: Bool,
        hasHermesApp: Bool,
        hermesAppPaused: Bool
    ) -> (text: String, tone: Tone) {
        if hermesBusy { return ("Updating…", .working) }
        if profile?.providerWired == true {
            if settings.doorPaused || hermesAppPaused { return ("Paused", .attention) }
            if line != .open { return ("Waiting", .attention) }
            if !hasHermesApp { return ("Key missing", .attention) }
            if !firewallOn { return ("Mask off", .attention) }
            if profile?.activeModelRouted != true { return ("Model not routed", .attention) }
            return ("Protected", .ready)
        }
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
        let rail = line == .open ? "Cloak Incognito :\(settings.doorPort)" : "Start Cloak to open :\(settings.doorPort)"
        return "\(surface) · Profile: \(profName) · \(rail)"
    }

    private func setHermesPrivacy(enabled: Bool) {
        guard !hermesBusy else { return }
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
                    var newlyCreatedID: UUID?
                    var staleIDToRemove: UUID?
                    let existingKey = await Task.detached(priority: .userInitiated) { AgentAutoWirer.wiredAPIKey(toolID: "hermes") }.value
                    if let existingKey,
                       door.apps.contains(where: { $0.matches(apiKey: existingKey) }) {
                        apiKey = existingKey
                    } else {
                        let priorHermes = door.apps.first(where: { $0.name == "Hermes" })
                        guard let fresh = await door.add("Hermes") else {
                            hermesError = door.problem ?? "Couldn't create a Cloak API key for Hermes."
                            return
                        }
                        let createdID = door.apps.first { $0.matches(apiKey: fresh) }?.id
                        if let createdID, let priorHermes {
                            door.updateAppPolicy(createdID) { $0 = priorHermes.policy }
                        }
                        newlyCreatedID = createdID
                        staleIDToRemove = priorHermes?.id
                        apiKey = fresh
                    }
                    let opts = HermesWireOptionsDTO(
                        profileName: targetProfile,
                        switchActiveModel: true,
                        wireContextMcp: wireMCP,
                        localAuxEnabled: localAux,
                        installPlugin: true
                    )
                    do {
                        let outcome = try await Task.detached(priority: .userInitiated) {
                            try CloakFFI.wireHermes(
                                options: opts,
                                apiKey: apiKey,
                                baseURL: baseURL,
                                openAIBaseURL: openAIBase,
                                contextMCPURL: mcpURL,
                                home: homePath
                            )
                        }.value
                        if let staleIDToRemove { door.remove(staleIDToRemove) }
                        hermesNote = "Protected Hermes (\(outcome.profileName)) — open Hermes Desktop or run `hermes`."
                    } catch {
                        if let newlyCreatedID { door.remove(newlyCreatedID) }
                        throw error
                    }
                } else {
                    _ = try await Task.detached(priority: .userInitiated) {
                        try CloakFFI.unwireHermes(profileName: targetProfile, home: homePath)
                    }.value
                    let remainingWired = await Task.detached(priority: .userInitiated) {
                        (try? CloakFFI.hermesStatus(home: homePath, openAIBaseURL: openAIBase, contextMCPURL: mcpURL))?
                            .profiles.contains(where: \.providerWired) ?? false
                    }.value
                    if !remainingWired, let existing = door.apps.first(where: { $0.name == "Hermes" }) { door.remove(existing.id) }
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
        guard !hermesAuditing else { return }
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

    private func exportHermesCloudBundle() {
        guard !hermesExportingBundle else { return }
        guard let parentURL = CloakFilePanel.pickModal(CloakFilePanel.open(
            title: "Choose Folder for Scrubbed Hermes Cloud Bundle",
            directories: true,
            canCreateDirectories: true
        )) else { return }
        let stamp = ISO8601DateFormatter().string(from: .now).replacingOccurrences(of: ":", with: "-")
        let outDir = parentURL.appending(path: "hermes-cloud-bundle-\(hermesSelectedProfile)-\(stamp)").path
        let targetProfile = hermesSelectedProfile, homePath = FileManager.default.homeDirectoryForCurrentUser.path
        let privateWords = PrivacyShieldPolicy.parsePrivateTerms(settings.doorPrivateTerms)
        hermesExportingBundle = true; hermesError = nil
        Task { @MainActor in
            defer { hermesExportingBundle = false }
            do {
                hermesBundleExport = try await Task.detached(priority: .userInitiated) {
                    try CloakFFI.exportHermesCloudBundle(profileName: targetProfile, home: homePath, outputDir: outDir, maskPII: true, privateWords: privateWords)
                }.value
            } catch { hermesError = "Cloud bundle export failed: \(error.localizedDescription)" }
        }
    }

    private func createHermesRemoteLease() {
        guard !hermesRemoteBusy else { return }
        hermesRemoteBusy = true; hermesError = nil
        let dataDir = Launch.layout.support.path, port = door.port, ttl = hermesRemoteTTLMinutes
        let label = hermesRemoteLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Cloud Agent" : hermesRemoteLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        let ctx = hermesRemoteAllowContext, mem = hermesRemoteAllowMemory, drafts = hermesRemoteAllowDrafts
        let grants = hermesRemoteDomainGrants.filter { $0.value.read || $0.value.propose }
        let prof = settings.effectiveSecurityProfile.rawValue
        let offline = settings.offlineSessionEnforced
        Task { @MainActor in
            defer { hermesRemoteBusy = false }
            do {
                hermesRemoteLeaseCreated = try await Task.detached(priority: .userInitiated) {
                    try CloakFFI.createRemoteMCPLease(dataDir: dataDir, doorPort: port, label: label, ttlMinutes: ttl, allowContextRead: ctx, allowMemory: mem, allowWriteDraft: drafts, domainGrants: grants, securityProfile: prof, offlineSessionEnforced: offline)
                }.value
                await refreshHermesState()
            } catch { hermesError = error.localizedDescription }
        }
    }

    private func revokeHermesRemoteLease(_ id: String) {
        let dataDir = Launch.layout.support.path
        Task { @MainActor in
            _ = try? await Task.detached(priority: .userInitiated) { try CloakFFI.revokeHermesRemoteMCPLease(dataDir: dataDir, leaseID: id) }.value
            if hermesRemoteLeaseCreated?.lease.id == id { hermesRemoteLeaseCreated = nil }
            await refreshHermesState()
        }
    }
}
