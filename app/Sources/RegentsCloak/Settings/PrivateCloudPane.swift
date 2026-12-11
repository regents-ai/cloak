import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

struct PrivateCloudDisabledPane: View {
    let profile: SecurityProfile; let showGeneral: () -> Void
    var body: some View {
        Form {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: profile.symbol).font(.title2).foregroundStyle(.orange).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) { Text("Cloud").font(.headline); StatusPill("Off", .off) }
                        Text("\(profile.title) turns off every cloud provider and wallet.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Button("Open Connections…", action: showGeneral).buttonStyle(.cloakProminent).controlSize(.small)
                    }
                }.padding(.vertical, 4)
            }
        }
    }
}

struct PrivateCloudPane: View {
    @Binding var selectedProvider: SettingsView.CloudProviderTab
    @Bindable var settings: AppSettings; @Bindable var wallet: Wallet
    let veniceMode: VeniceMode; let surplusMode: SurplusMode; let payer: Payer; let nearMode: NearMode
    let supervisor: Supervisor; let download: ModelDownload; let showFunds, showGeneral, showStatus: () -> Void
    @State private var confirmingDisableTraces = false; @State private var showProviderAdvanced = false
    @State private var copiedTracesPath = false; @State private var pendingExternalURL: URL?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var allowedProviders: [SettingsView.CloudProviderTab] { SettingsView.CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.securityProfile) } }
    private var activeProvider: SettingsView.CloudProviderTab { allowedProviders.contains(selectedProvider) ? selectedProvider : (allowedProviders.first ?? .zkapi) }

    var body: some View {
        let running = supervisor.phase == .running, tokenReady = !settings.tokenTor || running, traces = nearMode.traces
        Group {
            if !settings.securityProfile.allowsAnyCloud {
                PrivateCloudDisabledPane(profile: settings.securityProfile, showGeneral: showGeneral)
            } else {
                ScrollViewReader { proxy in
                    Form {
                        if settings.securityProfile == .anonCloud {
                            Section {
                                HStack(spacing: 8) {
                                    Image(systemName: "theatermasks").foregroundStyle(.secondary).accessibilityHidden(true)
                                    Text("Only Anon Inference and Wallets are on under \(settings.securityProfile.title).").font(.caption).foregroundStyle(.secondary)
                                    Spacer(); Button("Change…", action: showGeneral).controlSize(.small)
                                }
                            }
                        }
                        switch activeProvider {
                        case .wallets: EmptyView()
                        case .boundless: tokenRail(.boundless, ready: tokenReady) { WalletSections(wallet: wallet, running: tokenReady) }
                        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                        case .surplus: tokenRail(.surplus, ready: tokenReady) { SurplusFundsSections(surplus: BreakUIStore.shared.cloudSurplusMode(supervisor: supervisor, settings: settings) ?? surplusMode, settings: settings, running: tokenReady) }
                        case .venice: tokenRail(.venice, ready: tokenReady) { VeniceFundsSections(venice: BreakUIStore.shared.cloudVeniceMode(supervisor: supervisor, settings: settings) ?? veniceMode, settings: settings, running: tokenReady) }
                        #else
                        case .surplus: tokenRail(.surplus, ready: tokenReady) { SurplusFundsSections(surplus: surplusMode, settings: settings, running: tokenReady) }
                        case .venice: tokenRail(.venice, ready: tokenReady) { VeniceFundsSections(venice: veniceMode, settings: settings, running: tokenReady) }
                        #endif
                        case .near: nearSections
                        case .phala: if let phala = AppDelegate.current?.phalaMode { phalaSections(phala) }
                        case .primeInference: compatSections(providerID: "prime_inference", keychain: .prime, running: running, note: "Prime Hosted vs Prime Gateway provenance is kept separate. Local spend caps apply on this Mac only.")
                        case .openRouter: compatSections(providerID: "openrouter", keychain: .openrouter, running: running, note: "Hard provider allowlist (allow_fallbacks: false), plugins disabled by default, zero attribution headers by default.")
                        case .engy: compatSections(providerID: "engy", keychain: .engy, running: running, note: "Independent Certified ZDR, region, and TOPLOC proof toggles. Fails closed on 503; TOPLOC checks model math, not TEE privacy.")
                        case .deepInfra: compatSections(providerID: "deepinfra", keychain: .deepinfra, running: running, note: "Direct OpenAI-compatible serving host. Direct-host ZDR excludes third-party models.")
                        case .akashMl: compatSections(providerID: "akashml", keychain: .akashml, running: running, note: "Direct AkashML host. Transient inputs with up to 30-day error-log exception; verification status: none.")
                        case .chutes: compatSections(providerID: "chutes", keychain: .chutes, running: running, note: "Standard HTTPS is active — selecting a TEE model here does NOT enable client-side encryption. Enabling E2EE fails closed with zero fallback.")
                        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                        case .orbio: if let orb = BreakUIStore.shared.cloudOrbioMode ?? AppDelegate.current?.orbioMode { OrbioPane(orbio: orb, settings: settings, supervisor: supervisor) }
                        case .openGradient: if let og = BreakUIStore.shared.cloudOpenGradientMode ?? AppDelegate.current?.openGradientMode { OpenGradientPane(og: og, settings: settings) }
                        #else
                        case .orbio: if let orb = AppDelegate.current?.orbioMode { OrbioPane(orbio: orb, settings: settings, supervisor: supervisor) }
                        case .openGradient: if let og = AppDelegate.current?.openGradientMode { OpenGradientPane(og: og, settings: settings) }
                        #endif
                        case .zkapi:
                            PrivateCloudBrandHeader(spec: .zkapi, showFunds: showFunds)
                            if !settings.walletTermsAccepted { Section { walletTermsPrompt } }
                            else { if !running { Section { StartRow(supervisor: supervisor, download: download, showDetails: showStatus) } }; VWallet(payer: payer, settings: settings, running: running) }
                        }
                        if [.boundless, .surplus, .venice, .near, .phala, .orbio, .openGradient, .zkapi].contains(activeProvider) {
                            let modes = SettingsView.CloudPrivacyTaxonomy.evaluate(settings: settings, torRunning: running).modes(for: activeProvider)
                            if !modes.isEmpty { Section { ProviderPrivacyModesView(modes: modes) } }
                        }
                    }
                    .onChange(of: payer.review) { _, review in guard activeProvider == .zkapi, review != nil else { return }; DispatchQueue.main.async { withAnimation(reduceMotion ? nil : Motion.settle) { proxy.scrollTo("v-review-actions", anchor: .bottom) } } }
                    .onChange(of: payer.stop) { _, stop in guard activeProvider == .zkapi, stop != nil else { return }; DispatchQueue.main.async { withAnimation(reduceMotion ? nil : Motion.settle) { proxy.scrollTo("v-stop-banner", anchor: .center) } } }
                }
            }
        }
        .onAppear { if !allowedProviders.contains(selectedProvider), let first = allowedProviders.first { selectedProvider = first }; refreshActiveProvider() }
        .onChange(of: selectedProvider) { _, _ in showProviderAdvanced = false; refreshActiveProvider() }
        .onChange(of: settings.securityProfile) { _, _ in if !allowedProviders.contains(selectedProvider), let first = allowedProviders.first { selectedProvider = first } }
        .task(id: "\(activeProvider.rawValue)-\(settings.walletTermsAccepted)-\(running)-\(tokenReady)") { refreshActiveProvider() }
        .alert("Remove \(traces.exportedCount) exported \(traces.exportedCount == 1 ? "trace" : "traces")", isPresented: $confirmingDisableTraces) {
            Button("Remove Traces", role: .destructive) { traces.setEnabled(false, deleteFiles: true) }; Button("Cancel", role: .cancel) {}
        } message: { Text("The copies in Cloak's Traces folder are deleted. Traces already sent stay with Trace Commons until you withdraw them there.") }
        .sheet(item: Binding<CompatExternalURL?>(get: { pendingExternalURL.map(CompatExternalURL.init) }, set: { pendingExternalURL = $0?.url })) { item in
            ExternalBrowserConfirmSheet(url: item.url, onConfirm: { NSWorkspace.shared.open(item.url) }, onClose: { pendingExternalURL = nil })
        }
    }

    @ViewBuilder private func tokenRail<Content: View>(_ spec: IntegrationCardSpec, ready: Bool, @ViewBuilder content: () -> Content) -> some View {
        PrivateCloudBrandHeader(spec: spec, showFunds: showFunds)
        if !settings.walletTermsAccepted { Section { walletTermsPrompt } }
        else {
            if !ready { Section { StartRow(supervisor: supervisor, download: download, showDetails: showStatus) } }
            content()
            Section { DisclosureGroup("Connection · \(settings.tokenTor ? "Tor" : "Direct")", isExpanded: $showProviderAdvanced) { tokenTorToggle } }
        }
    }

    @ViewBuilder private var nearSections: some View {
        let traces = nearMode.traces
        PrivateCloudBrandHeader(spec: .near, showFunds: showFunds)
        if settings.nearTor && supervisor.torSocket == nil {
            Section { InlineStartTorBanner(message: "NEAR AI is configured to route through Tor. Start Tor or turn off Tor for NEAR below.", supervisor: supervisor, settings: settings) }
        }
        Section { Row("Key", note: "Your API key from cloud.near.ai, kept in macOS Keychain. NEAR ties requests to your account.") { KeyRow(mode: nearMode, name: "NEAR AI") } }
            footer: { if nearMode.hasKey != true { Text("Get a free or paid key at [cloud.near.ai](https://cloud.near.ai).") } }
        Section {
            Row("Share traces", note: "Saves the NEAR AI chats you choose to Cloak's Traces folder, to hand on at gateway.near.ai.") {
                Switch("Share traces", isOn: Binding(get: { settings.nearShareTraces }, set: { on in
                    if on { traces.setEnabled(true) } else if traces.exportedCount > 0 { confirmingDisableTraces = true } else { traces.setEnabled(false) }
                }))
            }
            if settings.nearShareTraces {
                LabeledContent("Traces folder") {
                    HStack(spacing: 4) {
                        Text(traces.exportedCount == 0 ? "Empty" : "\(traces.exportedCount) exported").foregroundStyle(.secondary)
                        SymbolButton(copiedTracesPath ? "Copied Path" : "Copy Path", symbol: copiedTracesPath ? "checkmark" : "doc.on.doc") {
                            traces.copyFolderPath(); copiedTracesPath = true; Task { try? await Task.sleep(for: .seconds(1.5)); copiedTracesPath = false }
                        }.overhanging()
                        SymbolButton("Show in Finder", symbol: "folder") { traces.revealInFinder() }.overhanging()
                    }
                }
            }
        } footer: { Text("Cloak keeps chats encrypted end to end and uploads nothing. Add this folder as Exported traces at [gateway.near.ai](https://gateway.near.ai).") }
        Section {
            HStack(spacing: 6) {
                SettingsMenuRow("Model", value: nearMode.selectedModel.name, selection: $settings.nearModel, note: "Private models on NEAR's verified secure hardware. Third-party incognito models are left out.") {
                    ForEach(nearMode.standardModels) { Text($0.name).tag($0.id) }
                    if !nearMode.redTeamModels.isEmpty { Divider(); ForEach(nearMode.redTeamModels) { Text($0.name).tag($0.id) } }
                }
                if nearMode.loadingModels { ProgressView().controlSize(.small) }
                else {
                    Button { Task { await nearMode.refreshModels(force: true) } } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                        .buttonStyle(.borderless).controlSize(.small).accessibilityLabel("Refresh NEAR models").disabled(nearMode.route == nil)
                        .tip(nearMode.route == nil ? "Start Tor to refresh models over Tor, or turn off Tor for NEAR below." : "Fetch the latest NEAR AI model catalog.")
                }
            }
            if !nearMode.selectedModel.compactSummary.isEmpty {
                LabeledContent("Details") { Text(nearMode.selectedModel.compactSummary).font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true) }
            }
            if let err = nearMode.modelsError {
                HStack(spacing: 8) {
                    Text(err).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true); Spacer(minLength: 8)
                    Button(nearMode.loadingModels ? "Retrying…" : "Try Again") { Task { await nearMode.refreshModels(force: true) } }
                        .controlSize(.small).fixedSize().disabled(nearMode.loadingModels || nearMode.route == nil)
                        .tip(nearMode.route == nil ? "Start Tor to connect over Tor, or turn off Tor for NEAR below." : "Retry fetching the live NEAR AI model catalog.")
                }
            }
            SettingsDisclosureButton(title: "Connection · \(settings.nearTor ? "Tor" : "Direct")", isExpanded: $showProviderAdvanced)
            if showProviderAdvanced {
                Row("Route through Tor", note: "Hides your IP from the cloud provider, but causes slower requests (~30s hardware check).") { Switch("Route through Tor", isOn: $settings.nearTor) }
                Row("Encryption", note: "Cloak encrypts your whole request on this Mac, including your messages and request settings. Only the protected NEAR model servers holding the verified key can open it. NEAR encrypts the whole reply, and Cloak checks and opens it on this Mac.") { Text(Near.encryptionLabel).foregroundStyle(.secondary) }
            }
        } footer: {
            HStack(spacing: 4) {
                Text("NEAR's hardware check proves the server and its key, not the model.").fixedSize(horizontal: false, vertical: true)
                InfoButton("About NEAR") { LinkNote(text: "Hardware attestation verifies the enclave server and its Ed25519 signing and encryption key, not model weights. Powered by [NEAR AI Cloud](https://cloud.near.ai), [NEAR AI Gateway](https://gateway.near.ai), [Trace Commons](https://github.com/TraceCommons/trace-commons) and [Dstack](https://github.com/Dstack-TEE/dstack).") }
            }
        }
    }

    @ViewBuilder private func phalaSections(_ phala: PhalaMode) -> some View {
        PrivateCloudBrandHeader(spec: .phala, showFunds: showFunds)
        if settings.tokenTor && supervisor.torSocket == nil {
            Section { InlineStartTorBanner(message: "Phala goes through Tor, and Tor isn't running.", supervisor: supervisor, settings: settings) }
        }
        Section { Row("Key", note: "Your Phala API key, kept in macOS Keychain. Phala ties requests to your account.") { KeyRow(mode: phala, name: "Phala") } }
            footer: { if phala.hasKey != true { Text("Get a key at [cloud.phala.com](https://cloud.phala.com).") } }
        Section {
            HStack(spacing: 6) {
                SettingsMenuRow("Model", value: phala.selectedModel.name, selection: Binding(get: { phala.selectedModelID }, set: { settings.setCompatModel($0, for: .phala) }), note: "Open models Phala serves on checked hardware.") {
                    ForEach(phala.standardModels) { Text($0.name).tag($0.id) }
                    if !phala.uncensoredModels.isEmpty { Divider(); ForEach(phala.uncensoredModels) { Text($0.name).tag($0.id) } }
                }
                if phala.loadingModels { ProgressView().controlSize(.small) }
                else {
                    Button { Task { await phala.refreshModels(force: true) } } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                        .buttonStyle(.borderless).controlSize(.small).accessibilityLabel("Refresh Phala models").disabled(phala.route == nil)
                }
            }
            if let err = phala.modelsError { Text(err).font(.caption).foregroundStyle(.secondary) }
            Row("Check", note: phala.proof.map { "Code \($0.commit)" } ?? "Checks Phala's gateway hardware and public code now.") {
                HStack(spacing: 6) {
                    if phala.checking { ProgressView().controlSize(.small).accessibilityLabel("Checking") }
                    else if phala.proof != nil { StatusPill("Verified", .ready) }
                    else if phala.checkStop != nil { StatusPill("Failed", .attention) }
                    Button("Check") { Task { await phala.check() } }.controlSize(.small).fixedSize().disabled(phala.checking || phala.route == nil)
                }
            }
            LabeledContent("Connection") { Text(settings.tokenTor ? "Tor" : "Direct").foregroundStyle(.secondary) }
        } footer: { Text("Phala's hardware check proves the gateway and its public code, not the model.") }
    }

    private var tokenTorToggle: some View {
        Toggle(isOn: $settings.tokenTor) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Route through Tor")
                Text(settings.tokenTor ? "Hides your IP from the cloud provider, but causes slower requests." : "Direct HTTPS: faster, but the cloud provider sees your IP.").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private var walletTermsPrompt: some View {
        HStack(spacing: 10) {
            Image(systemName: "doc.text").foregroundStyle(.secondary).accessibilityHidden(true)
            Text("Accept the Beta Wallet Terms to pay from a wallet.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true); Spacer(minLength: 8)
            Button("Review Terms…", action: showFunds).buttonStyle(.cloakProminent).controlSize(.small)
        }.padding(.vertical, 2)
    }

    private func refreshActiveProvider() {
        guard settings.securityProfile.allowsAnyCloud else { return }
        let running = supervisor.phase == .running, tokenReady = !settings.tokenTor || running
        switch activeProvider {
        case .wallets, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes: break
        case .boundless: guard settings.walletTermsAccepted else { return }; Task { await wallet.ensureLoaded(); if tokenReady { await wallet.refresh() } }
        case .near: nearMode.traces.refresh(); Task { await nearMode.refreshModels() }
        case .phala: if let phala = AppDelegate.current?.phalaMode { Task { await phala.refreshModels() } }
        case .surplus: if settings.walletTermsAccepted && tokenReady { Task { await surplusMode.refresh() } }
        case .venice: if settings.walletTermsAccepted && tokenReady { Task { await veniceMode.refresh() } }
        case .zkapi: if settings.walletTermsAccepted && running { payer.follow() }
        case .orbio: AppDelegate.current?.orbioMode.refreshStatus()
        case .openGradient: AppDelegate.current?.openGradientMode.refreshAll()
        }
    }

    @ViewBuilder private func compatSections(providerID: String, keychain: ProviderKeychain, running: Bool, note: String) -> some View {
        let ctx = SettingsView.CloudPrivacyTaxonomy.Context(settings: settings, torRunning: running)
        Section {
            HStack(spacing: 10) {
                CloudProviderLogo(provider: activeProvider, size: 20).frame(width: 32, height: 32).background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                VStack(alignment: .leading, spacing: 2) { Text(activeProvider.title).font(.headline); if let host = activeProvider.websiteURL?.host() { Text(host).font(.caption).foregroundStyle(.secondary) } }
                Spacer()
                if let url = activeProvider.websiteURL {
                    Button { pendingExternalURL = url } label: { HStack(spacing: 4) { Text(url.host() ?? "Website").font(.caption); Image(systemName: "arrow.up.right").flipsForRightToLeftLayoutDirection(true).font(.caption2.weight(.semibold)) } }
                        .buttonStyle(.bordered).controlSize(.small).accessibilityLabel("Open \(activeProvider.title) website")
                }
            }
        }
        Section { PrivacyFactMatrixView(providerID: providerID, context: ctx) }
        Section { CompatKeyRow(providerID: providerID, keychain: keychain, providerLabel: activeProvider.title, allowNetwork: settings.securityProfile.allowsTokenInference) } footer: { Text(note) }
        compatRoutingSection(providerID: providerID)
    }

    @ViewBuilder private func compatRoutingSection(providerID: String) -> some View {
        let csv = { (get: @escaping () -> [String], set: @escaping ([String]) -> Void) in
            Binding<String>(get: { get().joined(separator: ", ") }, set: { set($0.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }) })
        }
        switch providerID {
        case "prime_inference":
            Section("Routing") { Toggle("Show Prime Gateway models", isOn: $settings.primeShowGatewayModels); LabeledContent("Team ID") { TextField("", text: $settings.primeTeamID, prompt: Text("Optional X-Prime-Team-ID")).labelsHidden().textFieldStyle(.roundedBorder).frame(maxWidth: 220) } }
        case "openrouter":
            Section {
                Toggle("Request ZDR endpoints (allow_fallbacks: false)", isOn: $settings.openrouterRequireZDR)
                LabeledContent("Allowed hosts") { TextField("", text: csv({ settings.openrouterAllowedHosts }, { settings.openrouterAllowedHosts = $0 }), prompt: Text("e.g. DeepInfra, Together")).labelsHidden().textFieldStyle(.roundedBorder).frame(maxWidth: 240) }
                Toggle("Send Cloak attribution headers", isOn: $settings.openrouterAttribution)
            } header: { Text("Routing & ZDR") } footer: { Text("Always disables plugins by default. Verify Safety Retention is off in your OpenRouter account for strict ZDR.") }
        case "engy":
            Section {
                Toggle("Require Certified ZDR (fail-closed 503)", isOn: $settings.engyRequireZDR); Toggle("Request TOPLOC proof (unverified)", isOn: $settings.engyRequestTOPLOC)
                LabeledContent("Allowed regions") { TextField("", text: csv({ settings.engyAllowedRegions }, { settings.engyAllowedRegions = $0 }), prompt: Text("e.g. eu, us")).labelsHidden().textFieldStyle(.roundedBorder).frame(maxWidth: 220) }
            } header: { Text("Routing & ZDR") } footer: { Text("Sends provider.{zdr, regions, require_proof} and fails closed on HTTP 503 if no eligible worker exists.") }
        case "chutes":
            Section { Toggle("Require Attested ML-KEM-768 E2EE (fail-closed)", isOn: $settings.chutesE2EEEnabled) }
                header: { Text("Transport") } footer: { Text("Live E2EE session negotiation is not yet wired; turning this on blocks Standard HTTPS fallback with HTTP 501.") }
        default: EmptyView()
        }
    }
}

