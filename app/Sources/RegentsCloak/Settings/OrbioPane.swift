import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct OrbioPane: View {
    @Bindable var orbio: OrbioMode
    @Bindable var settings: AppSettings
    let supervisor: Supervisor

    enum SuiteSection: String, CaseIterable, Identifiable {
        case incognito = "Private", gateway = "Gateway", tools = "Tools", infra = "Infra"
        var id: Self { self }
    }
    var previewSection: SuiteSection? = nil

    private let pageStep = 20
    @State private var activeSection: SuiteSection = .incognito; @State private var selectedProvider = "phala"
    @State private var selectedModel = "deepseek/deepseek-v3.2"; @State private var promptText = ""
    @State private var maxTokensText = "1024"; @State private var gatewayQuery = ""; @State private var gatewayShown = 20
    @State private var receiptsShown = 6; @State private var scopesExpanded = false; @State private var inspectingReceipt: OrbioVerificationReceiptDTO?
    @State private var selectedToolName = "web.search"; @State private var toolArgsJSON = "{\"query\": \"\"}"; @State private var toolPublishConfirmed = false
    @State private var selectedInfraName = "infra.status"; @State private var infraArgsJSON = "{}"
    @State private var infraExpiryAccepted = false; @State private var infraNonAbortableAccepted = false; @State private var confirmingRevoke = false

    private let servingProviders: [(id: String, title: String, defaultModel: String, note: String)] = [
        ("phala", "Phala · Attested Gateway (E2EE v2)", "deepseek/deepseek-v3.2", "Gateway attestation + signed receipt verified locally. keyCustodyAppraised: false."),
        ("near", "NEAR · Model Enclave (E2EE v3)", "deepseek-ai/DeepSeek-V4.1-Flash-1017", "Model-enclave TDX + NVIDIA GPU attestation verified locally. keyCustodyAppraised: false."),
        ("orbio-private", "Orbio-Private · Pinned Enclave", "orbio/deepseek-v4.1-flash-uncensored", "Orbio-operated enclave with pinned compose measurements verified locally. keyCustodyAppraised: false."),
    ]
    private var parsedMaxTokens: UInt32? { let t = maxTokensText.trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? nil : UInt32(t) }
    private var maxTokensInvalid: Bool { let t = maxTokensText.trimmingCharacters(in: .whitespacesAndNewlines); if t.isEmpty { return false }; guard let v = UInt32(t) else { return true }; return v == 0 || v > 262_144 }

    var body: some View {
        let conn = orbio.status?.connection
        let shownSection = previewSection ?? activeSection
        let sectionBinding = Binding(get: { shownSection }, set: { activeSection = $0 })
        Group {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    CloudProviderLogo(provider: .orbio, size: 20)
                        .frame(width: 32, height: 32)
                        .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 8) {
                            Text("Orbio Suite").font(.headline)
                            StatusPill(connectionBadgeTitle(conn?.state), connectionBadgeTone(conn?.state)).fixedSize()
                        }
                        Text("Optional OAuth 2.1 provider: Attested Private Text, Standard Cloud Gateway, Hosted Tools, and Managed Infra.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 2)

                if orbio.isRefreshUncertain || orbio.isRevoked {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                        Text(conn?.uncertainReason ?? (orbio.isRevoked ? "Orbio revoked this session upstream. Reconnect your account to continue." : "Previous rotating token refresh was interrupted. Reconnect to restore without replaying old credentials."))
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 8)
                        Button("Reconnect…") { orbio.startOAuth() }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                    }
                }

                if orbio.isConnected {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 10) {
                            if let bal = conn?.keyInfo?.balanceUsd, bal.isFinite { Text("Balance: \(bal.formatted(.currency(code: "USD")))").font(.callout).monospacedDigit() }
                            else if conn?.keyInfo?.balanceUsd != nil { Text("Balance: Unavailable").font(.callout).foregroundStyle(.secondary) }
                            if let bps = conn?.keyInfo?.appFeeBps, bps > 0 { Text("App fee: \(Double(bps) / 100.0, specifier: "%.2f")%").font(.caption).foregroundStyle(.secondary).monospacedDigit() }
                            Spacer(minLength: 0)
                        }
                        TMFlowLayout(spacing: 8) {
                            Button("Refresh Balance") { orbio.refreshBalance() }.controlSize(.small)
                            Button("Disconnect Locally") { orbio.disconnectLocal() }.controlSize(.small)
                            Button("Revoke Upstream…", role: .destructive) { confirmingRevoke = true }.controlSize(.small)
                        }
                    }
                } else {
                    HStack(alignment: .top, spacing: 8) {
                        Text("Public PKCE OAuth (`orbio_app_5lT7ZcfV-CrUUIpb8hw2-w`). No secret stored in app; refresh tokens stay in Cloak's sealed store.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 8)
                        Button("Connect Orbio…") { orbio.startOAuth() }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(settings.securityProfile != .privateCloud)
                    }
                }

                if orbio.isConnected {
                    let allScopes = conn?.grantedScopes ?? [], shownScopes = scopesExpanded ? allScopes : Array(allScopes.prefix(6))
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Scopes").font(.caption).foregroundStyle(.secondary)
                        if allScopes.isEmpty { Text("No scopes granted.").font(.caption2).foregroundStyle(.secondary) } else {
                            LazyVGrid(columns: [GridItem(.adaptive(minimum: 84, maximum: 220), spacing: 6, alignment: .leading)], alignment: .leading, spacing: 6) {
                                ForEach(shownScopes, id: \.self) { scope in
                                    Text(scope).font(.caption2.monospaced()).lineLimit(1).truncationMode(.tail).help(scope).padding(.horizontal, 6).padding(.vertical, 2).background(Color.primary.opacity(0.07), in: Capsule())
                                }
                                if allScopes.count > 6 { Button(scopesExpanded ? "Show less" : "+\((allScopes.count - 6).formatted()) more") { scopesExpanded.toggle() }.controlSize(.mini) }
                            }
                        }
                        TMFlowLayout(spacing: 6) {
                            if !allScopes.contains("tools") { Button("+ Tools") { orbio.startOAuth(extraScopes: ["tools"]) }.controlSize(.mini) }
                            if !allScopes.contains("social") { Button("+ Social") { orbio.startOAuth(extraScopes: ["tools", "social"]) }.controlSize(.mini) }
                            if !allScopes.contains("infra") { Button("+ Infra") { orbio.startOAuth(extraScopes: ["tools", "infra"]) }.controlSize(.mini) }
                        }
                    }
                }

                Toggle(isOn: $settings.orbioTor) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Route Orbio through Tor")
                        Text(settings.orbioTor ? "Hides your IP from the cloud provider, but causes slower requests. Browser sign-in still opens in your default browser." : "Direct HTTPS (default): faster, but the cloud provider sees your IP.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                if (settings.orbioTor || (orbio.errorMessage?.localizedCaseInsensitiveContains("tor") == true)) && supervisor.torSocket == nil {
                    InlineStartTorBanner(message: "Tor proxy is not running yet. Start Tor or switch to Direct HTTPS above.", supervisor: supervisor, settings: settings)
                }
                if let busy = orbio.busyMessage { HStack(spacing: 8) { ProgressView().controlSize(.small); Text(busy).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
                if let err = orbio.errorMessage { Text(err).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true).textSelection(.enabled) }
            }

            Section {
                ViewThatFits(in: .horizontal) {
                    Picker("Orbio Surface", selection: sectionBinding) { ForEach(SuiteSection.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.segmented).labelsHidden()
                    Picker("Surface", selection: sectionBinding) { ForEach(SuiteSection.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.menu)
                }
            }
            switch shownSection { case .incognito: incognitoSections; case .gateway: gatewaySections; case .tools: toolsSections; case .infra: infraSections }

            if let receipts = orbio.status?.recentReceipts, !receipts.isEmpty {
                Section("Recent Verification Receipts (\(receipts.count.formatted()))") {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(receipts.prefix(receiptsShown)) { r in
                            HStack(alignment: .center, spacing: 8) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("\(r.servingProvider) · \(r.model)").font(.callout.weight(.medium)).lineLimit(1).truncationMode(.middle).help("\(r.servingProvider) · \(r.model)")
                                    let n = r.attestationChecks.count
                                    Text(r.outcome == "evidenceVerified" ? "Evidence verified · \(n.formatted()) \(n == 1 ? "check" : "checks")" : (r.chargeNotice ?? "Unverified / Charge status pending")).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                                }.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                                Button("Inspect…") { inspectingReceipt = r }.controlSize(.small).fixedSize()
                            }
                        }
                    }
                    if receipts.count > receiptsShown {
                        let rem = receipts.count - receiptsShown
                        Button("Show \(min(pageStep, rem).formatted()) more (\(rem.formatted()) left)") { receiptsShown += pageStep }.controlSize(.small)
                    }
                }
            }
        }
        .onAppear {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if !BreakUIStore.shared.isActive { orbio.refreshStatus() }
            #else
            orbio.refreshStatus()
            #endif
        }
        .onChange(of: settings.securityProfile) { _, _ in orbio.refreshStatus() }
        .sheet(item: $inspectingReceipt) { receipt in OrbioReceiptSheet(receipt: receipt) { inspectingReceipt = nil } }
        .alert("Revoke Orbio access upstream?", isPresented: $confirmingRevoke) {
            Button("Revoke & Disconnect", role: .destructive) { orbio.revokeUpstream() }; Button("Cancel", role: .cancel) {}
        } message: { Text("This calls Orbio's OAuth revocation endpoint (`POST /api/oauth/revoke`) and wipes local sealed tokens on this Mac.") }
    }

    @ViewBuilder private var incognitoSections: some View {
        let filteredPrivate = orbio.privateModels.filter { $0.provider == selectedProvider }
        Section("Verified Private Text (Attested E2EE)") {
            HStack { Text("Zero-network worker").font(.callout); Spacer(); StatusPill(orbio.status?.incognitoWorkerReady == true ? "Ready (sandbox-exec)" : "Runtime missing", orbio.status?.incognitoWorkerReady == true ? .ready : .attention) }
            Picker("Serving provider", selection: $selectedProvider) { ForEach(servingProviders, id: \.id) { Text($0.title).tag($0.id) } }
                .onChange(of: selectedProvider) { _, next in if let match = servingProviders.first(where: { $0.id == next }) { selectedModel = match.defaultModel } }
            if let prov = servingProviders.first(where: { $0.id == selectedProvider }) { Text(prov.note).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            let modelField = TextField("Model ID", text: $selectedModel, prompt: Text("Model ID")).labelsHidden().textFieldStyle(.roundedBorder)
            let modelActions = HStack(spacing: 6) {
                Button("Fetch Models") { orbio.refreshPrivateModels() }.controlSize(.small).fixedSize()
                Button("Verify Provider") { orbio.runDoctor(provider: selectedProvider, model: selectedModel) }.controlSize(.small).fixedSize().disabled(!orbio.isConnected)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { Text("Model ID").fixedSize(); modelField.frame(minWidth: 140); modelActions }
                VStack(alignment: .leading, spacing: 6) { modelField; HStack { Spacer(minLength: 0); modelActions } }
            }
            if !orbio.privateModels.isEmpty {
                if filteredPrivate.isEmpty { Text("No live models returned for \(selectedProvider). Enter a model ID above or switch providers.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                else {
                    let capped = Array(filteredPrivate.prefix(100))
                    let pickBinding = Binding(get: { capped.contains(where: { $0.id == selectedModel }) ? selectedModel : capped[0].id }, set: { selectedModel = $0 })
                    Picker("Live models (\(filteredPrivate.count.formatted()))", selection: pickBinding) { ForEach(capped) { Text($0.id).tag($0.id) } }
                }
            }
            if let doc = orbio.doctorSummary { Text(doc).font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) }
            TextEditor(text: $promptText).font(.body).frame(minHeight: 84, maxHeight: 180).overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.12)))
            let sendControls = HStack(spacing: 6) {
                TextField("Max tokens", text: $maxTokensText, prompt: Text("Max tokens")).labelsHidden().frame(width: 76).textFieldStyle(.roundedBorder).monospacedDigit()
                if orbio.activeOperationId != nil { Button("Cancel") { orbio.cancelActiveOperation() }.controlSize(.small).fixedSize() }
                Button("Send Private Text") { orbio.runPrivateText(provider: selectedProvider, model: selectedModel, prompt: promptText, maxTokens: parsedMaxTokens) }
                    .buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(!orbio.isConnected || promptText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || maxTokensInvalid || orbio.busyMessage != nil)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    Text("Single text prompt · no tools · no streaming · never falls back to Standard Cloud").font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                    Spacer(minLength: 8); sendControls.fixedSize()
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text("Single text prompt · no tools · no streaming · never falls back to Standard Cloud").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    HStack { Spacer(minLength: 0); sendControls }
                }
            }
            if maxTokensInvalid { Text("Max tokens must be a positive whole number (up to 262,144).").font(.caption2).foregroundStyle(.red) }
            if let res = orbio.lastPrivateResult {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Image(systemName: "checkmark.shield.fill").foregroundStyle(.green)
                        Text("Evidence verified for this response · Serving provider: \(res.provider)").font(.caption.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 8); Button("View verification details") { inspectingReceipt = res.receipt }.controlSize(.mini)
                    }
                    ScrollView { Text(res.text).textSelection(.enabled).font(.callout).frame(maxWidth: .infinity, alignment: .leading) }.frame(maxHeight: 220)
                }.padding(8).background(Color.green.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
            }
        }
    }

    @ViewBuilder private var gatewaySections: some View {
        let q = gatewayQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = q.isEmpty ? orbio.gatewayModels : orbio.gatewayModels.filter { $0.id.lowercased().contains(q) || $0.name.lowercased().contains(q) }
        Section("Orbio Standard Cloud Gateway (Non-Attested)") {
            Text("Standard OpenAI (`/api/v1`) and Anthropic (`/api/v1/messages`) gateway billed to your Orbio balance. Plaintext is visible to the Orbio gateway and serving host (`verificationStatus: none`). Cloak NEVER silently falls back from Incognito to this route.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                let total = orbio.gatewayModels.count
                Text("Live catalog: \(total.formatted()) \(total == 1 ? "model" : "models") loaded").font(.callout).monospacedDigit()
                Spacer(); Button("Refresh Catalog") { gatewayShown = pageStep; orbio.refreshGatewayModels() }.controlSize(.small)
            }
            if !orbio.gatewayModels.isEmpty {
                TextField("Filter models…", text: $gatewayQuery, prompt: Text("Filter models…")).labelsHidden().textFieldStyle(.roundedBorder).onChange(of: gatewayQuery) { _, _ in gatewayShown = pageStep }
                Text("Showing \(min(gatewayShown, filtered.count).formatted()) of \(filtered.count.formatted())").font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                LazyVStack(alignment: .leading, spacing: 6) {
                    ForEach(filtered.prefix(gatewayShown)) { m in
                        HStack(spacing: 8) {
                            Text(m.id).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).help(m.id); Spacer(minLength: 8)
                            if m.supportsTools { Text("tools").font(.caption2).foregroundStyle(.secondary) }
                            if m.supportsVision { Text("vision").font(.caption2).foregroundStyle(.secondary) }
                        }
                    }
                }
                if filtered.count > gatewayShown {
                    let rem = filtered.count - gatewayShown
                    Button("Show \(min(pageStep, rem).formatted()) more (\(rem.formatted()) left)") { gatewayShown += pageStep }.controlSize(.small)
                }
            }
        }
    }

    @ViewBuilder private var toolsSections: some View {
        let selectedTool = orbio.tools.first(where: { $0.name == selectedToolName })
        Section("Orbio Hosted Tools & MCP (Outside Enclave)") {
            Text("External tools receive plaintext inputs outside the confidential enclave. Publishing tools (`social.post`, `social.post.delete`) require the `social` scope plus explicit confirmation.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack { TextField("Tool name", text: $selectedToolName).textFieldStyle(.roundedBorder); Button("Load Tools") { orbio.refreshTools() }.controlSize(.small) }
            if !orbio.tools.isEmpty {
                let capped = Array(orbio.tools.prefix(200))
                let toolBinding = Binding(get: { capped.contains(where: { $0.name == selectedToolName }) ? selectedToolName : capped[0].name }, set: { selectedToolName = $0 })
                Picker("Available tools (\(orbio.tools.count.formatted()))", selection: toolBinding) { ForEach(capped) { Text($0.name).tag($0.name) } }
                if orbio.tools.count > 200 { Text("Showing first 200 of \(orbio.tools.count.formatted()) tools — enter exact name above.").font(.caption2).foregroundStyle(.secondary) }
                if let desc = selectedTool?.description, !desc.isEmpty { Text(desc).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            }
            TextEditor(text: $toolArgsJSON).font(.caption.monospaced()).frame(minHeight: 56, maxHeight: 140).overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.12)))
            HStack {
                Toggle("Confirm public publish (required for social.*)", isOn: $toolPublishConfirmed).font(.caption); Spacer()
                Button("Run Tool") { orbio.invokeTool(name: selectedToolName, argsJSON: toolArgsJSON, publishConfirmed: toolPublishConfirmed) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!orbio.isConnected || orbio.busyMessage != nil)
            }
            if let out = orbio.lastToolOutput { ScrollView { Text(out).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }.frame(maxHeight: 140) }
        }
    }

    @ViewBuilder private var infraSections: some View {
        let selectedInfra = orbio.infraTools.first(where: { $0.name == selectedInfraName })
        Section("Orbio Managed Agent Infrastructure (`infra` scope)") {
            Text("Manage E2B sandboxes, Vercel deploys, Fly.io servers, Supabase DBs, and AgentMail inboxes. Funded mutations persist an idempotency key in Cloak's operation journal before dispatch and are never auto-replayed on lost responses.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack { TextField("Infra tool", text: $selectedInfraName).textFieldStyle(.roundedBorder); Button("Load Infra Tools") { orbio.refreshInfraTools() }.controlSize(.small).disabled(!orbio.isConnected) }
            if !orbio.infraTools.isEmpty {
                let capped = Array(orbio.infraTools.prefix(200))
                let infraBinding = Binding(get: { capped.contains(where: { $0.name == selectedInfraName }) ? selectedInfraName : capped[0].name }, set: { selectedInfraName = $0 })
                Picker("Infra operations (\(orbio.infraTools.count.formatted()))", selection: infraBinding) { ForEach(capped) { Text("\($0.name)\($0.mutatesRemoteState ? " [funded]" : " [read-only]")").tag($0.name) } }
                if orbio.infraTools.count > 200 { Text("Showing first 200 of \(orbio.infraTools.count.formatted()) operations — enter exact name above.").font(.caption2).foregroundStyle(.secondary) }
                if let desc = selectedInfra?.description, !desc.isEmpty { Text(desc).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            }
            TextEditor(text: $infraArgsJSON).font(.caption.monospaced()).frame(minHeight: 56, maxHeight: 140).overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.12)))
            Toggle("I acknowledge funded workspaces may be deleted upon expiry.", isOn: $infraExpiryAccepted).font(.caption)
            Toggle("I acknowledge local cancel does not stop remote resources.", isOn: $infraNonAbortableAccepted).font(.caption)
            HStack { Spacer(); Button("Execute Infra Operation") { orbio.invokeInfra(name: selectedInfraName, argsJSON: infraArgsJSON, expiryAccepted: infraExpiryAccepted, nonAbortableAccepted: infraNonAbortableAccepted) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!orbio.isConnected || orbio.busyMessage != nil) }
            if let out = orbio.lastInfraOutput { ScrollView { Text(out).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }.frame(maxHeight: 140) }
        }
    }

    private func connectionBadgeTitle(_ state: String?) -> String { switch state { case "connected": "Connected"; case "refreshUncertain": "Reconnect Needed"; case "revoked": "Revoked"; case "suspendedByProfile": "Paused by Profile"; default: "Not Connected" } }
    private func connectionBadgeTone(_ state: String?) -> Tone { switch state { case "connected": .ready; case "refreshUncertain", "revoked": .attention; case "suspendedByProfile": .blocked; default: .off } }
}

