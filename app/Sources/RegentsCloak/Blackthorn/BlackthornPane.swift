import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

struct BlackthornPane: View {
    @Bindable var settings: AppSettings
    let supervisor: Supervisor
    let isVisible: Bool
    let showFunds: () -> Void

    @State private var store = BlackthornStore.shared
    @State private var portDraft = "8000"
    @State private var dailyCapDraft = "10.00"
    @State private var draftsDirty = false
    @State private var receiptSearch = ""
    @State private var showChecks = false
    @State private var showTerminalSetup = false
    @State private var showAdvanced = false
    @State private var confirmClearReceipts = false
    @State private var copiedCommand: String?
    @State private var pendingExternalURL: URL?

    private static let portalURL = URL(string: "https://www.arcium.com/blackthorn/portal")!
    private static let docsURL = URL(string: "https://docs.arcium.com/blackthorn")!
    private static let cvmDocsURL = URL(string: "https://docs.arcium.com/blackthorn/cvm-mode")!
    private static let transparencyURL = URL(string: "https://github.com/arcium-hq/blackthorn-transparency")!
    private static let cliSourceURL = URL(string: "https://bin.arcium.com/download/blackthorn/latest")!
    private static let defaultCvmModel = "deepseek-ai/DeepSeek-V4.1-Flash-1214"
    private static let defaultSealedModel = "qwen4-35b-a3b-bllm"

    private var isDirectCvm: Bool {
        settings.blackthornConnectionMode != "localBridge"
    }

    private var torRunning: Bool {
        supervisor.phase == .running && supervisor.torSocket != nil
    }

    private var networkAllowed: Bool {
        settings.effectiveSecurityProfile == .privateCloud && !settings.offlineSessionEnforced
    }

    private var remoteActionsDisabled: Bool {
        !networkAllowed || (settings.blackthornTor && !torRunning) || store.busyOp != nil
    }

    private var keyOps: CloudAPIKeyRow.Ops {
        CloudAPIKeyRow.Ops(
            id: "blackthorn",
            label: "Arcium Blackthorn",
            inlineLabel: false,
            confirmRemove: false,
            route: .blackthorn,
            allowNetwork: networkAllowed,
            torBlocked: false,
            chutesE2EE: false,
            load: { try await ProviderKeychain.blackthorn.has() },
            save: { key in
                try await ProviderKeychain.blackthorn.store(key)
                await store.stopBridgeAfterKeyChange(settings: settings, torRunning: torRunning)
            },
            remove: {
                try await ProviderKeychain.blackthorn.remove()
                await store.stopBridgeAfterKeyChange(settings: settings, torRunning: torRunning)
            }
        )
    }

    private var selectedModelID: String {
        let saved = settings.compatChatModels[PayProvider.blackthorn.rawValue] ?? store.snapshot?.state.config.selectedModelId
        let id = saved?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return id.isEmpty ? (isDirectCvm ? Self.defaultCvmModel : Self.defaultSealedModel) : id
    }

    private var liveModelIDs: [String] {
        guard let snapshot = store.snapshot else { return [] }
        let models: [String]
        if isDirectCvm {
            models = snapshot.state.lastCvmModels ?? []
        } else {
            guard snapshot.bridge?.running != false else { return [] }
            models = (snapshot.bridge?.liveModels ?? []) + snapshot.state.lastBridgeModels
        }
        var seen = Set<String>()
        return models.filter { seen.insert($0).inserted }
    }

    private var allModelIDs: [String] {
        var ids = liveModelIDs
        if ids.isEmpty {
            ids = isDirectCvm ? [Self.defaultCvmModel] : [Self.defaultSealedModel, Self.defaultCvmModel]
        }
        if !ids.contains(selectedModelID) { ids.append(selectedModelID) }
        return ids
    }