private struct CompatExternalURL: Identifiable { let url: URL; var id: String { url.absoluteString } }

private struct CompatKeyRow: View {
    let providerID: String; let keychain: ProviderKeychain; let providerLabel: String; let allowNetwork: Bool
    @State private var hasKey = false; @State private var draft = ""; @State private var busy = false; @State private var testing = false
    @State private var errorMessage: String?; @State private var testStatus: (ok: Bool, text: String)?
    @FocusState private var keyFocused: Bool

    private var doorRoute: Door.MacRoute? {
        switch providerID {
        case "prime_inference": .primeInference; case "openrouter": .openRouter; case "engy": .engy
        case "deepinfra": .deepInfra; case "akashml": .akashMl; case "chutes": .chutes; default: nil
        }
    }

    private func saveKey() {
        let k = draft.trimmingCharacters(in: .whitespacesAndNewlines); guard !k.isEmpty, !busy else { return }
        busy = true; errorMessage = nil; testStatus = nil
        Task { defer { busy = false }; do { try await keychain.store(k); draft = ""; hasKey = true } catch { errorMessage = "Couldn't save key to Keychain." } }
    }

    private func testConnection() {
        guard let route = doorRoute, !testing else { return }
        testing = true; testStatus = nil; errorMessage = nil
        let started = ContinuousClock.now
        Task {
            defer { testing = false }
            do {
                let data = try await AppDelegate.compatDoorHTTP(route: route, suffix: "/models", method: "GET", body: nil)
                let ms = Int((started.duration(to: .now).components.seconds * 1000) + (started.duration(to: .now).components.attoseconds / 1_000_000_000_000_000))
                let root = try? JSONSerialization.jsonObject(with: data)
                let count = ((root as? [String: Any])?["data"] as? [Any])?.count ?? (root as? [Any])?.count
                let detail = count.map { " · \($0) models" } ?? ""
                testStatus = (true, "Connected · \(max(1, ms)) ms\(detail)")
            } catch {
                testStatus = (false, error.localizedDescription)
            }
        }
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            if hasKey && draft.isEmpty {
                HStack(spacing: 8) {
                    Text("\(providerLabel) API Key").lineLimit(1); Spacer(minLength: 8)
                    StatusPill("Saved", .ready).fixedSize()
                    if doorRoute != nil {
                        Button(testing ? "Testing…" : "Test", action: testConnection)
                            .controlSize(.small).fixedSize().disabled(busy || testing || !allowNetwork)
                            .tip(allowNetwork ? "Check live API key, transport policy, and model catalog." : "Switch Connections to All modes to test this provider.")
                    }
                    Button("Remove", role: .destructive) {
                        busy = true; errorMessage = nil; testStatus = nil
                        Task { defer { busy = false }; do { try await keychain.remove(); hasKey = false } catch { errorMessage = "Couldn't remove key from Keychain." } }
                    }.controlSize(.small).fixedSize().disabled(busy || testing)
                }
            } else {
                let field = SecureField("Paste key", text: $draft, prompt: Text("Paste key")).labelsHidden().textFieldStyle(.roundedBorder).focused($keyFocused).onSubmit(saveKey).disabled(busy)
                let saveBtn = Button("Save", action: saveKey).controlSize(.small).fixedSize().disabled(busy || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        HStack(spacing: 0) { Text("\(providerLabel) API Key").fixedSize(); Spacer(minLength: 8) }.contentShape(Rectangle()).onTapGesture { if !busy { keyFocused = true } }
                        field.frame(minWidth: 120, maxWidth: 200); saveBtn
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        Text("\(providerLabel) API Key").onTapGesture { if !busy { keyFocused = true } }
                        HStack(spacing: 8) { field; saveBtn }
                    }
                }
            }
            if let testStatus {
                HStack(spacing: 4) {
                    Image(systemName: testStatus.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill").font(.caption2)
                    Text(testStatus.text).font(.caption).fixedSize(horizontal: false, vertical: true)
                }.foregroundStyle(testStatus.ok ? .green : .orange).frame(maxWidth: .infinity, alignment: .leading)
            }
            if let errorMessage { Text(errorMessage).font(.caption).foregroundStyle(.red) }
        }.task(id: providerID) { errorMessage = nil; testStatus = nil; do { hasKey = try await keychain.has() } catch { hasKey = false; errorMessage = "Couldn't read Keychain status." } }
    }
}