struct OrbioReceiptSheet: View {
    let receipt: OrbioVerificationReceiptDTO; let onClose: () -> Void
    @State private var checksLimit = 20

    private func detailRow(_ title: String, value: String, monospaced: Bool = false, lineLimit: Int = 2, selectable: Bool = false) -> some View {
        let clean = value.trimmingCharacters(in: .whitespacesAndNewlines)
        let shown = clean.isEmpty ? "—" : clean
        let valueText = Text(shown)
            .font(monospaced ? .callout.monospaced() : .callout)
            .lineLimit(lineLimit)
            .truncationMode(.middle)
            .help(shown)
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(title).font(.callout).foregroundStyle(.secondary).fixedSize()
                Spacer(minLength: 8)
                if selectable {
                    valueText.textSelection(.enabled).multilineTextAlignment(.trailing).frame(minWidth: 120, alignment: .trailing)
                } else {
                    valueText.multilineTextAlignment(.trailing).frame(minWidth: 120, alignment: .trailing)
                }
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if selectable {
                    valueText.textSelection(.enabled).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                } else {
                    valueText.multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    var body: some View {
        let verified = receipt.outcome == "evidenceVerified"
        let allChecks = receipt.attestationChecks + receipt.receiptChecks
        ActionSheetChrome(
            title: "Orbio Incognito Verification Details",
            symbol: verified ? "checkmark.shield.fill" : "exclamationmark.triangle.fill",
            symbolTint: verified ? .green : .orange,
            width: 520, minWidth: 300, minHeight: 320, height: 480, maxHeight: 560,
            onDismissRequest: onClose
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    detailRow("Serving provider", value: receipt.servingProvider, selectable: true)
                    detailRow("Protocol", value: receipt.protocolName)
                    detailRow("Model", value: receipt.model, monospaced: true, selectable: true)
                    detailRow("Upstream evidence", value: receipt.scope.upstreamEvidence, monospaced: true, lineLimit: 3, selectable: true)
                    detailRow("Key source", value: receipt.scope.keySource, monospaced: true, selectable: true)
                    detailRow("Compose pinned", value: receipt.scope.composePinned ? "Yes" : "No")
                    detailRow("Key custody appraised", value: receipt.scope.keyCustodyAppraised ? "Yes" : "No (honest scope)")
                    detailRow("Cost status", value: receipt.costStatus)
                    if let notice = receipt.chargeNotice?.trimmingCharacters(in: .whitespacesAndNewlines), !notice.isEmpty {
                        Text(notice).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                    let honesty = receipt.scope.honestyNote.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !honesty.isEmpty {
                        Text(honesty).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                    Text(allChecks.isEmpty ? "Attestation & receipt checks" : "Attestation & receipt checks (\(allChecks.count.formatted()))")
                        .font(.subheadline.weight(.semibold)).monospacedDigit()
                    if allChecks.isEmpty {
                        Text("No verification checks recorded.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    } else {
                        LazyVStack(alignment: .leading, spacing: 4) {
                            ForEach(Array(allChecks.prefix(checksLimit).enumerated()), id: \.offset) { _, check in
                                Text("• \(check)").font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                        if allChecks.count > checksLimit {
                            let rem = allChecks.count - checksLimit
                            let step = min(50, rem)
                            HStack(spacing: 10) {
                                Button("Show \(step.formatted()) more (\(rem.formatted()) remaining)") { checksLimit += 50 }
                                    .buttonStyle(.link).font(.caption).monospacedDigit()
                                if checksLimit > 20 { Button("Show fewer") { checksLimit = 20 }.buttonStyle(.link).font(.caption) }
                            }
                        } else if allChecks.count > 20 && checksLimit > 20 {
                            Button("Show fewer") { checksLimit = 20 }.buttonStyle(.link).font(.caption)
                        }
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Spacer()
            Button("Done", action: onClose).buttonStyle(.cloakProminent).keyboardShortcut(.cancelAction).fixedSize()
        }
    }
}