    private var filteredReceipts: [BlackthornReceiptDTO] {
        let all = store.snapshot?.state.receipts ?? []
        let q = receiptSearch.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return all }
        return all.filter { r in
            r.model.lowercased().contains(q)
                || r.gpuHardware.lowercased().contains(q)
                || (r.policySha256 ?? "").lowercased().contains(q)
        }
    }

    var body: some View {
        let ctx = SettingsView.CloudPrivacyTaxonomy.Context(settings: settings, torRunning: torRunning)
        Group {
            PrivateCloudBrandHeader(spec: .blackthorn, showFunds: showFunds)

            if settings.blackthornTor && !torRunning {
                Section {
                    InlineStartTorBanner(
                        message: isDirectCvm
                            ? "Start Tor to route Blackthorn Direct CVM requests and attestation checks over Tor."
                            : "Start Tor to check Blackthorn’s policy and signatures or download the CLI.",
                        supervisor: supervisor,
                        settings: settings
                    )
                }
            }

            Section {
                Picker("Connection Mode", selection: Binding(
                    get: { settings.blackthornConnectionMode },
                    set: { next in Task { await store.saveConfig(settings: settings, torRunning: torRunning, connectionMode: next) } }
                )) {
                    Text("Direct CVM API").tag("directCvm")
                    Text("Local CLI Bridge").tag("localBridge")
                }
                .pickerStyle(.segmented)
                .disabled(store.busyOp != nil)
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(isDirectCvm
                        ? "Calls bt-api.arcium.com/v1 directly (no CLI) for DeepSeek V4.1 Flash 1214 in Intel TDX + Blackwell B300 CVM."
                        : "Routes via local blackthorn serve (127.0.0.1:\(settings.blackthornPort)) for Sealed GPU-only MPC (no CPU TEE).")
                    Button("CVM Mode Docs ↗") { pendingExternalURL = Self.cvmDocsURL }
                        .buttonStyle(.link)
                }
                .font(.caption)
                .foregroundStyle(.secondary)
            }

            Section {
                PrivacyFactMatrixView(providerID: "blackthorn", context: ctx)
            }

            Section {
                LabeledContent("Arcium Blackthorn API Key") {
                    CloudAPIKeyRow(ops: keyOps)
                        .disabled(store.busyOp != nil)
                }
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(
                        isDirectCvm
                            ? "Required for Direct CVM API (bt-api.arcium.com/v1). Uses your Arcium Blackthorn portal key."
                            : "Use a key saved in macOS Keychain or sign in with Blackthorn in Terminal."
                    )
                    if let bridge = store.snapshot?.bridge, bridge.managed && bridge.running {
                        Text("Changing the key stops the bridge. Start it again to use the new sign-in.")
                    }
                    Button("Blackthorn Portal ↗") {
                        pendingExternalURL = Self.portalURL
                    }
                    .buttonStyle(.link)
                }
                .font(.caption)
                .foregroundStyle(.secondary)
            }

            modelAndBridgeSection
            if !isDirectCvm {
                attestationSection
                terminalSetupSection
            }
            limitsAndReceiptsSection
        }
        .textSelection(.enabled)
        .cloakExternalBrowserSheet($pendingExternalURL)
        .task(id: "\(isVisible)-\(settings.effectiveSecurityProfile.rawValue)-\(settings.offlineSessionEnforced)-\(torRunning)") {
            guard isVisible else {
                store.invalidatePending(clearTransient: true)
                return
            }
            if !networkAllowed {
                store.invalidatePending(clearTransient: true)
            }
            await store.refreshStatus(settings: settings, torRunning: torRunning)
            syncDrafts(force: false)
        }
        .onDisappear {
            store.invalidatePending(clearTransient: true)
        }
        .onReceive(NotificationCenter.default.publisher(for: .cloakEmergencyLockdown)) { _ in
            store.invalidatePending(clearTransient: true)
        }
        .alert("Clear Blackthorn receipt list?", isPresented: $confirmClearReceipts) {
            Button("Clear Receipts", role: .destructive) {
                Task { await store.clearReceipts(settings: settings, torRunning: torRunning) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Removes displayed receipts only. Your durable daily spend accounting stays intact.")
        }
    }

    private var modelAndBridgeSection: some View {
        let live = Set(liveModelIDs)
        return Section(isDirectCvm ? "Model & Direct CVM API" : "Model & Local Sealing Bridge") {
            SettingsMenuRow(
                "Model",
                value: live.contains(selectedModelID) ? "\(selectedModelID) (Live)" : selectedModelID,
                selection: Binding(
                    get: { selectedModelID },
                    set: { next in
                        Task {
                            await store.saveConfig(
                                settings: settings,
                                torRunning: torRunning,
                                selectedModelID: next
                            )
                        }
                    }
                ),
                note: isDirectCvm
                    ? "Check Direct CVM below to refresh live CVM models from bt-api.arcium.com."
                    : "Test the local bridge to refresh the list of live models.",
                enabled: store.busyOp == nil
            ) {
                ForEach(allModelIDs, id: \.self) { id in
                    Text(verbatim: live.contains(id) ? "\(id) (Live)" : id).tag(id)
                }
            }

            if isDirectCvm {
                directCvmRow
            } else {
                cliRow
                bridgeRow
            }

            if !networkAllowed {
                Text("Blackthorn needs Private Cloud with Offline Session turned off.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if let error = store.errorMessage {
                Text(verbatim: error)
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            } else if let note = store.statusBanner {
                HStack {
                    Text(verbatim: note)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button("Dismiss") { store.dismissBanner() }
                        .controlSize(.small)
                }
                .font(.caption)
            }
        }
    }

    private var directCvmRow: some View {
        let cvm = store.snapshot?.state.lastCvmAttestation
        return VStack(alignment: .leading, spacing: 6) {
            Row(
                "Direct CVM Endpoint",
                note: "https://bt-api.arcium.com/v1 · Checks live CVM models and gateway SEV-SNP attestation nonce."
            ) {
                HStack(spacing: 8) {
                    if let cvm {
                        CalmStatusLabel(cvm.nonceMatched ? "Gateway Ready" : "Check Failed", cvm.nonceMatched ? .ready : .attention)
                    }
                    Button(store.busyOp == "cvm" ? "Checking…" : "Check Direct CVM") {
                        Task { await store.probeDirectCvm(settings: settings, torSocket: supervisor.torSocket) }
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(remoteActionsDisabled)
                }
            }
            if let cvm {
                LabeledContent("Gateway TEE") {
                    Text(verbatim: [cvm.platform, cvm.product].compactMap { $0 }.joined(separator: " · ")).foregroundStyle(.secondary)
                }
                LabeledContent("Gateway TLS SPKI SHA-256") {
                    Text(verbatim: shortHash(cvm.tlsSpkiSha256)).font(.caption.monospaced()).foregroundStyle(.secondary)
                }
                if !cvm.cvmModels.isEmpty {
                    LabeledContent("Live CVM Models") {
                        Text(verbatim: cvm.cvmModels.joined(separator: ", ")).font(.caption.monospaced()).foregroundStyle(.secondary)
                    }
                }
            }
        }
    }

    private var cliRow: some View {
        let installed = store.snapshot?.cli.installed == true
        let installing = store.busyOp == "install"
        let supported = store.snapshot?.nativeCliSupported != false
        return VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text("Blackthorn CLI")
                Spacer()
                if installing {
                    ProgressView().controlSize(.small).accessibilityLabel("Installing Blackthorn CLI")
                }
                Button(installing ? "Installing…" : (installed ? "Update CLI" : "Install CLI")) {
                    Task { await store.installCLI(settings: settings, torSocket: supervisor.torSocket) }
                }
                .controlSize(.small)
                .disabled(remoteActionsDisabled || !supported)
            }
            Group {
                if store.snapshot == nil {
                    Text(store.errorMessage == nil ? "Checking for the CLI…" : "CLI status unavailable.")
                } else if let cli = store.snapshot?.cli, cli.installed {
                    Text(verbatim: "\(cli.displayVersion) installed · ready for local GPU sealing")
                } else if !supported {
                    Text("Arcium doesn’t offer a CLI download for this Mac.")
                } else {
                    Text("Not installed. Download Arcium’s official CLI into Cloak’s private runtime folder.")
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            DownloadSourceLink(url: Self.cliSourceURL)
                .environment(\.openURL, OpenURLAction { url in
                    pendingExternalURL = url
                    return .handled
                })
        }
    }

    private var bridgeRow: some View {
        let bridge = store.snapshot?.bridge
        let running = bridge?.running ?? store.bridgeProbe?.reachable ?? false
        let managed = bridge?.managed == true
        let changing = store.busyOp == "bridge"
        let status: String = if store.snapshot == nil {
            store.errorMessage == nil ? "Checking…" : "Status unavailable"
        } else if running {
            managed ? "Running (managed by Cloak)" : "Running (external)"
        } else {
            "Offline"
        }
        return VStack(alignment: .leading, spacing: 4) {
            AdaptiveSplitRow {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Local bridge")
                    CalmStatusLabel(status, running ? .ready : .off, truncatable: false)
                }
            } trailing: {
                HStack(spacing: 8) {
                    if running && managed {
                        Button(changing ? "Stopping…" : "Stop Bridge", role: .destructive) {
                            Task { await store.stopBridge(settings: settings, torRunning: torRunning) }
                        }
                    } else if !running {
                        Button(changing ? "Starting…" : "Start Local Bridge") {
                            Task { await store.startBridge(settings: settings, torRunning: torRunning) }
                        }
                        .buttonStyle(.cloakProminent)
                        .disabled(!networkAllowed || store.snapshot?.cli.installed != true)
                    }
                    Button(store.busyOp == "probe" ? "Checking…" : "Test Bridge") {
                        Task { await store.probeLocalBridge(settings: settings, torRunning: torRunning) }
                    }
                    .disabled(!networkAllowed)
                }
                .controlSize(.small)
                .disabled(store.busyOp != nil)
            }
            Group {
                Text(verbatim: "127.0.0.1:\(bridge?.port ?? settings.blackthornPort)")
                    .monospacedDigit()
                if let error = bridge?.lastError, !error.isEmpty {
                    Text(verbatim: error).foregroundStyle(.orange)
                } else if running && !liveModelIDs.isEmpty {
                    Text(verbatim: liveModelIDs.joined(separator: " · "))
                } else if !running && store.snapshot?.cli.installed == false {
                    Text("Install the CLI to start a bridge, or test one you’re already running.")
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var attestationSection: some View {
        Section {
            Row(
                "GPU-only MPC & CC",
                note: "Checks the live GPU policy against Arcium’s signed statement, verifies the Fulcio certificate "
                    + "and checks the Rekor log. The CLI also checks GPU hardware when Tor is off."
            ) {
                HStack(spacing: 8) {
                    if let att = store.snapshot?.state.lastAttestation {
                        let verified = att.verified && att.isSigstoreVerified
                        CalmStatusLabel(verified ? "Sigstore Verified" : "Mismatch", verified ? .ready : .attention)
                    }
                    Button(store.busyOp == "verify" ? "Checking…" : "Check Policy") {
                        Task {
                            await store.verifyLiveAttestation(
                                settings: settings,
                                torSocket: supervisor.torSocket
                            )
                        }
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(remoteActionsDisabled)
                }
            }

            if let att = store.snapshot?.state.lastAttestation {
                VStack(alignment: .leading, spacing: 4) {
                    LabeledContent("Sigstore Fulcio + Rekor") {
                        if att.isSigstoreVerified {
                            if let rekor = att.rekorLogIndex {
                                Text(verbatim: "Verified · Rekor #\(rekor)")
                            } else {
                                Text("Verified")
                            }
                        } else {
                            Text("Not verified").foregroundStyle(.orange)
                        }
                    }
                    if att.isSigstoreVerified, let signer = att.sigstoreSigner, !signer.isEmpty {
                        Text(verbatim: signer)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                if let device = att.cliGpuDevice {
                    let hardware = [
                        device,
                        att.cliDriverVersion.map { "Driver \($0)" },
                        att.cliVbiosVersion.map { "VBIOS \($0)" }
                    ].compactMap { $0 }
                    LabeledContent("GPU Hardware") {
                        Text(verbatim: hardware.joined(separator: " · "))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                LabeledContent("CPU TEE in trust chain") {
                    Text("None (GPU CC + 3-party MPC only)").foregroundStyle(.secondary)
                }
                LabeledContent("Gateway policy SHA-256") {
                    Text(verbatim: shortHash(att.policy.policySha256))
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }
                LabeledContent("GPU root SHA-384") {
                    Text(verbatim: shortHash(att.policy.gpuRootSha384))
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }
                LabeledContent("Pinned engine writes") {
                    Text(verbatim: "\(att.policy.pinnedProgramWrites) program · \(att.policy.pinnedLaunchWrites) launch")
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }
                if let weights = att.policy.modelWeightsSha256 {
                    LabeledContent("Model weights digest") {
                        Text(verbatim: shortHash(weights))
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                    }
                }
                LabeledContent("MPC party roster") {
                    let rosterState = att.mpcRosterMatchesPinned ? "matched" : "mismatch"
                    Text(verbatim: "\(att.mpcPartyCount)/3 pinned Ed25519 keys (\(rosterState))")
                        .foregroundStyle(att.mpcRosterMatchesPinned ? Color.secondary : Color.orange)
                }
                let checks = att.checks + att.cliChecks
                SettingsDisclosureButton(title: "Checks (\(checks.count))", isExpanded: $showChecks)
                if showChecks {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(checks.indices, id: \.self) { index in
                            let chk = checks[index]
                            HStack(alignment: .top, spacing: 6) {
                                Image(systemName: chk.ok ? "checkmark.circle.fill" : "xmark.circle.fill")
                                    .foregroundStyle(chk.ok ? .green : .red)
                                    .font(.caption)
                                    .accessibilityLabel(chk.ok ? "Passed" : "Failed")
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(verbatim: chk.name).font(.caption.weight(.medium))
                                    if !chk.detail.isEmpty {
                                        Text(verbatim: chk.detail)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                            }
                            .accessibilityElement(children: .combine)
                        }
                    }
                    .padding(.vertical, 2)
                }
            }
        } header: {
            Text("Attestation & Transparency")
        } footer: {
            HStack(spacing: 12) {
                Button("Arcium Blackthorn Docs ↗") {
                    pendingExternalURL = Self.docsURL
                }
                .buttonStyle(.link)
                Button("Transparency Repository ↗") {
                    pendingExternalURL = Self.transparencyURL
                }
                .buttonStyle(.link)
            }
            .font(.caption)
        }
    }

    private var terminalSetupSection: some View {
        let port = settings.blackthornPort
        let serveCmd = port == 8000 ? "blackthorn serve" : "blackthorn serve --port \(port)"
        let doorPort = settings.doorPort
        return Section {
            SettingsDisclosureButton(title: "CLI Bridge & Coding Agents", isExpanded: $showTerminalSetup)
            if showTerminalSetup {
                commandWellRow(
                    label: "Sign in and run a bridge with Blackthorn on your PATH",
                    command: "blackthorn login && \(serveCmd)",
                    key: "serve"
                )
                commandWellRow(
                    label: "Connect coding agents to Cloak Incognito",
                    command: "export OPENAI_BASE_URL=http://127.0.0.1:\(doorPort)/v1",
                    key: "agent"
                )
            }
        }
    }

    private var limitsAndReceiptsSection: some View {
        Section {
            SettingsDisclosureButton(title: "Bridge Port, Spend Caps & Receipts", isExpanded: $showAdvanced)
            if showAdvanced {
                Toggle(
                    isOn: Binding(
                        get: { settings.blackthornTor },
                        set: { next in
                            Task {
                                await store.saveConfig(
                                    settings: settings,
                                    torRunning: torRunning,
                                    viaTorAttestation: next
                                )
                            }
                        }
                    )
                ) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(isDirectCvm ? "Route Direct CVM and checks over Tor" : "Use Tor for Blackthorn checks and downloads")
                        Text(
                            isDirectCvm
                                ? "Routes Direct CVM inference and gateway attestation checks through Cloak’s Tor circuit."
                                : "Remote policy checks, Sigstore checks and CLI downloads use Tor. Cloak skips local CLI hardware checks."
                        )
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .disabled(store.busyOp != nil)
                Toggle(
                    isOn: Binding(
                        get: { settings.blackthornRequireAttestation },
                        set: { next in
                            Task {
                                await store.saveConfig(
                                    settings: settings,
                                    torRunning: torRunning,
                                    requireVerifiedAttestation: next
                                )
                            }
                        }
                    )
                ) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Require verified attestation for readiness")
                        Text("Include the last attestation result when checking whether Blackthorn is ready.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .disabled(store.busyOp != nil)
                LabeledContent("Bridge port (127.0.0.1)") {
                    TextField("8000", text: $portDraft)
                        .textFieldStyle(.roundedBorder)
                        .frame(width: 96)
                        .onChange(of: portDraft) { _, _ in draftsDirty = true }
                }
                LabeledContent("Daily cap for readiness (USD, 0 = off)") {
                    TextField("10.00", text: $dailyCapDraft)
                        .textFieldStyle(.roundedBorder)
                        .frame(width: 96)
                        .onChange(of: dailyCapDraft) { _, _ in draftsDirty = true }
                }
                HStack {
                    if let spend = store.snapshot?.spend {
                        let spentLabel = formatUSD(spend.settledTodayMicroUsd)
                        let cachedLabel = spend.totalCachedTokens.formatted()
                        Text(verbatim: "Today: \(spentLabel) · GPU cached: \(cachedLabel) tok")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                    Spacer()
                    Button("Save Limits") {
                        savePortAndCap()
                    }
                    .controlSize(.small)
                    .disabled(store.busyOp != nil)
                }

                let receipts = store.snapshot?.state.receipts ?? []
                if receipts.count > 5 {
                    TextField("Filter receipts by model, GPU, or policy…", text: $receiptSearch)
                        .textFieldStyle(.roundedBorder)
                }
                if filteredReceipts.isEmpty {
                    Text("No Blackthorn receipts recorded yet.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 6) {
                            ForEach(filteredReceipts) { r in
                                HStack {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(verbatim: r.model).font(.caption.weight(.medium))
                                        Text(verbatim: "\(r.gpuHardware) · \(r.mpcPartyCount)-MPC · cached \(r.cachedPromptTokens) tok")
                                            .font(.caption2.monospaced())
                                            .foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    Text(verbatim: formatUSD(r.estimatedMicroUsd))
                                        .font(.caption.monospacedDigit())
                                }
                                Divider()
                            }
                        }
                    }
                    .frame(maxHeight: 200)
                }
                if !receipts.isEmpty {
                    HStack {
                        Spacer()
                        Button("Clear Receipt List…", role: .destructive) {
                            confirmClearReceipts = true
                        }
                        .controlSize(.small)
                        .disabled(store.busyOp != nil)
                    }
                }
            }
        }
    }

    private func commandWellRow(label: String, command: String, key: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(verbatim: label).font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button(copiedCommand == key ? "Copied" : "Copy") {
                    Clipboard.copy(command)
                    copiedCommand = key
                }
                .controlSize(.mini)
                .accessibilityLabel(copiedCommand == key ? "Copied \(label)" : "Copy \(label)")
            }
            Text(verbatim: "$ \(command)")
                .font(.caption.monospaced())
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
    }

    private func syncDrafts(force: Bool) {
        guard force || !draftsDirty else { return }
        if let cfg = store.snapshot?.state.config {
            if settings.blackthornConnectionMode != cfg.effectiveMode {
                settings.blackthornConnectionMode = cfg.effectiveMode
            }
            portDraft = String(cfg.bridgePort)
            let dollars = Decimal(cfg.dailySpendCapMicroUsd) / Decimal(1_000_000)
            dailyCapDraft = NSDecimalNumber(decimal: dollars).stringValue
        } else {
            portDraft = String(settings.blackthornPort)
        }
        draftsDirty = false
    }

    private static func parseStrictPort(_ raw: String) -> Int? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.allSatisfy(\.isASCII), trimmed.allSatisfy(\.isNumber),
              let port = Int(trimmed), (1024...65535).contains(port)
        else { return nil }
        return port
    }

    private static func parseStrictUSDToMicro(_ raw: String) -> UInt64? {
        let maxCapMicro: UInt64 = 1_000_000_000_000
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.allSatisfy(\.isASCII) else { return nil }
        let parts = trimmed.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 1 || parts.count == 2 else { return nil }
        let wholeStr = parts[0]
        let fracStr = parts.count == 2 ? parts[1] : ""
        guard !wholeStr.isEmpty, wholeStr.allSatisfy(\.isNumber) else { return nil }
        if parts.count == 2 {
            guard !fracStr.isEmpty, fracStr.count <= 6, fracStr.allSatisfy(\.isNumber) else { return nil }
        }
        let paddedFrac = String(fracStr) + String(repeating: "0", count: 6 - fracStr.count)
        guard let whole = UInt64(wholeStr), let frac = UInt64(paddedFrac) else { return nil }
        let (scaled, overflow1) = whole.multipliedReportingOverflow(by: 1_000_000)
        guard !overflow1 else { return nil }
        let (total, overflow2) = scaled.addingReportingOverflow(frac)
        guard !overflow2, total <= maxCapMicro else { return nil }
        return total
    }

    private func savePortAndCap() {
        guard let parsedPort = Self.parseStrictPort(portDraft) else {
            store.setValidationError("Bridge port must be a whole number between 1024 and 65535.")
            return
        }
        guard let capMicro = Self.parseStrictUSDToMicro(dailyCapDraft) else {
            store.setValidationError(
                "Daily cap must be 0 (unlimited) or a USD amount up to 1,000,000 (max 6 decimals)."
            )
            return
        }
        Task {
            await store.saveConfig(
                settings: settings,
                torRunning: torRunning,
                bridgePort: parsedPort,
                dailySpendCapMicroUSD: capMicro
            )
            if store.errorMessage == nil {
                syncDrafts(force: true)
            }
        }
    }

    private func shortHash(_ hash: String) -> String {
        guard hash.count > 20 else { return hash }
        return "\(hash.prefix(12))…\(hash.suffix(8))"
    }

    private func formatUSD(_ micro: UInt64) -> String {
        let dollars = Decimal(micro) / Decimal(1_000_000)
        return dollars.formatted(.currency(code: "USD"))
    }
}