@MainActor private protocol KeyMode: AnyObject {
    var hasKey: Bool? { get }
    func find() async throws(Keychain.Failure); func save(_ key: String) async throws(Keychain.Failure); func remove() async throws(Keychain.Failure)
}
extension NearMode: KeyMode {}
extension PhalaMode: KeyMode {}

private struct KeyRow<Mode: KeyMode>: View {
    let mode: Mode; let name: String
    @State private var stage = Stage.reading; @State private var key = ""; @State private var confirmingRemove = false
    enum Stage: Equatable { case reading, unread, shown, replacing, saving, notSaved, removing, notRemoved }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            switch stage {
            case .reading: ProgressView().controlSize(.small).accessibilityLabel("Checking")
            case .unread: HStack(spacing: 2) { StatusPill("Couldn't check", .attention); SymbolButton("Try Again", symbol: "arrow.clockwise") { Task { await read() } }.overhanging() }
            case .shown where mode.hasKey == true, .removing, .notRemoved: saved
            case .shown, .replacing, .saving, .notSaved: field
            }
            if let stop { Text(stop).font(.caption).foregroundStyle(.red) }
        }
        .task { await read() }
        .onChange(of: key) { if stage == .notSaved { stage = mode.hasKey == true ? .replacing : .shown } }
        .alert("Remove Key", isPresented: $confirmingRemove) { Button("Remove", role: .destructive, action: remove); Button("Cancel", role: .cancel) {} }
            message: { Text("\(name) chats can't send until you save a key again.") }
    }

    private var saved: some View {
        HStack(spacing: 2) {
            StatusPill("Saved", .ready)
            if stage == .removing { ProgressView().controlSize(.small).accessibilityLabel("Removing") }
            else { SymbolButton("Replace", symbol: "pencil") { stage = .replacing }.overhanging(); SymbolButton("Remove", symbol: "trash") { confirmingRemove = true }.overhanging() }
        }
    }

    private var field: some View {
        HStack(spacing: 6) {
            SecureField("\(name) key", text: $key, prompt: Text("\(name) key")).labelsHidden().textFieldStyle(.roundedBorder).accessibilityLabel("\(name) API key").frame(minWidth: 110, maxWidth: 220).onSubmit(save).disabled(stage == .saving)
            if stage == .saving { ProgressView().controlSize(.small).accessibilityLabel("Saving") }
            else { if mode.hasKey == true { Button("Cancel") { key = ""; stage = .shown }.fixedSize() }; Button("Save", action: save).fixedSize().disabled(key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) }
        }
    }

    private var stop: String? { stage == .notSaved ? "Couldn't save the key." : (stage == .notRemoved ? "Couldn't remove the key." : nil) }
    private func read() async { stage = .reading; do { try await mode.find(); stage = .shown } catch { stage = .unread } }
    private func save() { let typed = key.trimmingCharacters(in: .whitespacesAndNewlines); guard !typed.isEmpty else { return }; stage = .saving; Task { do { try await mode.save(typed); key = ""; stage = .shown } catch { stage = .notSaved } } }
    private func remove() { stage = .removing; Task { do { try await mode.remove(); stage = .shown } catch { stage = .notRemoved } } }
}
