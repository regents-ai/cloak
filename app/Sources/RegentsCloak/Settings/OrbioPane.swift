import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct OrbioPane: View {
    @Bindable var orbio: OrbioMode
    @Bindable var settings: AppSettings
    let supervisor: Supervisor

    private enum SuiteSection: String, CaseIterable, Identifiable {
        case incognito = "Private Text"
        case gateway = "Standard Cloud"
        case tools = "Tools"
        case infra = "Managed Infra"
        var id: Self { self }
    }

    private let pageStep = 20
    @State private var activeSection: SuiteSection = .incognito
    @State private var selectedProvider: String = "phala"
    @State private var selectedModel: String = "deepseek/deepseek-v3.2"
    @State private var promptText: String = ""
    @State private var maxTokensText: String = "1024"
    @State private var gatewayQuery: String = ""
    @State private var gatewayShown: Int = 20
    @State private var receiptsShown: Int = 6
    @State private var scopesExpanded = false
    @State private var inspectingReceipt: OrbioVerificationReceiptDTO?
    @State private var selectedToolName: String = "web.search"
    @State private var toolArgsJSON: String = "{\"query\": \"\"}"
    @State private var toolPublishConfirmed = false
    @State private var selectedInfraName: String = "infra.status"
    @State private var infraArgsJSON: String = "{}"
    @State private var infraExpiryAccepted = false
    @State private var infraNonAbortableAccepted = false
    @State private var confirmingRevoke = false

    private let servingProviders: [(id: String, title: String, defaultModel: String, note: String)] = [
        ("phala", "Phala · Attested Gateway (E2EE v2)", "deepseek/deepseek-v3.2", "Gateway attestation + signed receipt verified locally. keyCustodyAppraised: false."),
        ("near", "NEAR · Model Enclave (E2EE v3)", "deepseek-ai/DeepSeek-V4.1-Flash-1017", "Model-enclave TDX + NVIDIA GPU attestation verified locally. keyCustodyAppraised: false."),
        ("orbio-private", "Orbio-Private · Pinned Enclave", "orbio/deepseek-v4.1-flash-uncensored", "Orbio-operated enclave with pinned compose measurements verified locally. keyCustodyAppraised: false."),
    ]

    private var parsedMaxTokens: UInt32? {
        let trimmed = maxTokensText.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return nil }
        return UInt32(trimmed)
    }

    private var maxTokensInvalid: Bool {
        let trimmed = maxTokensText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        guard let v = UInt32(trimmed) else { return true }
        return v == 0 || v > 262_144
    }

    var body: some View {
        let conn = orbio.status?.connection
        Section {
            HStack(alignment: .top, spacing: 10) {
                CloudProviderLogo(provider: .orbio, size: 20)
                    .frame(width: 32, height: 32)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 8) {
                        Text("Orbio Suite").font(.headline)
                        StatusPill(connectionBadgeTitle(conn?.state), connectionBadgeTone(conn?.state))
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
                    Button("Reconnect…") { orbio.startOAuth() }.buttonStyle(.cloakProminent).controlSize(.small)
                }
            }

            if orbio.isConnected {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 10) {
                        if let bal = conn?.keyInfo?.balanceUsd, bal.isFinite {
                            Text("Balance: \(bal.formatted(.currency(code: "USD")))").font(.callout).monospacedDigit()
                        } else if conn?.keyInfo?.balanceUsd != nil {
                            Text("Balance: Unavailable").font(.callout).foregroundStyle(.secondary)
                        }
                        if let bps = conn?.keyInfo?.appFeeBps, bps > 0 {
                            Text("App fee: \(Double(bps) / 100.0, specifier: "%.2f")%").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        }
                        Spacer(minLength: 0)
                    }
                    HStack(spacing: 8) {
                        Button("Refresh Balance") { orbio.refreshBalance() }.controlSize(.small)
                        Button("Disconnect Locally") { orbio.disconnectLocal() }.controlSize(.small)
                        Button("Revoke Upstream…", role: .destructive) { confirmingRevoke = true }.controlSize(.small)
                        Spacer(minLength: 0)
                    }
                }
            } else {
                HStack(alignment: .top, spacing: 8) {
                    Text("Public PKCE OAuth (`orbio_app_5lT7ZcfV-CrUUIpb8hw2-w`). No secret stored in app; refresh tokens stay in Cloak's sealed store.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button("Connect Orbio…") { orbio.startOAuth() }
                        .buttonStyle(.cloakProminent).controlSize(.small)
                        .disabled(settings.securityProfile != .privateCloud)
                }
            }

            if orbio.isConnected {
                let allScopes = conn?.grantedScopes ?? []
                let shownScopes = scopesExpanded ? allScopes : Array(allScopes.prefix(6))
                VStack(alignment: .leading, spacing: 6) {
                    Text("Scopes").font(.caption).foregroundStyle(.secondary)
                    if allScopes.isEmpty {
                        Text("No scopes granted.").font(.caption2).foregroundStyle(.secondary)
                    } else {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 84, maximum: 220), spacing: 6, alignment: .leading)], alignment: .leading, spacing: 6) {
                            ForEach(shownScopes, id: \.self) { scope in
                                Text(scope)
                                    .font(.caption2.monospaced())
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                                    .help(scope)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(Color.primary.opacity(0.07), in: Capsule())
                            }
                            if !scopesExpanded && allScopes.count > 6 {
                                Button("+\(allScopes.count - 6) more") { scopesExpanded = true }.controlSize(.mini)
                            } else if scopesExpanded && allScopes.count > 6 {
                                Button("Show less") { scopesExpanded = false }.controlSize(.mini)
                            }
                        }
                    }
                    HStack(spacing: 6) {
                        if !allScopes.contains("tools") {
                            Button("+ Tools") { orbio.startOAuth(extraScopes: ["tools"]) }.controlSize(.mini)
                        }
                        if !allScopes.contains("social") {
                            Button("+ Social") { orbio.startOAuth(extraScopes: ["tools", "social"]) }.controlSize(.mini)
                        }
                        if !allScopes.contains("infra") {
                            Button("+ Infra") { orbio.startOAuth(extraScopes: ["tools", "infra"]) }.controlSize(.mini)
                        }
                        Spacer(minLength: 0)
                    }
                }
            }

            Toggle(isOn: $settings.orbioTor) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Route Orbio through Tor")
                    Text(settings.orbioTor
                         ? "Routes Orbio OAuth token and API calls through Cloak's Tor proxy (requires Tor running). Browser sign-in still opens in your default browser."
                         : "Direct HTTPS (default). Turn on to route Orbio OAuth token and API calls through Cloak's Tor proxy.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            if settings.orbioTor && supervisor.torSocket == nil {
                HStack(spacing: 8) {
                    Image(systemName: "network.slash").foregroundStyle(.orange).accessibilityHidden(true)
                    Text(supervisor.phase.state == .preparing ? "Starting Cloak's Tor proxy…" : "Tor proxy is not running yet. Start Tor or switch to Direct HTTPS above.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    if supervisor.phase.state == .preparing {
                        ProgressView().controlSize(.small)
                    } else {
                        Button("Start Tor") { _ = supervisor.send(.start) }.controlSize(.small).fixedSize()
                    }
                }
            }

            if let busy = orbio.busyMessage {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text(busy).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            }
            if let err = orbio.errorMessage {
                Text(err).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
        }

        Section {
            Picker("Orbio Surface", selection: $activeSection) {
                ForEach(SuiteSection.allCases) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
        }

        switch activeSection {
        case .incognito: incognitoSections
        case .gateway: gatewaySections
        case .tools: toolsSections
        case .infra: infraSections
        }

        if let receipts = orbio.status?.recentReceipts, !receipts.isEmpty {
            Section("Recent Verification Receipts (\(receipts.count.formatted()))") {
                ForEach(receipts.prefix(receiptsShown)) { r in
                    HStack(alignment: .center, spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("\(r.servingProvider) · \(r.model)")
                                .font(.callout.weight(.medium))
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .help("\(r.servingProvider) · \(r.model)")
                            let n = r.attestationChecks.count
                            Text(r.outcome == "evidenceVerified"
                                 ? "Evidence verified · \(n.formatted()) \(n == 1 ? "check" : "checks")"
                                 : (r.chargeNotice ?? "Unverified / Charge status pending"))
                                .font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        }
                        Spacer(minLength: 8)
                        Button("Inspect…") { inspectingReceipt = r }.controlSize(.small)
                    }
                }
                if receipts.count > receiptsShown {
                    Button("Show \(min(pageStep, receipts.count - receiptsShown)) more (\(receipts.count - receiptsShown) left)") {
                        receiptsShown += pageStep
                    }.controlSize(.small)
                }
            }
        }
        Color.clear.frame(height: 0)
            .onAppear { orbio.refreshStatus() }
            .onChange(of: settings.securityProfile) { _, _ in orbio.refreshStatus() }
            .sheet(item: $inspectingReceipt) { receipt in
                OrbioReceiptSheet(receipt: receipt) { inspectingReceipt = nil }
            }
            .alert("Revoke Orbio access upstream?", isPresented: $confirmingRevoke) {
                Button("Revoke & Disconnect", role: .destructive) { orbio.revokeUpstream() }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("This calls Orbio's OAuth revocation endpoint (`POST /api/oauth/revoke`) and wipes local sealed tokens on this Mac.")
            }
    }

    @ViewBuilder private var incognitoSections: some View {
        let filteredPrivate = orbio.privateModels.filter { $0.provider == selectedProvider }
        Section("Verified Private Text (Attested E2EE)") {
            HStack {
                Text("Zero-network worker").font(.callout)
                Spacer()
                StatusPill(orbio.status?.incognitoWorkerReady == true ? "Ready (sandbox-exec)" : "Runtime missing",
                           orbio.status?.incognitoWorkerReady == true ? .ready : .attention)
            }
            Picker("Serving provider", selection: $selectedProvider) {
                ForEach(servingProviders, id: \.id) { Text($0.title).tag($0.id) }
            }
            .onChange(of: selectedProvider) { _, next in
                if let match = servingProviders.first(where: { $0.id == next }) { selectedModel = match.defaultModel }
            }
            if let prov = servingProviders.first(where: { $0.id == selectedProvider }) {
                Text(prov.note).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                TextField("Model ID", text: $selectedModel).textFieldStyle(.roundedBorder)
                Button("Fetch Models") { orbio.refreshPrivateModels() }.controlSize(.small)
                Button("Verify Provider") { orbio.runDoctor(provider: selectedProvider, model: selectedModel) }
                    .controlSize(.small).disabled(!orbio.isConnected)
            }
            if !orbio.privateModels.isEmpty {
                if filteredPrivate.isEmpty {
                    Text("No live models returned for \(selectedProvider). Enter a model ID above or switch providers.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    Picker("Live models (\(filteredPrivate.count.formatted()))", selection: $selectedModel) {
                        ForEach(filteredPrivate.prefix(100)) { m in
                            Text(m.id).tag(m.id)
                        }
                    }
                }
            }
            if let doc = orbio.doctorSummary {
                Text(doc).font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true)
            }
            TextEditor(text: $promptText)
                .font(.body)
                .frame(minHeight: 84, maxHeight: 180)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.12)))
            HStack {
                Text("Single text prompt · no tools · no streaming · never falls back to Standard Cloud")
                    .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                TextField("Max tokens", text: $maxTokensText)
                    .frame(minWidth: 72, maxWidth: 110)
                    .textFieldStyle(.roundedBorder)
                    .monospacedDigit()
                if orbio.activeOperationId != nil {
                    Button("Cancel") { orbio.cancelActiveOperation() }.controlSize(.small)
                }
                Button("Send Private Text") {
                    orbio.runPrivateText(provider: selectedProvider, model: selectedModel, prompt: promptText, maxTokens: parsedMaxTokens)
                }
                .buttonStyle(.cloakProminent).controlSize(.small)
                .disabled(!orbio.isConnected || promptText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || maxTokensInvalid || orbio.busyMessage != nil)
            }
            if maxTokensInvalid {
                Text("Max tokens must be a positive whole number (up to 262,144).")
                    .font(.caption2).foregroundStyle(.red)
            }
            if let res = orbio.lastPrivateResult {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Image(systemName: "checkmark.shield.fill").foregroundStyle(.green)
                        Text("Evidence verified for this response · Serving provider: \(res.provider)")
                            .font(.caption.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 8)
                        Button("View verification details") { inspectingReceipt = res.receipt }.controlSize(.mini)
                    }
                    ScrollView {
                        Text(res.text).textSelection(.enabled).font(.callout).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 220)
                }
                .padding(8)
                .background(Color.green.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
            }
        }
    }

    @ViewBuilder private var gatewaySections: some View {
        let q = gatewayQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = q.isEmpty ? orbio.gatewayModels : orbio.gatewayModels.filter { $0.id.lowercased().contains(q) || $0.name.lowercased().contains(q) }
        Section("Orbio Standard Cloud Gateway (Non-Attested)") {
            Text("Standard OpenAI (`/api/v1`) and Anthropic (`/api/v1/messages`) gateway billed to your Orbio balance. Plaintext is visible to the Orbio gateway and serving host (`verificationStatus: none`). Cloak NEVER silently falls back from Incognito to this route.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                let total = orbio.gatewayModels.count
                Text("Live catalog: \(total.formatted()) \(total == 1 ? "model" : "models") loaded").font(.callout).monospacedDigit()
                Spacer()
                Button("Refresh Catalog") { gatewayShown = pageStep; orbio.refreshGatewayModels() }.controlSize(.small)
            }
            if !orbio.gatewayModels.isEmpty {
                TextField("Filter models…", text: $gatewayQuery)
                    .textFieldStyle(.roundedBorder)
                    .onChange(of: gatewayQuery) { _, _ in gatewayShown = pageStep }
                Text("Showing \(min(gatewayShown, filtered.count).formatted()) of \(filtered.count.formatted())")
                    .font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                ForEach(filtered.prefix(gatewayShown)) { m in
                    HStack(spacing: 8) {
                        Text(m.id).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).help(m.id)
                        Spacer(minLength: 8)
                        if m.supportsTools { Text("tools").font(.caption2).foregroundStyle(.secondary) }
                        if m.supportsVision { Text("vision").font(.caption2).foregroundStyle(.secondary) }
                    }
                }
                if filtered.count > gatewayShown {
                    Button("Show \(min(pageStep, filtered.count - gatewayShown)) more (\(filtered.count - gatewayShown) left)") {
                        gatewayShown += pageStep
                    }.controlSize(.small)
                }
            }
        }
    }

    @ViewBuilder private var toolsSections: some View {
        let selectedTool = orbio.tools.first(where: { $0.name == selectedToolName })
        Section("Orbio Hosted Tools & MCP (Outside Enclave)") {
            Text("External tools receive plaintext inputs outside the confidential enclave. Publishing tools (`social.post`, `social.post.delete`) require the `social` scope plus explicit confirmation.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                TextField("Tool name", text: $selectedToolName).textFieldStyle(.roundedBorder)
                Button("Load Tools") { orbio.refreshTools() }.controlSize(.small)
            }
            if !orbio.tools.isEmpty {
                Picker("Available tools (\(orbio.tools.count.formatted()))", selection: $selectedToolName) {
                    ForEach(orbio.tools.prefix(200)) { t in Text(t.name).tag(t.name) }
                }
                if let desc = selectedTool?.description, !desc.isEmpty {
                    Text(desc).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            TextEditor(text: $toolArgsJSON).font(.caption.monospaced()).frame(minHeight: 56, maxHeight: 140)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.12)))
            HStack {
                Toggle("Confirm public publish (required for social.*)", isOn: $toolPublishConfirmed).font(.caption)
                Spacer()
                Button("Run Tool") {
                    orbio.invokeTool(name: selectedToolName, argsJSON: toolArgsJSON, publishConfirmed: toolPublishConfirmed)
                }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!orbio.isConnected || orbio.busyMessage != nil)
            }
            if let out = orbio.lastToolOutput {
                ScrollView { Text(out).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(maxHeight: 140)
            }
        }
    }

    @ViewBuilder private var infraSections: some View {
        let selectedInfra = orbio.infraTools.first(where: { $0.name == selectedInfraName })
        Section("Orbio Managed Agent Infrastructure (`infra` scope)") {
            Text("Manage E2B sandboxes, Vercel deploys, Fly.io servers, Supabase DBs, and AgentMail inboxes. Funded mutations persist an idempotency key in Cloak's operation journal before dispatch and are never auto-replayed on lost responses.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                TextField("Infra tool", text: $selectedInfraName).textFieldStyle(.roundedBorder)
                Button("Load Infra Tools") { orbio.refreshInfraTools() }.controlSize(.small).disabled(!orbio.isConnected)
            }
            if !orbio.infraTools.isEmpty {
                Picker("Infra operations (\(orbio.infraTools.count.formatted()))", selection: $selectedInfraName) {
                    ForEach(orbio.infraTools.prefix(200)) { t in
                        Text("\(t.name)\(t.mutatesRemoteState ? " [funded]" : " [read-only]")").tag(t.name)
                    }
                }
                if let desc = selectedInfra?.description, !desc.isEmpty {
                    Text(desc).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            TextEditor(text: $infraArgsJSON).font(.caption.monospaced()).frame(minHeight: 56, maxHeight: 140)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.12)))
            Toggle("I acknowledge funded workspaces may be deleted upon expiry.", isOn: $infraExpiryAccepted).font(.caption)
            Toggle("I acknowledge local cancel does not stop remote resources.", isOn: $infraNonAbortableAccepted).font(.caption)
            HStack {
                Spacer()
                Button("Execute Infra Operation") {
                    orbio.invokeInfra(name: selectedInfraName, argsJSON: infraArgsJSON, expiryAccepted: infraExpiryAccepted, nonAbortableAccepted: infraNonAbortableAccepted)
                }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!orbio.isConnected || orbio.busyMessage != nil)
            }
            if let out = orbio.lastInfraOutput {
                ScrollView { Text(out).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(maxHeight: 140)
            }
        }
    }

    private func connectionBadgeTitle(_ state: String?) -> String {
        switch state {
        case "connected": "Connected"
        case "refreshUncertain": "Reconnect Needed"
        case "revoked": "Revoked"
        case "suspendedByProfile": "Paused by Profile"
        default: "Not Connected"
        }
    }

    private func connectionBadgeTone(_ state: String?) -> Tone {
        switch state {
        case "connected": .ready
        case "refreshUncertain", "revoked": .attention
        case "suspendedByProfile": .blocked
        default: .off
        }
    }
}

