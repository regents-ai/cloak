import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import CloakSupervisor
import SwiftUI

struct PrivateCloudDisabledPane: View {
    let profile: SecurityProfile; var offlineSession: Bool = false; let showGeneral: () -> Void
    var body: some View {
        Form {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: (offlineSession ? SecurityProfile.localOnly : profile).symbol)
                        .font(.title2).foregroundStyle(.orange).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 6) {
                        TMFlowLayout(spacing: 8) {
                            Text("Cloud").font(.headline)
                            CalmStatusLabel("Off", .off).fixedSize()
                        }
                        Text(
                            offlineSession
                                ? "Strict Offline Session is active — all cloud providers and wallets "
                                  + "are paused until you end the offline session."
                                : "\(profile.title) turns off every cloud provider and wallet."
                        )
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        TMFlowLayout(spacing: 8) {
                            if !offlineSession {
                                Button("Switch to Cloud Mode") {
                                    AppSettings.standard.securityProfile = .privateCloud
                                }
                                .buttonStyle(.cloakProminent).controlSize(.small)
                            }
                            Button("Open Connections…", action: showGeneral)
                                .buttonStyle(.bordered).controlSize(.small)
                        }
                    }
                }.padding(.vertical, 4)
            }
            if !offlineSession {
                Section {
                    BoundlessPlansPromoRow(settings: .standard)
                }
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
    @State private var primeTeamDraft = ""
    @State private var engyRegionsDraft = ""
    @State private var routingWarning: String?
    @State private var reviewingWalletTerms = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var allowedProviders: [SettingsView.CloudProviderTab] { SettingsView.CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.effectiveSecurityProfile) } }
    private var activeProvider: SettingsView.CloudProviderTab { allowedProviders.contains(selectedProvider) ? selectedProvider : (allowedProviders.first ?? .zkapi) }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private var fixtures: BreakUIStore { .shared }
    private var activeWallet: Wallet { fixtures.cloudBoundlessWallet(supervisor: supervisor, settings: settings) ?? wallet }
    private var activeSurplus: SurplusMode { fixtures.cloudSurplusMode(supervisor: supervisor, settings: settings) ?? surplusMode }
    private var activeVenice: VeniceMode { fixtures.cloudVeniceMode(supervisor: supervisor, settings: settings) ?? veniceMode }
    private var activeNear: NearMode { fixtures.cloudNearMode(near: nearMode.near, supervisor: supervisor, settings: settings) ?? nearMode }
    private var activePhala: PhalaMode? {
        fixtures.cloudPhalaMode(near: nearMode.near, supervisor: supervisor, settings: settings) ?? AppDelegate.current?.phalaMode
    }
    #else
    private var activeWallet: Wallet { wallet }
    private var activeSurplus: SurplusMode { surplusMode }
    private var activeVenice: VeniceMode { veniceMode }
    private var activeNear: NearMode { nearMode }
    private var activePhala: PhalaMode? { AppDelegate.current?.phalaMode }
    #endif

    var body: some View {
        let running = supervisor.phase == .running, tokenReady = !settings.tokenTor || running, traces = nearMode.traces
        Group {
            if !settings.effectiveSecurityProfile.allowsAnyCloud {
                PrivateCloudDisabledPane(profile: settings.securityProfile, offlineSession: settings.offlineSessionEnforced, showGeneral: showGeneral)
            } else {
                ScrollViewReader { proxy in
                    Form {
                        if settings.effectiveSecurityProfile == .anonCloud {
                            Section {
                                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 8, trailingWrap: .trailing) {
                                    HStack(alignment: .top, spacing: 8) {
                                        Image(systemName: "theatermasks").foregroundStyle(.secondary).accessibilityHidden(true)
                                        Text("Only Anon Inference and Wallets are on under \(settings.effectiveSecurityProfile.title).").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                    }
                                } trailing: {
                                    HStack(spacing: 6) {
                                        Button("Switch to Cloud Mode") {
                                            settings.securityProfile = .privateCloud
                                        }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                                        Button("Change…", action: showGeneral).controlSize(.small).fixedSize()
                                    }
                                }
                            }
                        }
                        switch activeProvider {
                        case .wallets: EmptyView()
                        case .boundless: tokenRail(.boundless, ready: tokenReady) {
                            WalletSections(wallet: activeWallet, running: tokenReady)
                        }
                        case .surplus: tokenRail(.surplus, ready: tokenReady) {
                            SurplusFundsSections(surplus: activeSurplus, settings: settings, running: tokenReady)
                        }
                        case .venice: tokenRail(.venice, ready: tokenReady) {
                            VeniceFundsSections(venice: activeVenice, settings: settings, running: tokenReady, isVisible: true)
                        }
                        case .near: nearSections(activeNear)
                        case .phala: if let phala = activePhala { phalaSections(phala) }
                        case .blackthorn:
                            BlackthornPane(settings: settings, supervisor: supervisor, isVisible: true, showFunds: showFunds)
                        case .pearl, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .malibu, .chutes:
                            if let spec = Self.compatMeta[activeProvider] { compatSections(providerID: spec.id, keychain: spec.kc, route: spec.route, running: running, note: spec.note) }
                        case .gray:
                            GrayPane(
                                mode: .cloud,
                                settings: settings,
                                supervisor: supervisor,
                                isVisible: activeProvider == .gray,
                                showFunds: showFunds
                            )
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
                            else {
                                if !running { Section { StartRow(supervisor: supervisor, download: download, showDetails: showStatus) } }
                                #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                                VWallet(payer: BreakUIStore.shared.cloudZkAPIPayer(queue: payer.queue) ?? payer, settings: settings, running: BreakUIStore.shared.isActive ? true : running)
                                #else
                                VWallet(payer: payer, settings: settings, running: running)
                                #endif
                            }
                        }
                        if [.boundless, .surplus, .venice, .orbio, .openGradient, .zkapi].contains(activeProvider) {
                            let modes = SettingsView.CloudPrivacyTaxonomy.evaluate(settings: settings, torRunning: running).modes(for: activeProvider)
                            if !modes.isEmpty {
                                Section {
                                    if activeProvider == .boundless {
                                        DisclosureGroup("Privacy") { ProviderPrivacyModesView(modes: modes) }
                                    } else { ProviderPrivacyModesView(modes: modes) }
                                }
                            }
                        }
                    }
                    .onChange(of: payer.review) { _, review in guard activeProvider == .zkapi, review != nil else { return }; DispatchQueue.main.async { withAnimation(reduceMotion ? nil : Motion.settle) { proxy.scrollTo("v-review-actions", anchor: .bottom) } } }
                    .onChange(of: payer.stop) { _, stop in guard activeProvider == .zkapi, stop != nil else { return }; DispatchQueue.main.async { withAnimation(reduceMotion ? nil : Motion.settle) { proxy.scrollTo("v-stop-banner", anchor: .center) } } }
                    .onChange(of: BoundlessTourController.shared.scrollNonce) { _, _ in
                        guard activeProvider == .boundless,
                              let anchor = BoundlessTourController.shared.pendingScrollAnchor else { return }
                        withAnimation(reduceMotion ? nil : Motion.settle) {
                            proxy.scrollTo(anchor.scrollID, anchor: .center)
                        }
                    }
                }
            }
        }
        .onAppear {
            if !allowedProviders.contains(selectedProvider), let first = allowedProviders.first { selectedProvider = first }
            syncRoutingDrafts()
        }
        .sheet(isPresented: $reviewingWalletTerms) {
            WalletTermsGateView(settings: settings) { reviewingWalletTerms = false }
        }
        .onChange(of: settings.walletTermsAccepted) { _, accepted in
            if accepted { reviewingWalletTerms = false }
        }
        .onChange(of: selectedProvider) { _, _ in
            showProviderAdvanced = false
            syncRoutingDrafts()
        }
        .onChange(of: settings.effectiveSecurityProfile) { _, _ in if !allowedProviders.contains(selectedProvider), let first = allowedProviders.first { selectedProvider = first } }
        .task(id: [
            activeProvider.rawValue,
            settings.boundlessRail.rawValue,
            "\(settings.walletTermsAccepted)",
            "\(settings.offlineSessionEnforced)",
            "\(running)",
            "\(tokenReady)",
        ].joined(separator: "-")) { refreshActiveProvider() }
        .alert("Remove \(traces.exportedCount.formatted()) exported \(traces.exportedCount == 1 ? "trace" : "traces")", isPresented: $confirmingDisableTraces) {
            Button("Remove Traces", role: .destructive) { traces.setEnabled(false, deleteFiles: true) }; Button("Cancel", role: .cancel) {}
        } message: { Text("The copies in Cloak's Traces folder are deleted. Traces already sent stay with Trace Commons until you withdraw them there.") }
        .cloakExternalBrowserSheet($pendingExternalURL)
    }

    @ViewBuilder private func tokenRail<Content: View>(
        _ spec: IntegrationCardSpec, ready: Bool, @ViewBuilder content: () -> Content
    ) -> some View {
        PrivateCloudBrandHeader(spec: spec, showFunds: showFunds)
        if spec.id == IntegrationCardSpec.boundless.id {
            Section {
                TokenTorToggleRow(settings: settings)
                if !ready {
                    DisclosureGroup("Set up Tor") { StartRow(supervisor: supervisor, download: download, showDetails: showStatus) }
                }
            }
            if settings.boundlessRail == .key || settings.walletTermsAccepted { content() }
            else {
                if ready, let payments = AppDelegate.current?.boundless, payments.rail.isBase {
                    Section { BoundlessModelRow(payments: payments) }
                }
                Section { walletTermsPrompt }
            }
        } else {
            if !ready { Section { StartRow(supervisor: supervisor, download: download, showDetails: showStatus) } }
            content()
            Section {
                SettingsDisclosureButton(title: "Connection · \(settings.tokenTor ? "Tor" : "Direct")", isExpanded: $showProviderAdvanced)
                if showProviderAdvanced { TokenTorToggleRow(settings: settings) }
            }
        }
    }

    @ViewBuilder private func nearSections(_ activeNear: NearMode) -> some View {
        let traces = activeNear.traces
        let ctx = SettingsView.CloudPrivacyTaxonomy.Context(settings: settings, torRunning: supervisor.phase == .running)
        PrivateCloudBrandHeader(spec: .near, showFunds: showFunds)
        if settings.nearTor && supervisor.torSocket == nil {
            Section { InlineStartTorBanner(message: "NEAR AI is configured to route through Tor. Start Tor or turn off Tor for NEAR below.", supervisor: supervisor, settings: settings) }
        }
        Section { PrivacyFactMatrixView(providerID: "near", context: ctx) }
        Section { Row("Key", note: "Your API key from cloud.near.ai, kept in macOS Keychain. NEAR ties requests to your account.") { CloudAPIKeyRow(ops: .forMode(activeNear, id: "near", label: "NEAR AI")) } }
            footer: { if activeNear.hasKey != true { Text("Get a free or paid key at [cloud.near.ai](https://cloud.near.ai).") } }
        Section {
            Row("Share traces", note: "Saves the NEAR AI chats you choose to Cloak's Traces folder, to hand on at gateway.near.ai.") {
                Switch("Share traces", isOn: Binding(get: { settings.nearShareTraces }, set: { on in
                    if on { traces.setEnabled(true) } else if traces.exportedCount > 0 { confirmingDisableTraces = true } else { traces.setEnabled(false) }
                }))
            }
            if settings.nearShareTraces {
                LabeledContent("Traces folder") {
                    HStack(spacing: 4) {
                        Text(traces.exportedCount == 0 ? "Empty" : "\(traces.exportedCount.formatted()) exported").foregroundStyle(.secondary).monospacedDigit()
                        SymbolButton(copiedTracesPath ? "Copied Path" : "Copy Path", symbol: copiedTracesPath ? "checkmark" : "doc.on.doc") {
                            traces.copyFolderPath()
                            copiedTracesPath = true
                            Task {
                                try? await Task.sleep(for: .seconds(1.5))
                                copiedTracesPath = false
                            }
                        }.overhanging()
                        SymbolButton("Show in Finder", symbol: "folder") { traces.revealInFinder() }.overhanging()
                    }
                }
            }
        } footer: { Text("Cloak keeps chats encrypted end to end and uploads nothing. Add this folder as Exported traces at [gateway.near.ai](https://gateway.near.ai).") }
        Section {
            HStack(spacing: 6) {
                let nearLabel: (NearModel) -> String = { m in
                    let isNew = CloudModelFreshnessStore.shared.badge(provider: "near", modelID: m.id, inlineCreatedAt: m.createdAt) != nil
                    return isNew ? "[New] \(m.name)" : m.name
                }
                SettingsMenuRow("Model", value: nearLabel(activeNear.selectedModel), selection: $settings.nearModel, note: "Private models on NEAR's verified secure hardware. Third-party incognito models are left out.") {
                    ForEach(activeNear.standardModels) { Text(nearLabel($0)).tag($0.id) }
                    if !activeNear.redTeamModels.isEmpty { Divider(); ForEach(activeNear.redTeamModels) { Text(nearLabel($0)).tag($0.id) } }
                }
                if activeNear.loadingModels { ProgressView().controlSize(.small) }
                else {
                    Button { Task { await activeNear.refreshModels(force: true) } } label: { Label("Refresh", systemImage: "arrow.clockwise").labelStyle(.iconOnly) }
                        .buttonStyle(.borderless).controlSize(.small).fixedSize().accessibilityLabel("Refresh NEAR models").disabled(activeNear.route == nil)
                        .tip(activeNear.route == nil ? "Start Tor to refresh models over Tor, or turn off Tor for NEAR below." : "Fetch the latest NEAR AI model catalog.")
                }
            }
            HStack(spacing: 6) {
                if let freshness = CloudModelFreshnessStore.shared.badge(provider: "near", modelID: activeNear.selectedModel.id, inlineCreatedAt: activeNear.selectedModel.createdAt) {
                    CloudModelNewBadge(badge: freshness)
                }
                if let privacy = CloudModelServingPlanner.privacyBadge(for: CloudModelServingPlanner.Context(
                    providerID: "near", providerTitle: "NEAR AI", modelID: activeNear.selectedModel.id, modelName: activeNear.selectedModel.name, torEnabled: settings.nearTor
                )) {
                    CloudModelPrivacyPill(badge: privacy)
                }
                Spacer(minLength: 0)
            }
            if !activeNear.selectedModel.compactSummary.isEmpty {
                LabeledContent("Details") { Text(activeNear.selectedModel.compactSummary).font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true) }
            }
            if let err = activeNear.modelsError {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 8, trailingWrap: .trailing) {
                    Text(verbatim: err).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    Button(activeNear.loadingModels ? "Retrying…" : "Try Again") { Task { await activeNear.refreshModels(force: true) } }
                        .controlSize(.small).fixedSize().disabled(activeNear.loadingModels || activeNear.route == nil)
                }
            }
            Row(
                "Hardware check",
                note: activeNear.proof.map { "Checked \(CloakDateFormat.relative($0.passedAt))" }
                    ?? "Verifies NEAR's Intel TDX + NVIDIA GPU quotes now."
            ) {
                HStack(spacing: 6) {
                    if activeNear.checking != nil { ProgressView().controlSize(.small).accessibilityLabel("Checking") }
                    else if activeNear.proof != nil {
                        let stale = activeNear.isProofStale()
                        CalmStatusLabel(stale ? "Stale" : "Verified", stale ? .attention : .ready, truncatable: false)
                    } else if activeNear.checkStop != nil { CalmStatusLabel("Failed", .attention, truncatable: false) }
                    Button("Verify Now") { Task { await activeNear.check(fresh: true) } }
                        .controlSize(.small).fixedSize().disabled(activeNear.checking != nil || activeNear.route == nil)
                }
            }
            if let proof = activeNear.proof {
                let keyBits = [
                    proof.modelKeyFingerprint.map { "key \($0)" },
                    proof.gatewayTlsFingerprint.map { "tls \($0)" },
                ].compactMap { $0 }.joined(separator: " · ")
                Text(verbatim: keyBits.isEmpty ? proof.hardwareSummary : "\(proof.hardwareSummary) · \(keyBits)")
                    .font(.caption.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else if let stop = activeNear.checkStop {
                Text(verbatim: stop.words(viaTor: settings.nearTor))
                    .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            SettingsDisclosureButton(
                title: "Connection & Signatures · \(settings.nearTor ? "Tor" : "Direct")",
                isExpanded: $showProviderAdvanced
            )
            if showProviderAdvanced {
                Row(
                    "Route through Tor",
                    note: settings.nearTor
                        ? "Currently using Tor. Providers can not see your IP address."
                        : "Currently using direct HTTPS. Providers can see your IP address."
                ) { Switch("Route through Tor", isOn: $settings.nearTor) }
                Row(
                    "Require response signature",
                    note: "Verifies NEAR's Ed25519 signature over every reply and withholds unsigned responses."
                ) { Switch("Require response signature", isOn: $settings.nearRequireSignature) }
                SettingsMenuRow(
                    "Proof freshness",
                    value: settings.proofFreshness.title,
                    selection: $settings.proofFreshness,
                    note: "How long a verified hardware check stays fresh before re-checking."
                ) {
                    ForEach(ProofFreshness.allCases) { Text($0.title).tag($0) }
                }
                Row(
                    "Encryption",
                    note: "Cloak encrypts your whole request on this Mac. "
                        + "Only the attested NEAR servers holding the verified key can open it."
                ) { Text(Near.encryptionLabel).foregroundStyle(.secondary) }
            }
        } footer: {
            HStack(spacing: 4) {
                Text("NEAR's hardware check proves the server and its key, not model weights or host non-retention.")
                    .fixedSize(horizontal: false, vertical: true)
                InfoButton("About NEAR") { LinkNote(text: "Hardware attestation verifies the enclave server and its Ed25519 signing and encryption key, not model weights. Powered by [NEAR AI Cloud](https://cloud.near.ai), [NEAR AI Gateway](https://gateway.near.ai), [Trace Commons](https://github.com/TraceCommons/trace-commons) and [Dstack](https://github.com/Dstack-TEE/dstack).") }
            }
        }
    }

    @ViewBuilder private func phalaSections(_ phala: PhalaMode) -> some View {
        PrivateCloudBrandHeader(spec: .phala, showFunds: showFunds)
        if settings.tokenTor && supervisor.torSocket == nil {
            Section { InlineStartTorBanner(message: "Phala goes through Tor, and Tor isn't running.", supervisor: supervisor, settings: settings) }
        }
        Section { PrivacyFactMatrixView(providerID: "phala", context: SettingsView.CloudPrivacyTaxonomy.Context(settings: settings, torRunning: supervisor.phase == .running)) }
        Section { Row("Key", note: "Your Phala API key, kept in macOS Keychain. Phala ties requests to your account.") { CloudAPIKeyRow(ops: .forMode(phala, id: "phala", label: "Phala")) } }
            footer: { if phala.hasKey != true { Text("Get a key at [cloud.phala.com](https://cloud.phala.com).") } }
        Section {
            HStack(spacing: 6) {
                let phalaLabel: (PhalaModel) -> String = { m in
                    let isNew = CloudModelFreshnessStore.shared.badge(provider: "phala", modelID: m.id, inlineCreatedAt: m.createdAt) != nil
                    return isNew ? "[New] \(m.name)" : m.name
                }
                SettingsMenuRow("Model", value: phalaLabel(phala.selectedModel), selection: Binding(get: { phala.selectedModelID }, set: { settings.setCompatModel($0, for: .phala) }), note: "Open models Phala serves on checked hardware.") {
                    ForEach(phala.standardModels) { Text(phalaLabel($0)).tag($0.id) }
                    if !phala.uncensoredModels.isEmpty { Divider(); ForEach(phala.uncensoredModels) { Text(phalaLabel($0)).tag($0.id) } }
                }
                if phala.loadingModels { ProgressView().controlSize(.small) }
                else {
                    Button { Task { await phala.refreshModels(force: true) } } label: { Label("Refresh", systemImage: "arrow.clockwise").labelStyle(.iconOnly) }
                        .buttonStyle(.borderless).controlSize(.small).fixedSize().accessibilityLabel("Refresh Phala models").disabled(phala.route == nil)
                        .tip(phala.route == nil ? "Start Tor to refresh models over Tor, or turn off Tor below." : "Fetch the latest Phala model catalog.")
                }
            }
            HStack(spacing: 6) {
                if let freshness = CloudModelFreshnessStore.shared.badge(provider: "phala", modelID: phala.selectedModel.id, inlineCreatedAt: phala.selectedModel.createdAt) {
                    CloudModelNewBadge(badge: freshness)
                }
                if let privacy = CloudModelServingPlanner.privacyBadge(for: CloudModelServingPlanner.Context(
                    providerID: "phala", providerTitle: "Phala", modelID: phala.selectedModel.id, modelName: phala.selectedModel.name, torEnabled: settings.tokenTor
                )) {
                    CloudModelPrivacyPill(badge: privacy)
                }
                Spacer(minLength: 0)
            }
            if let err = phala.modelsError {
                HStack(spacing: 8) {
                    Text(verbatim: err).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true); Spacer(minLength: 8)
                    Button(phala.loadingModels ? "Retrying…" : "Try Again") { Task { await phala.refreshModels(force: true) } }
                        .controlSize(.small).fixedSize().disabled(phala.loadingModels || phala.route == nil)
                }
            }
            Row("Check", note: phala.proof.map { "Code \($0.commit)" } ?? "Checks Phala's gateway hardware and public code now.") {
                HStack(spacing: 6) {
                    if phala.checking { ProgressView().controlSize(.small).accessibilityLabel("Checking") }
                    else if phala.proof != nil { CalmStatusLabel("Verified", .ready, truncatable: false) }
                    else if phala.checkStop != nil { CalmStatusLabel("Failed", .attention, truncatable: false) }
                    Button("Check") { Task { await phala.check() } }.controlSize(.small).fixedSize().disabled(phala.checking || phala.route == nil)
                }
            }
            if let proof = phala.proof {
                Text(verbatim: "dstack KMS verified · compose \(proof.composeSha256.prefix(12))… · keyset \(proof.keysetDigest.prefix(12))…")
                    .font(.caption.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else if let stop = phala.checkStop {
                Text(verbatim: PhalaMode.words(for: stop, viaTor: settings.tokenTor)).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            TokenTorToggleRow(settings: settings)
        } footer: { Text("Phala's hardware check proves the gateway and its public code, not the model.") }
    }

    private var walletTermsPrompt: some View {
        LabeledContent("Beta Wallet Terms") {
            Button("Review Terms…") { reviewingWalletTerms = true }
                .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
        }
    }

    private func refreshActiveProvider() {
        guard settings.effectiveSecurityProfile.allowsAnyCloud else { return }
        let running = supervisor.phase == .running, tokenReady = !settings.tokenTor || running
        switch activeProvider {
        case .wallets, .blackthorn, .pearl, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .malibu, .gray, .chutes:
            break
        case .boundless:
            guard settings.walletTermsAccepted, settings.boundlessRail == .tempo else { return }
            Task { await wallet.ensureLoaded() }
        case .near: nearMode.traces.refreshAsync(); Task { await nearMode.refreshModels() }
        case .phala: if let phala = AppDelegate.current?.phalaMode { Task { await phala.refreshModels() } }
        case .surplus: if (settings.surplusPays == .key || settings.walletTermsAccepted) && tokenReady { Task { await surplusMode.refresh() } }
        case .venice: if (settings.venicePays == .key || settings.walletTermsAccepted) && tokenReady { Task { await veniceMode.refresh() } }
        case .zkapi: if settings.walletTermsAccepted && running { payer.follow() }
        case .orbio: AppDelegate.current?.orbioMode.refreshStatusAsync()
        case .openGradient: AppDelegate.current?.openGradientMode.refreshAll()
        }
    }

    private func syncRoutingDrafts() {
        primeTeamDraft = settings.primeTeamID
        engyRegionsDraft = settings.engyAllowedRegions.joined(separator: ", ")
        routingWarning = nil
    }

    private static let compatMeta: [SettingsView.CloudProviderTab: (id: String, kc: ProviderKeychain, route: Door.MacRoute, note: String)] = [
        .primeInference: ("prime_inference", .prime, .primeInference, "Prime Hosted vs Prime Gateway provenance is kept separate. Local spend caps apply on this Mac only."),
        .openRouter: ("openrouter", .openrouter, .openRouter, "Hard provider allowlist (allow_fallbacks: false), plugins disabled by default, zero attribution headers by default."),
        .engy: ("engy", .engy, .engy, "Independent zero-retention, region, and TOPLOC proof toggles. Stops instead of relaxing constraints if no matching worker is available; TOPLOC checks model math, not hardware privacy."),
        .deepInfra: ("deepinfra", .deepinfra, .deepInfra, "Direct OpenAI-compatible serving host. Direct-host zero retention excludes third-party routed models (tagged in the model picker)."),
        .akashMl: ("akashml", .akashml, .akashMl, "Direct AkashML host. Transient inputs with up to 30-day error-log exception; verification status: none."),
        .malibu: ("malibu", .malibu, .malibu, "Apple Silicon provider network (1M free tokens/day on GLM 5.3 Flash Uncensored). Serving hosts see plaintext; weight hashes are verified, not compute integrity or TEE proofs."),
        .chutes: ("chutes", .chutes, .chutes, "Standard HTTPS is active — selecting a TEE model here does not enable client-side encryption. Requiring encrypted enclaves pauses chat instead of falling back."),
        .pearl: ("pearl", .pearl, .pearl, "Prepaid USD credits (HTTP 402 on exhaustion). Store prompts: Unknown / user declared — verify in platform.pearlresearch.ai. Dynamic GET /models with zero silent fallback."),
    ]

    @ViewBuilder private func compatSections(providerID: String, keychain: ProviderKeychain, route: Door.MacRoute, running: Bool, note: String) -> some View {
        let ctx = SettingsView.CloudPrivacyTaxonomy.Context(settings: settings, torRunning: running)
        Section {
            HStack(spacing: 10) {
                CloudProviderLogo(provider: activeProvider, size: 20).frame(width: 32, height: 32).background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: activeProvider.title).font(.headline).lineLimit(1).truncationMode(.tail)
                    if let host = activeProvider.websiteURL?.host() {
                        Text(verbatim: host).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(host)
                    }
                }.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                if let url = activeProvider.websiteURL {
                    Button { pendingExternalURL = url } label: { HStack(spacing: 4) { Text("Website").font(.caption); Image(systemName: "arrow.up.right").flipsForRightToLeftLayoutDirection(true).font(.caption2.weight(.semibold)) } }
                        .buttonStyle(.bordered).controlSize(.small).fixedSize().tip(url.absoluteString).accessibilityLabel("Open \(activeProvider.title) website")
                }
            }
        }
        if providerID == "prime_inference" && settings.primeTor && !running {
            Section { InlineStartTorBanner(message: "Prime Inference is set to route through Tor, and Tor isn't running.", supervisor: supervisor, settings: settings) }
        }
        if providerID == "pearl" && settings.pearlTor && !running {
            Section { InlineStartTorBanner(message: "Pearl is set to route through Tor, and Tor isn't running.", supervisor: supervisor, settings: settings) }
        }
        Section { PrivacyFactMatrixView(providerID: providerID, context: ctx) }
        Section {
            CloudAPIKeyRow(ops: .forCompat(id: providerID, keychain: keychain, route: route, label: activeProvider.title, allowNetwork: settings.effectiveSecurityProfile.allowsTokenInference, torBlocked: (providerID == "prime_inference" && settings.primeTor && !running) || (providerID == "pearl" && settings.pearlTor && !running), chutesE2EE: providerID == "chutes" && settings.chutesE2EEEnabled))
        } footer: { Text(providerID == "chutes" && settings.chutesE2EEEnabled ? "Encrypted enclave sessions aren't available yet — Chutes chat stays paused instead of falling back to Standard HTTPS." : note) }
        compatRoutingSection(providerID: providerID)
    }

    @ViewBuilder private func compatRoutingSection(providerID: String) -> some View {
        let csv = { (get: @escaping () -> [String], set: @escaping ([String]) -> Void) in
            Binding<String>(get: { get().joined(separator: ", ") }, set: { set($0.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }) })
        }
        switch providerID {
        case "prime_inference":
            Section("Routing") {
                Toggle("Route Prime through Tor (experimental)", isOn: $settings.primeTor)
                Toggle("Show Prime Gateway models", isOn: $settings.primeShowGatewayModels)
                LabeledContent("Team ID") {
                    TextField("", text: Binding(get: { primeTeamDraft }, set: { raw in
                        primeTeamDraft = raw
                        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                        if t.contains(where: \.isWhitespace) {
                            routingWarning = "Team ID cannot contain spaces (not saved)."
                        } else {
                            settings.primeTeamID = t
                            routingWarning = nil
                        }
                    }), prompt: Text("Optional X-Prime-Team-ID")).labelsHidden().textFieldStyle(.roundedBorder).multilineTextAlignment(.leading).frame(maxWidth: 220)
                }
                if let routingWarning { Text(verbatim: routingWarning).font(.caption).foregroundStyle(.orange) }
            }
        case "openrouter":
            Section {
                Toggle("Request ZDR endpoints (allow_fallbacks: false)", isOn: $settings.openrouterRequireZDR)
                LabeledContent("Allowed hosts") { TextField("", text: csv({ settings.openrouterAllowedHosts }, { settings.openrouterAllowedHosts = $0 }), prompt: Text("e.g. DeepInfra, Together")).labelsHidden().textFieldStyle(.roundedBorder).multilineTextAlignment(.leading).frame(maxWidth: 240) }
                Toggle("Send Cloak attribution headers", isOn: $settings.openrouterAttribution)
            } header: { Text("Routing & ZDR") } footer: { Text("Always disables plugins by default. Verify Safety Retention is off at [openrouter.ai/settings/privacy](https://openrouter.ai/settings/privacy) for strict ZDR.") }
        case "engy":
            Section {
                Toggle("Require Certified Zero Retention", isOn: $settings.engyRequireZDR).tip("Sends provider.zdr = true and blocks with HTTP 503 if no eligible worker exists.")
                Toggle("Request TOPLOC proof (unverified)", isOn: $settings.engyRequestTOPLOC).tip("Requests a TOPLOC proof receipt. Cloak records it as received (not locally verified).")
                LabeledContent("Allowed regions") {
                    TextField("", text: Binding(get: { engyRegionsDraft }, set: { raw in
                        engyRegionsDraft = raw
                        let parts = raw.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
                        let bad = parts.filter { $0.wholeMatch(of: /^[A-Za-z]{2}(-[A-Za-z0-9]+)*$/) == nil }
                        if bad.isEmpty {
                            settings.engyAllowedRegions = parts
                            routingWarning = nil
                        } else {
                            routingWarning = "Invalid region code(s) not saved: \(bad.joined(separator: ", ")). Use codes like eu, us, or eu-west."
                        }
                    }), prompt: Text("e.g. eu, us")).labelsHidden().textFieldStyle(.roundedBorder).multilineTextAlignment(.leading).frame(maxWidth: 220)
                }
                if let routingWarning { Text(verbatim: routingWarning).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
            } header: { Text("Routing & Zero Retention") } footer: { Text("If no Engy worker matches your retention or region settings, Cloak stops instead of relaxing them. TOPLOC proofs are recorded as unverified.") }
        case "deepinfra", "akashml":
            Section("Default Model") {
                LabeledContent("Chat model") {
                    Text(verbatim: settings.compatModel(for: providerID == "deepinfra" ? .deepInfra : .akashMl))
                        .font(.callout.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
            }
        case "malibu":
            let store = AppDelegate.current?.malibuStore
            let currentModel = settings.compatModel(for: .malibu)
            let choices = store?.availableModelIDs() ?? [currentModel]
            let allChoices = choices.contains(currentModel) ? choices : [currentModel] + choices
            Section {
                Picker("Chat model", selection: Binding(
                    get: { settings.compatModel(for: .malibu) },
                    set: { settings.setCompatModel($0, for: .malibu) }
                )) {
                    ForEach(allChoices, id: \.self) { id in
                        Text(verbatim: id).tag(id)
                    }
                }
                LabeledContent("Agent routing") {
                    HStack(spacing: 8) {
                        if settings.doorPayment == .malibu {
                            CalmStatusLabel("Active Default", .ready, truncatable: false)
                        } else {
                            Button("Route Agents via Malibu") {
                                settings.doorPayment = .malibu
                            }
                            .controlSize(.small)
                            .disabled(!settings.effectiveSecurityProfile.allowsTokenInference || settings.offlineSessionEnforced)
                        }
                        if let store {
                            Button(store.isRefreshing ? "Refreshing…" : "Refresh Pool") {
                                store.refreshPublicTelemetry(settings: settings)
                            }
                            .controlSize(.small)
                            .disabled(!store.canUseNetwork(settings: settings) || store.isRefreshing)
                        }
                    }
                }
                if let store, store.canUseNetwork(settings: settings), let st = store.status {
                    LabeledContent("Live pool") {
                        Text(verbatim: "\(st.pool.ready)/\(st.pool.totalProviders) Apple Silicon hosts ready")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
                LabeledContent("Apple Silicon MLX Host") {
                    Button("Open Host Workbench…") {
                        AppDelegate.current?.mainSelection.localWorkTab = .malibu
                        AppDelegate.current?.showMain(sphere: .localWork)
                    }
                    .controlSize(.small)
                }
                if let signupURL = URL(string: "https://api.malibu.tech/auth/github/start") {
                    LabeledContent("Free API key") {
                        Button("Get Malibu Key (GitHub)…") {
                            pendingExternalURL = signupURL
                        }
                        .controlSize(.small)
                    }
                }
                Toggle("Send Cloak attribution headers (optional)", isOn: $settings.malibuAttribution)
            } header: {
                Text("Default Model, Routing & Attribution")
            } footer: {
                Text(
                    "New Malibu accounts include 1M free tokens/day on GLM 5.3 Flash Uncensored. "
                        + "Attribution headers are off by default and disabled outside All modes."
                )
            }
        case "chutes":
            Section {
                Toggle("Require encrypted enclave (E2EE)", isOn: $settings.chutesE2EEEnabled)
                    .tip("Requires attested ML-KEM-768 E2EE. Stops with HTTP 501 until live session negotiation ships.")
            } header: { Text("Transport") } footer: {
                Text("End-to-end encrypted sessions aren't available yet. Turning this on pauses Chutes chat instead of falling back to Standard HTTPS.")
            }
        case "pearl":
            let residency = PearlResidency(rawValue: settings.pearlResidency) ?? .global
            let posture = PearlStorePromptsPosture(rawValue: settings.pearlStorePrompts) ?? .unknownUserDeclared
            Section {
                LabeledContent("Residency") { Text(verbatim: residency.title).foregroundStyle(.secondary) }
                LabeledContent("Data Posture") { Text(verbatim: posture.pickerTitle).foregroundStyle(.secondary) }
                LabeledContent("Tor Routing") {
                    let torText = Text(settings.pearlTor ? "Via Tor (pauses if Tor is stopped)" : "Direct HTTPS")
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if settings.pearlTor && supervisor.torSocket == nil {
                        let directBtn = Button("Use Direct HTTPS") {
                            settings.pearlTor = false
                            PearlStore.syncViaTor(false)
                        }.controlSize(.small).fixedSize()
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) {
                                torText.fixedSize()
                                directBtn
                            }
                            VStack(alignment: .trailing, spacing: 4) {
                                torText
                                directBtn
                            }
                        }
                    } else {
                        torText
                    }
                }
                TMFlowLayout(spacing: 8) {
                    Button("Configure in Pearl Workspace…") {
                        AppDelegate.current?.mainSelection.localWorkTab = .pearl
                        AppDelegate.current?.mainSelection.navigate(to: .localWork)
                    }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                    Button("Top Up Credits…") { pendingExternalURL = PearlConstants.dashboardURL }.controlSize(.small).fixedSize()
                }
            } header: { Text("Residency & Workspace") }
            footer: { Text(verbatim: "\(posture.honestyLabel). Prepaid USD billing via platform.pearlresearch.ai (no crypto wallet).") }
        default: EmptyView()
        }
    }
}


@MainActor private protocol KeyMode: AnyObject {
    var hasKey: Bool? { get }
    func find() async throws(Keychain.Failure); func save(_ key: String) async throws(Keychain.Failure); func remove() async throws(Keychain.Failure)
}
extension NearMode: KeyMode {}
extension PhalaMode: KeyMode {}

struct CloudAPIKeyRow: View {
    @MainActor
    struct Ops {
        let id: String
        let label: String
        let inlineLabel: Bool
        let confirmRemove: Bool
        let route: Door.MacRoute?
        let allowNetwork: Bool
        let torBlocked: Bool
        let chutesE2EE: Bool
        let load: @MainActor () async throws -> Bool
        let save: @MainActor (String) async throws -> Void
        let remove: @MainActor () async throws -> Void

        fileprivate static func forMode<M: KeyMode>(_ mode: M, id: String, label: String) -> Ops {
            Ops(
                id: id,
                label: label,
                inlineLabel: false,
                confirmRemove: true,
                route: nil,
                allowNetwork: false,
                torBlocked: false,
                chutesE2EE: false,
                load: {
                    try await mode.find()
                    return mode.hasKey == true
                },
                save: { try await mode.save($0) },
                remove: { try await mode.remove() }
            )
        }

        static func forCompat(
            id: String,
            keychain: ProviderKeychain,
            route: Door.MacRoute,
            label: String,
            allowNetwork: Bool,
            torBlocked: Bool,
            chutesE2EE: Bool
        ) -> Ops {
            Ops(
                id: id,
                label: label,
                inlineLabel: true,
                confirmRemove: false,
                route: route,
                allowNetwork: allowNetwork,
                torBlocked: torBlocked,
                chutesE2EE: chutesE2EE,
                load: { try await keychain.has() },
                save: { try await keychain.store($0) },
                remove: { try await keychain.remove() }
            )
        }
    }

    let ops: Ops
    @State private var loaded = false
    @State private var readFailed = false
    @State private var hasKey = false
    @State private var replacing = false
    @State private var draft = ""
    @State private var busy = false
    @State private var testing = false
    @State private var confirmingRemove = false
    @State private var errorMessage: String?
    @State private var testStatus: (ok: Bool, text: String)?
    @State private var activeTask: Task<Void, Never>?
    @FocusState private var keyFocused: Bool

    private func loadStatus() async {
        let targetID = ops.id
        loaded = false
        readFailed = false
        errorMessage = nil
        testStatus = nil
        do {
            let present = try await ops.load()
            guard !Task.isCancelled, ops.id == targetID else { return }
            hasKey = present
            loaded = true
        } catch {
            guard !Task.isCancelled, ops.id == targetID else { return }
            hasKey = false
            readFailed = true
            loaded = true
        }
    }

    private func runKeyOp(failText: String, _ work: @escaping @MainActor () async throws -> Bool) {
        let targetID = ops.id
        let route = ops.route
        busy = true
        errorMessage = nil
        testStatus = nil
        activeTask?.cancel()
        activeTask = Task {
            defer { if self.ops.id == targetID { self.busy = false } }
            do {
                let present = try await work()
                if let route { AppDelegate.current?.door.invalidateModelsCache(route: route) }
                if route == .pearl {
                    let dir = Launch.layout.support.path
                    await Task.detached(priority: .utility) {
                        if let raw = try? JSONSerialization.data(withJSONObject: ["dataDir": dir]),
                           let json = String(data: raw, encoding: .utf8) {
                            _ = try? CloakFFI.invokeRawJSONData("pearl.clear_catalog", rawParamsJSON: json)
                        }
                    }.value
                    if let chat = AppDelegate.current?.conversations {
                        chat.compatKeyPresent[.pearl] = present
                        chat.compatLoading.remove(.pearl)
                        chat.compatModels[.pearl] = nil
                        chat.compatErrors[.pearl] = nil
                    }
                }
                if route == .boundlessKey, let chat = AppDelegate.current?.conversations {
                    chat.boundlessKeyID = UUID()
                    chat.compatKeyPresent[.boundlessKey] = present
                    chat.compatLoading.remove(.boundlessKey)
                    chat.compatModels[.boundlessKey] = nil
                    chat.compatErrors[.boundlessKey] = nil
                }
                guard !Task.isCancelled, self.ops.id == targetID else { return }
                if present { draft = "" }
                hasKey = present
                replacing = false
                if route == .boundlessKey && present && ops.allowNetwork && !ops.torBlocked {
                    await AppDelegate.current?.conversations.loadCompatModels(for: .boundlessKey)
                }
            } catch {
                guard !Task.isCancelled, self.ops.id == targetID else { return }
                errorMessage = failText
            }
        }
    }

    private func saveKey() {
        let k = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty, !busy else { return }
        runKeyOp(failText: "Couldn't save the key.") {
            try await ops.save(k)
            return true
        }
    }

    private func removeKey() {
        guard !busy, !testing else { return }
        runKeyOp(failText: "Couldn't remove the key.") {
            try await ops.remove()
            return false
        }
    }

    private func testConnection() {
        guard let route = ops.route, !testing else { return }
        let targetID = ops.id
        testing = true
        testStatus = nil
        errorMessage = nil
        let started = ContinuousClock.now
        let pearlSettings = (route == .pearl) ? AppDelegate.current?.conversations.settings : nil
        let initialPearlResidency = pearlSettings.flatMap { PearlResidency(rawValue: $0.pearlResidency) } ?? .global
        let initialPearlCustomURL = pearlSettings?.pearlCustomBaseURL.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let initialPearlKeyFP = (route == .pearl) ? PearlStore.currentKeyFingerprint() : ""
        activeTask?.cancel()
        activeTask = Task {
            defer { if self.ops.id == targetID { self.testing = false } }
            do {
                let data = try await AppDelegate.compatDoorHTTP(
                    route: route,
                    suffix: "/models",
                    method: "GET",
                    body: nil
                )
                guard !Task.isCancelled, self.ops.id == targetID else { return }
                if route == .pearl, !initialPearlKeyFP.isEmpty,
                   let liveSettings = AppDelegate.current?.conversations.settings,
                   liveSettings.effectiveSecurityProfile.allowsTokenInference,
                   !liveSettings.offlineSessionEnforced {
                    let liveResidency = PearlResidency(rawValue: liveSettings.pearlResidency) ?? .global
                    let liveCustomURL = liveSettings.pearlCustomBaseURL.trimmingCharacters(in: .whitespacesAndNewlines)
                    let liveKeyFP = PearlStore.currentKeyFingerprint()
                    if liveResidency == initialPearlResidency,
                       liveCustomURL == initialPearlCustomURL,
                       liveKeyFP == initialPearlKeyFP {
                        let endpointHost: String = switch initialPearlResidency {
                        case .global: "inference.pearlresearch.ai"
                        case .enterpriseEu: "inference-eu.pearlresearch.ai"
                        case .enterpriseCustom: URL(string: initialPearlCustomURL)?.host() ?? initialPearlCustomURL
                        }
                        PearlStore.commitCatalogSnapshot(
                            rawModelsData: data,
                            residency: initialPearlResidency,
                            endpointOrigin: endpointHost,
                            customBaseURL: initialPearlCustomURL.isEmpty ? nil : initialPearlCustomURL,
                            expectedKeyFingerprint: initialPearlKeyFP
                        )
                    }
                }
                let elapsed = started.duration(to: .now).components
                let ms = max(1, Int((elapsed.seconds * 1000) + (elapsed.attoseconds / 1_000_000_000_000_000)))
                let root = try? JSONSerialization.jsonObject(with: data)
                let list = ((root as? [String: Any])?["data"] as? [Any]) ?? (root as? [Any])
                let count = list?.count ?? 0
                let countLabel = PearlFormatting.formatCount(count, singular: "model", plural: "models")
                let firstModel = ((list?.first as? [String: Any])?["id"] as? String).map { id in
                    id.count > 44 ? "\(id.prefix(20))…\(id.suffix(20))" : id
                }
                let preview = firstModel.map { " · e.g. \($0)" } ?? ""
                if ops.chutesE2EE {
                    testStatus = (false, "Catalog reachable over HTTPS (\(PearlFormatting.formatLatencyMs(ms)) · \(countLabel)) · Chat stays paused while E2EE is required.")
                } else if count == 0 {
                    testStatus = (false, "Catalog reachable · \(PearlFormatting.formatLatencyMs(ms)) · 0 models returned")
                } else {
                    testStatus = (true, route == .boundlessKey ? "Connected · \(countLabel)"
                        : "Catalog reachable · \(PearlFormatting.formatLatencyMs(ms)) · \(countLabel)\(preview)")
                }
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled, self.ops.id == targetID else { return }
                testStatus = (false, error.localizedDescription)
            }
        }
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            if !loaded {
                ProgressView().controlSize(.small).accessibilityLabel("Checking")
            } else if readFailed {
                HStack(spacing: 6) {
                    if ops.inlineLabel { Text(verbatim: "\(ops.label) API Key").lineLimit(1); Spacer(minLength: 8) }
                    CalmStatusLabel("Keychain unavailable", .attention, truncatable: false)
                    SymbolButton("Try Again", symbol: "arrow.clockwise") { Task { await loadStatus() } }.overhanging()
                }
            } else if hasKey && !replacing && draft.isEmpty {
                let titleRow = HStack(spacing: 8) {
                    if ops.inlineLabel {
                        Text(verbatim: "\(ops.label) API Key").lineLimit(1)
                    }
                    CalmStatusLabel(
                        ops.chutesE2EE ? "E2EE unavailable" : "Saved",
                        ops.chutesE2EE ? .attention : .ready,
                        truncatable: false,
                        sep: ops.inlineLabel
                    )
                }
                let actionRow = HStack(spacing: 8) {
                    if ops.route != nil {
                        Button(testing ? "Testing…" : "Test", action: testConnection)
                            .controlSize(.small)
                            .fixedSize()
                            .disabled(busy || testing || !ops.allowNetwork || ops.torBlocked)
                            .tip(
                                !ops.allowNetwork
                                    ? "Switch Connections to All modes to test this provider."
                                    : (ops.torBlocked
                                        ? "Start Tor to test while Tor routing is enabled."
                                        : "Check live API key, transport policy, and model catalog.")
                            )
                    }
                    if !ops.inlineLabel {
                        SymbolButton("Replace", symbol: "pencil") {
                            replacing = true
                            keyFocused = true
                        }.overhanging()
                    }
                    Button("Remove", role: .destructive) {
                        if ops.confirmRemove { confirmingRemove = true } else { removeKey() }
                    }
                    .controlSize(.small)
                    .fixedSize()
                    .disabled(busy || testing)
                }
                if ops.inlineLabel {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) { titleRow; Spacer(minLength: 8); actionRow }
                        VStack(alignment: .leading, spacing: 6) { titleRow; actionRow }
                    }
                } else {
                    HStack(spacing: 8) { titleRow; actionRow }
                }
            } else {
                let field = SecureField(
                    "Paste key",
                    text: $draft,
                    prompt: Text(ops.inlineLabel ? "Paste key" : "\(ops.label) key")
                )
                .labelsHidden()
                .textFieldStyle(.roundedBorder)
                .multilineTextAlignment(.leading)
                .accessibilityLabel("\(ops.label) API key")
                .focused($keyFocused)
                .onSubmit(saveKey)
                .disabled(busy)
                let btns = HStack(spacing: 6) {
                    if hasKey && replacing {
                        Button("Cancel") {
                            draft = ""
                            replacing = false
                        }
                        .controlSize(.small)
                        .fixedSize()
                    }
                    Button("Save", action: saveKey)
                        .controlSize(.small)
                        .fixedSize()
                        .disabled(busy || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                if ops.inlineLabel {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) {
                            HStack(spacing: 0) {
                                Text(verbatim: "\(ops.label) API Key").lineLimit(1)
                                Spacer(minLength: 8)
                            }
                            .contentShape(Rectangle())
                            .onTapGesture { if !busy { keyFocused = true } }
                            field.frame(minWidth: 120, maxWidth: 200)
                            btns
                        }
                        VStack(alignment: .leading, spacing: 6) {
                            Text(verbatim: "\(ops.label) API Key")
                                .onTapGesture { if !busy { keyFocused = true } }
                            HStack(spacing: 8) {
                                field
                                btns
                            }
                        }
                    }
                } else {
                    HStack(spacing: 6) {
                        field.frame(minWidth: 110, maxWidth: 220)
                        btns
                    }
                }
            }
            if let testStatus {
                HStack(spacing: 4) {
                    Image(systemName: testStatus.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .font(.caption2)
                    Text(verbatim: testStatus.text)
                        .font(.caption.monospacedDigit())
                        .fixedSize(horizontal: false, vertical: true)
                }
                .foregroundStyle(testStatus.ok ? .green : .orange)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if let errorMessage {
                Text(verbatim: errorMessage).font(.caption).foregroundStyle(.red)
            }
        }
        .task(id: ops.id) {
            activeTask?.cancel(); activeTask = nil
            replacing = false
            draft = ""
            busy = false
            testing = false
            await loadStatus()
        }
        .onDisappear { activeTask?.cancel(); activeTask = nil }
        .alert("Remove Key", isPresented: $confirmingRemove) {
            Button("Remove", role: .destructive, action: removeKey)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("\(ops.label) chats can't send until you save a key again.")
        }
    }
}
