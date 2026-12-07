import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// Shown in Settings → Cloud when Connections is set to Local only.
struct PrivateCloudDisabledPane: View {
    let profile: SecurityProfile
    let showGeneral: () -> Void

    var body: some View {
        Form {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: profile.symbol)
                        .font(.title2)
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) {
                            Text("Cloud")
                                .font(.headline)
                            StatusPill("Off", .off)
                        }
                        Text("\(profile.title) turns off every cloud provider and wallet.")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Button("Open Connections…", action: showGeneral)
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                    }
                }
                .padding(.vertical, 4)
            }
        }
    }
}

/// The Cloud pane: all four cloud providers (Boundless, NEAR AI, Venice, Anon
/// Inference) on equal footing under one segmented switcher, so the sidebar
/// favours none, while each keeps its own controls (models, Tor routing, keys
/// and wallets, and NEAR's attestation and Trace Commons).
struct PrivateCloudPane: View {
    @Binding var selectedProvider: SettingsView.CloudProviderTab
    @Bindable var settings: AppSettings
    @Bindable var wallet: Wallet
    let veniceMode: VeniceMode
    let surplusMode: SurplusMode
    let payer: Payer
    let nearMode: NearMode
    let supervisor: Supervisor
    let download: ModelDownload
    let showFunds: () -> Void
    let showGeneral: () -> Void
    let showStatus: () -> Void
    @State private var confirmingDisableTraces = false
    @State private var showProviderAdvanced = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var allowedProviders: [SettingsView.CloudProviderTab] {
        SettingsView.CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
    }

    private var activeProvider: SettingsView.CloudProviderTab {
        if allowedProviders.contains(selectedProvider) {
            return selectedProvider
        }
        return allowedProviders.first ?? .zkapi
    }