private struct OrbioReceiptSheet: View {
    let receipt: OrbioVerificationReceiptDTO
    let onClose: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Image(systemName: receipt.outcome == "evidenceVerified" ? "checkmark.shield.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(receipt.outcome == "evidenceVerified" ? .green : .orange)
                Text("Orbio Incognito Verification Details").font(.headline)
                Spacer()
                Button("Done", action: onClose).buttonStyle(.cloakProminent).controlSize(.small)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    LabeledContent("Serving provider", value: receipt.servingProvider)
                    LabeledContent("Protocol", value: receipt.protocolName)
                    LabeledContent("Model") {
                        Text(receipt.model).font(.callout.monospaced()).textSelection(.enabled).lineLimit(2).truncationMode(.middle)
                    }
                    LabeledContent("Upstream evidence") {
                        Text(receipt.scope.upstreamEvidence).font(.callout.monospaced()).textSelection(.enabled)
                    }
                    LabeledContent("Key source") {
                        Text(receipt.scope.keySource).font(.callout.monospaced()).textSelection(.enabled).lineLimit(2).truncationMode(.middle)
                    }
                    LabeledContent("Compose pinned", value: receipt.scope.composePinned ? "Yes" : "No")
                    LabeledContent("Key custody appraised", value: receipt.scope.keyCustodyAppraised ? "Yes" : "No (false — honest upstream scope)")
                    LabeledContent("Cost status", value: receipt.costStatus)
                    if let notice = receipt.chargeNotice {
                        Text(notice).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                    Text(receipt.scope.honestyNote).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    if !receipt.attestationChecks.isEmpty || !receipt.receiptChecks.isEmpty {
                        Text("Attestation & receipt checks").font(.subheadline.weight(.semibold))
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(receipt.attestationChecks, id: \.self) { line in
                                Text("• \(line)").font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            }
                            ForEach(receipt.receiptChecks, id: \.self) { line in
                                Text("• \(line)").font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(18)
        .frame(minWidth: 480, idealWidth: 560, maxHeight: 560)
    }
}