    var body: some View {
        let running = supervisor.phase == .running
        let tokenReady = !settings.tokenTor || running
        let traces = nearMode.traces

        Group {
            if !settings.securityProfile.allowsAnyCloud {
                PrivateCloudDisabledPane(profile: settings.securityProfile, showGeneral: showGeneral)
            } else {
                ScrollViewReader { proxy in
                    Form {
                        if settings.securityProfile == .anonCloud {
                            Section {
                                HStack(spacing: 8) {
                                    Image(systemName: "theatermasks")
                                        .foregroundStyle(.secondary)
                                        .accessibilityHidden(true)
                                    Text("Only Anon Inference and Wallets are on under \(settings.securityProfile.title).")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    Button("Change…", action: showGeneral)
                                        .controlSize(.small)
                                }
                            }
                        }

                        switch activeProvider {
                        case .wallets:
                            EmptyView()
                        case .boundless:
                            PrivateCloudBrandHeader(spec: .boundless, showFunds: showFunds)
                            if !settings.walletTermsAccepted {
                                Section {
                                    walletTermsPrompt
                                }
                            } else {
                                if !tokenReady {
                                    Section {
                                        StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                                    }
                                }
                                WalletSections(wallet: wallet, running: tokenReady)
                                Section {
                                    DisclosureGroup(
                                        "Connection · \(settings.tokenTor ? "Tor" : "Direct")",
                                        isExpanded: $showProviderAdvanced
                                    ) {
                                        tokenTorToggle
                                    }
                                }
                            }

                        case .near:
                            PrivateCloudBrandHeader(spec: .near, showFunds: showFunds)
                            Section {
                                Row("Key", note: "Your API key from cloud.near.ai, kept in macOS Keychain. NEAR ties requests to your account.") {
                                    KeyRow(mode: nearMode)
                                }
                            } footer: {
                                if nearMode.hasKey != true {
                                    Text("Get a free or paid key at [cloud.near.ai](https://cloud.near.ai).")
                                }
                            }
                            Section {
                                Row("Share traces", note: "Saves the NEAR AI chats you choose to Cloak's Traces folder, to hand on at gateway.near.ai.") {
                                    Switch(
                                        "Share traces",
                                        isOn: Binding(
                                            get: { settings.nearShareTraces },
                                            set: { on in
                                                if on {
                                                    traces.setEnabled(true)
                                                } else if traces.exportedCount > 0 {
                                                    confirmingDisableTraces = true
                                                } else {
                                                    traces.setEnabled(false)
                                                }
                                            }
                                        )
                                    )
                                }
                                if settings.nearShareTraces {
                                    LabeledContent("Traces folder") {
                                        HStack(spacing: 4) {
                                            Text(traces.exportedCount == 0 ? "Empty" : "\(traces.exportedCount) exported")
                                                .foregroundStyle(.secondary)
                                            SymbolButton("Copy Path", symbol: "doc.on.doc") { traces.copyFolderPath() }
                                                .overhanging()
                                            SymbolButton("Show in Finder", symbol: "folder") { traces.revealInFinder() }
                                                .overhanging()
                                        }
                                    }
                                }
                            } footer: {
                                Text("Cloak keeps chats encrypted end to end and uploads nothing. Add this folder as Exported traces at [gateway.near.ai](https://gateway.near.ai).")
                            }
                            Section {
                                HStack(spacing: 6) {
                                    SettingsMenuRow(
                                        "Model",
                                        value: nearMode.selectedModel.name,
                                        selection: $settings.nearModel,
                                        note: "Private models on NEAR's verified secure hardware. Third-party incognito models are left out."
                                    ) {
                                        ForEach(nearMode.standardModels) { model in
                                            Text(model.name).tag(model.id)
                                        }
                                        if !nearMode.redTeamModels.isEmpty {
                                            Divider()
                                            ForEach(nearMode.redTeamModels) { model in
                                                Text(model.name).tag(model.id)
                                            }
                                        }
                                    }

                                    if nearMode.loadingModels {
                                        ProgressView()
                                            .controlSize(.small)
                                    } else {
                                        Button {
                                            Task { await nearMode.refreshModels(force: true) }
                                        } label: {
                                            Label("Refresh", systemImage: "arrow.clockwise")
                                        }
                                        .buttonStyle(.borderless)
                                        .controlSize(.small)
                                        .accessibilityLabel("Refresh NEAR models")
                                        .disabled(nearMode.route == nil)
                                    }
                                }
                                if !nearMode.selectedModel.compactSummary.isEmpty {
                                    LabeledContent("Details") {
                                        Text(nearMode.selectedModel.compactSummary)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                if let err = nearMode.modelsError {
                                    HStack(spacing: 8) {
                                        Text(err)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                        Spacer(minLength: 8)
                                        Button("Try Again") { Task { await nearMode.refreshModels() } }
                                            .controlSize(.small)
                                    }
                                }
                                SettingsDisclosureButton(
                                    title: "Connection · \(settings.nearTor ? "Tor" : "Direct")",
                                    isExpanded: $showProviderAdvanced
                                )
                                if showProviderAdvanced {
                                    Row("Route through Tor", note: "Hides your IP from NEAR and Intel via Tor (~30s hardware check).") {
                                        Switch("Route through Tor", isOn: $settings.nearTor)
                                    }
                                    Row(
                                        "Encryption",
                                        note: "Cloak encrypts your whole request on this Mac, including your messages and request settings. Only the protected NEAR model servers holding the verified key can open it. NEAR encrypts the whole reply, and Cloak checks and opens it on this Mac."
                                    ) {
                                        Text(Near.encryptionLabel)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                            } footer: {
                                HStack(spacing: 4) {
                                    Text("NEAR's hardware check proves the server and its key, not the model.")
                                    InfoButton("About NEAR") {
                                        LinkNote(text: "Hardware attestation verifies the enclave server and its Ed25519 signing and encryption key, not model weights. Powered by [NEAR AI Cloud](https://cloud.near.ai), [NEAR AI Gateway](https://gateway.near.ai), [Trace Commons](https://github.com/TraceCommons/trace-commons) and [Dstack](https://github.com/Dstack-TEE/dstack).")
                                    }
                                }
                            }

                        case .surplus:
                            PrivateCloudBrandHeader(spec: .surplus, showFunds: showFunds)
                            if !settings.walletTermsAccepted {
                                Section {
                                    walletTermsPrompt
                                }
                            } else {
                                if !tokenReady {
                                    Section {
                                        StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                                    }
                                }
                                SurplusFundsSections(surplus: surplusMode, settings: settings, running: tokenReady)
                                Section {
                                    DisclosureGroup(
                                        "Connection · \(settings.tokenTor ? "Tor" : "Direct")",
                                        isExpanded: $showProviderAdvanced
                                    ) {
                                        tokenTorToggle
                                    }
                                }
                            }

                        case .venice:
                            PrivateCloudBrandHeader(spec: .venice, showFunds: showFunds)
                            if !settings.walletTermsAccepted {
                                Section {
                                    walletTermsPrompt
                                }
                            } else {
                                if !tokenReady {
                                    Section {
                                        StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                                    }
                                }
                                VeniceFundsSections(venice: veniceMode, settings: settings, running: tokenReady)
                                Section {
                                    DisclosureGroup(
                                        "Connection · \(settings.tokenTor ? "Tor" : "Direct")",
                                        isExpanded: $showProviderAdvanced
                                    ) {
                                        tokenTorToggle
                                    }
                                }
                            }

                        case .zkapi:
                            PrivateCloudBrandHeader(spec: .zkapi, showFunds: showFunds)
                            if !settings.walletTermsAccepted {
                                Section {
                                    walletTermsPrompt
                                }
                            } else {
                                if !running {
                                    Section {
                                        StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                                    }
                                }
                                VWallet(payer: payer, settings: settings, running: running)
                            }
                        }
                    }
                    .onChange(of: payer.review) { _, review in
                        guard activeProvider == .zkapi, review != nil else { return }
                        DispatchQueue.main.async {
                            withAnimation(reduceMotion ? nil : Motion.settle) {
                                proxy.scrollTo("v-review-actions", anchor: .bottom)
                            }
                        }
                    }
                    .onChange(of: payer.stop) { _, stop in
                        guard activeProvider == .zkapi, stop != nil else { return }
                        DispatchQueue.main.async {
                            withAnimation(reduceMotion ? nil : Motion.settle) {
                                proxy.scrollTo("v-stop-banner", anchor: .center)
                            }
                        }
                    }
                }
            }
        }
        .onAppear {
            if !allowedProviders.contains(selectedProvider), let first = allowedProviders.first {
                selectedProvider = first
            }
            refreshActiveProvider()
        }
        .onChange(of: selectedProvider) { _, _ in
            showProviderAdvanced = false
            refreshActiveProvider()
        }
        .onChange(of: settings.securityProfile) { _, _ in
            if !allowedProviders.contains(selectedProvider), let first = allowedProviders.first {
                selectedProvider = first
            }
        }
        .task(id: "\(activeProvider.rawValue)-\(settings.walletTermsAccepted)-\(running)-\(tokenReady)") {
            refreshActiveProvider()
        }
        .alert("Remove \(traces.exportedCount) exported \(traces.exportedCount == 1 ? "trace" : "traces")", isPresented: $confirmingDisableTraces) {
            Button("Remove Traces", role: .destructive) { traces.setEnabled(false, deleteFiles: true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The copies in Cloak's Traces folder are deleted. Traces already sent stay with Trace Commons until you withdraw them there.")
        }
    }

    private var tokenTorToggle: some View {
        Toggle(isOn: $settings.tokenTor) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Route through Tor")
                Text(
                    settings.tokenTor
                        ? "Hides your IP from Boundless, Venice, and Surplus. Slower, and Cloak must be running."
                        : "Faster, but the provider sees your IP."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        }
    }

    private var walletTermsPrompt: some View {
        HStack(spacing: 10) {
            Image(systemName: "doc.text")
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            Text("Accept the Beta Wallet Terms to pay from a wallet.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button("Review Terms…", action: showFunds)
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
        }
        .padding(.vertical, 2)
    }

    private func refreshActiveProvider() {
        guard settings.securityProfile.allowsAnyCloud else { return }
        let running = supervisor.phase == .running
        let tokenReady = !settings.tokenTor || running
        switch activeProvider {
        case .wallets:
            break
        case .boundless:
            guard settings.walletTermsAccepted else { return }
            Task {
                await wallet.ensureLoaded()
                if tokenReady { await wallet.refresh() }
            }
        case .near:
            nearMode.traces.refresh()
            Task { await nearMode.refreshModels() }
        case .surplus:
            guard settings.walletTermsAccepted else { return }
            if tokenReady {
                Task { await surplusMode.refresh() }
            }
        case .venice:
            guard settings.walletTermsAccepted else { return }
            if tokenReady {
                Task { await veniceMode.refresh() }
            }
        case .zkapi:
            guard settings.walletTermsAccepted, running else { return }
            payer.follow()
        }
    }
}

/// The NEAR key's control: Saved, with Replace and Remove, which asks
/// first, while a key is kept; the field and Save while none is, or over
/// the one kept after Replace, with Cancel back to Saved. Each press's stop
/// shows here, with its way on: a read's has Try Again; a save's keeps what
/// was typed, so Save tries again; a remove's keeps the key shown as saved,
/// so Remove tries again.
private struct KeyRow: View {
    let mode: NearMode
    @State private var stage = Stage.reading
    @State private var key = ""
    @State private var confirmingRemove = false

    /// The row's own stage. Whether a key is kept is the keychain's last
    /// answer (`NearMode.hasKey`), which any read, the Wallet's included,
    /// keeps; each read's stop stays with whoever asked.
    enum Stage: Equatable {
        /// Asking whether a key is kept, as the row appears and at Try Again.
        case reading
        /// The keychain didn't say.
        case unread
        /// As the keychain answered: Saved, or the field to add a key.
        case shown
        /// The field over the key kept, after Replace.
        case replacing
        case saving
        /// The keychain didn't keep what was typed, which stays in the field.
        case notSaved
        case removing
        /// The keychain didn't remove the key, which is still kept.
        case notRemoved
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            switch stage {
            case .reading:
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Checking")
            case .unread:
                HStack(spacing: 2) {
                    StatusPill("Couldn't check", .attention)
                    SymbolButton("Try Again", symbol: "arrow.clockwise") { Task { await read() } }
                        .overhanging()
                }
            case .shown where mode.hasKey == true, .removing, .notRemoved:
                saved
            case .shown, .replacing, .saving, .notSaved:
                field
            }
            if let stop {
                Text(stop)
                    .font(.caption)
                    .foregroundStyle(.red)
            }
        }
        .task { await read() }
        // The words about a save go once what was typed changes.
        .onChange(of: key) {
            if stage == .notSaved { stage = mode.hasKey == true ? .replacing : .shown }
        }
        .alert("Remove Key", isPresented: $confirmingRemove) {
            Button("Remove", role: .destructive, action: remove)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("NEAR AI chats can't send until you save a key again.")
        }
    }

    private var saved: some View {
        HStack(spacing: 2) {
            StatusPill("Saved", .ready)
            if stage == .removing {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Removing")
            } else {
                SymbolButton("Replace", symbol: "pencil") { stage = .replacing }
                    .overhanging()
                SymbolButton("Remove", symbol: "trash") { confirmingRemove = true }
                    .overhanging()
            }
        }
    }

    private var field: some View {
        HStack(spacing: 6) {
            SecureField("NEAR key", text: $key, prompt: Text("NEAR key"))
                .labelsHidden()
                .accessibilityLabel("NEAR API key")
                .frame(width: 220)
                .onSubmit(save)
                .disabled(stage == .saving)
            if stage == .saving {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Saving")
            } else {
                if mode.hasKey == true {
                    Button("Cancel") {
                        key = ""
                        stage = .shown
                    }
                }
                Button("Save", action: save)
                    .disabled(key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    private var stop: String? {
        switch stage {
        case .notSaved: "Couldn't save the key."
        case .notRemoved: "Couldn't remove the key."
        case .reading, .unread, .shown, .replacing, .saving, .removing: nil
        }
    }

    private func read() async {
        stage = .reading
        do {
            try await mode.find()
            stage = .shown
        } catch {
            stage = .unread
        }
    }

    /// Keeps the key typed; the field empties once it is kept.
    private func save() {
        let typed = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return }
        stage = .saving
        Task {
            do {
                try await mode.save(typed)
                key = ""
                stage = .shown
            } catch {
                stage = .notSaved
            }
        }
    }

    private func remove() {
        stage = .removing
        Task {
            do {
                try await mode.remove()
                stage = .shown
            } catch {
                stage = .notRemoved
            }
        }
    }
}
