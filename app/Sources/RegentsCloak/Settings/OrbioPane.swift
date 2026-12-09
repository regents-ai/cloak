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

    @State private var activeSection: SuiteSection = .incognito
    @State private var selectedProvider: String = "phala"
    @State private var selectedModel: String = "deepseek/deepseek-v3.2"
    @State private var promptText: String = ""
    @State private var maxTokensText: String = "1024"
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

    var body: some View {
        let conn = orbio.status?.connection
        Section {
            HStack(spacing: 10) {
                CloudProviderLogo(provider: .orbio, size: 20)
                    .frame(width: 32, height: 32)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 8) {
                        Text("Orbio Suite").font(.headline)
                        StatusPill(connectionBadgeTitle(conn?.state), connectionBadgeTone(conn?.state))
                    }
                    Text("Optional OAuth 2.1 provider: Attested Private Text (38 models), Standard Cloud Gateway (737 models), Hosted Tools (23), and Managed Infra.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Spacer()
            }
            .padding(.vertical, 2)

            if orbio.isRefreshUncertain || orbio.isRevoked {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                    Text(conn?.uncertainReason ?? (orbio.isRevoked ? "Orbio revoked this session upstream. Reconnect your account to continue." : "Previous rotating token refresh was interrupted. Reconnect to restore without replaying old credentials."))
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Button("Reconnect…") { orbio.startOAuth() }.buttonStyle(.cloakProminent).controlSize(.small)
                }
            }

            HStack(spacing: 8) {
                if orbio.isConnected {
                    if let bal = conn?.keyInfo?.balanceUsd {
                        Text("Balance: \(bal.formatted(.currency(code: "USD")))").font(.callout).monospacedDigit()
                    }
                    if let bps = conn?.keyInfo?.appFeeBps, bps > 0 {
                        Text("App fee: \(Double(bps) / 100.0, specifier: "%.2f")%").font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Refresh Balance") { orbio.refreshBalance() }.controlSize(.small)
                    Button("Disconnect Locally") { orbio.disconnectLocal() }.controlSize(.small)
                    Button("Revoke Upstream…", role: .destructive) { confirmingRevoke = true }.controlSize(.small)
                } else {
                    Text("Public PKCE OAuth (`orbio_app_5lT7ZcfV-CrUUIpb8hw2-w`). No secret stored in app; refresh tokens stay in Cloak's sealed store.")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Button("Connect Orbio…") { orbio.startOAuth() }
                        .buttonStyle(.cloakProminent).controlSize(.small)
                        .disabled(settings.securityProfile != .privateCloud)
                }
            }

            if orbio.isConnected {
                HStack(spacing: 6) {
                    Text("Scopes:").font(.caption).foregroundStyle(.secondary)
                    ForEach(conn?.grantedScopes ?? [], id: \.self) { scope in
                        Text(scope).font(.caption2.monospaced()).padding(.horizontal, 6).padding(.vertical, 2)
                            .background(Color.primary.opacity(0.07), in: Capsule())
                    }
                    Spacer()
                    if !(conn?.grantedScopes.contains("tools") ?? false) {
                        Button("+ Tools") { orbio.startOAuth(extraScopes: ["tools"]) }.controlSize(.mini)
                    }
                    if !(conn?.grantedScopes.contains("social") ?? false) {
                        Button("+ Social") { orbio.startOAuth(extraScopes: ["tools", "social"]) }.controlSize(.mini)
                    }
                    if !(conn?.grantedScopes.contains("infra") ?? false) {
                        Button("+ Infra") { orbio.startOAuth(extraScopes: ["tools", "infra"]) }.controlSize(.mini)
                    }
                }
            }

            if let busy = orbio.busyMessage {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text(busy).font(.caption).foregroundStyle(.secondary) }
            }
            if let err = orbio.errorMessage {
                Text(err).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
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
            Section("Recent Verification Receipts") {
                ForEach(receipts.prefix(6)) { r in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("\(r.servingProvider) · \(r.model)").font(.callout.weight(.medium))
                            Text(r.outcome == "evidenceVerified" ? "Evidence verified · \(r.attestationChecks.count) checks" : (r.chargeNotice ?? "Unverified / Charge status pending"))
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button("Inspect…") { inspectingReceipt = r }.controlSize(.small)
                    }
                }
            }
        }
        Color.clear.frame(height: 0)
            .onAppear { orbio.refreshStatus() }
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
                Text(prov.note).font(.caption).foregroundStyle(.secondary)
            }
            HStack {
                TextField("Model ID", text: $selectedModel).textFieldStyle(.roundedBorder)
                Button("Fetch 38 Models") { orbio.refreshPrivateModels() }.controlSize(.small)
                Button("Verify Provider") { orbio.runDoctor(provider: selectedProvider, model: selectedModel) }
                    .controlSize(.small).disabled(!orbio.isConnected)
            }
            if !orbio.privateModels.isEmpty {
                Picker("Live models (\(orbio.privateModels.filter { $0.provider == selectedProvider }.count))", selection: $selectedModel) {
                    ForEach(orbio.privateModels.filter { $0.provider == selectedProvider }) { m in
                        Text(m.name).tag(m.id)
                    }
                }
            }
            if let doc = orbio.doctorSummary {
                Text(doc).font(.caption).foregroundStyle(.green)
            }
            TextEditor(text: $promptText)
                .font(.body)
                .frame(minHeight: 84)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.12)))
            HStack {
                Text("Single text prompt · no tools · no streaming · never falls back to Standard Cloud")
                    .font(.caption2).foregroundStyle(.secondary)
                Spacer()
                TextField("Max tokens", text: $maxTokensText).frame(width: 72).textFieldStyle(.roundedBorder)
                if orbio.activeOperationId != nil {
                    Button("Cancel") { orbio.cancelActiveOperation() }.controlSize(.small)
                }
                Button("Send Private Text") {
                    orbio.runPrivateText(provider: selectedProvider, model: selectedModel, prompt: promptText, maxTokens: UInt32(maxTokensText))
                }
                .buttonStyle(.cloakProminent).controlSize(.small)
                .disabled(!orbio.isConnected || promptText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || orbio.busyMessage != nil)
            }
            if let res = orbio.lastPrivateResult {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Image(systemName: "checkmark.shield.fill").foregroundStyle(.green)
                        Text("Evidence verified for this response · Serving provider: \(res.provider)").font(.caption.weight(.semibold))
                        Spacer()
                        Button("View verification details") { inspectingReceipt = res.receipt }.controlSize(.mini)
                    }
                    Text(res.text).textSelection(.enabled).font(.callout).fixedSize(horizontal: false, vertical: true)
                }
                .padding(8)
                .background(Color.green.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
            }
        }
    }

    @ViewBuilder private var gatewaySections: some View {
        Section("Orbio Standard Cloud Gateway (Non-Attested)") {
            Text("Standard OpenAI (`/api/v1`) and Anthropic (`/api/v1/messages`) gateway billed to your Orbio balance. Plaintext is visible to the Orbio gateway and serving host (`verificationStatus: none`). Cloak NEVER silently falls back from Incognito to this route.")
                .font(.caption).foregroundStyle(.secondary)
            HStack {
                Text("Live catalog: \(orbio.gatewayModels.count) models loaded").font(.callout)
                Spacer()
                Button("Refresh 737-Model Catalog") { orbio.refreshGatewayModels() }.controlSize(.small)
            }
            if !orbio.gatewayModels.isEmpty {
                ForEach(orbio.gatewayModels.prefix(10)) { m in
                    HStack {
                        Text(m.id).font(.caption.monospaced())
                        Spacer()
                        if m.supportsTools { Text("tools").font(.caption2).foregroundStyle(.secondary) }
                        if m.supportsVision { Text("vision").font(.caption2).foregroundStyle(.secondary) }
                    }
                }
            }
        }
    }

    @ViewBuilder private var toolsSections: some View {
        Section("Orbio Hosted Tools & MCP (Outside Enclave)") {
            Text("External tools receive plaintext inputs outside the confidential enclave. Publishing tools (`social.post`, `social.post.delete`) require the `social` scope plus explicit confirmation.")
                .font(.caption).foregroundStyle(.secondary)
            HStack {
                TextField("Tool name", text: $selectedToolName).textFieldStyle(.roundedBorder)
                Button("Load 23 Tools") { orbio.refreshTools() }.controlSize(.small)
            }
            if !orbio.tools.isEmpty {
                Picker("Available tools", selection: $selectedToolName) {
                    ForEach(orbio.tools) { t in Text("\(t.name) — \(t.description)").tag(t.name) }
                }
            }
            TextEditor(text: $toolArgsJSON).font(.caption.monospaced()).frame(minHeight: 56)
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
        Section("Orbio Managed Agent Infrastructure (`infra` scope)") {
            Text("Manage E2B sandboxes, Vercel deploys, Fly.io servers, Supabase DBs, and AgentMail inboxes. Funded mutations persist an idempotency key in Cloak's operation journal before dispatch and are never auto-replayed on lost responses.")
                .font(.caption).foregroundStyle(.secondary)
            HStack {
                TextField("Infra tool", text: $selectedInfraName).textFieldStyle(.roundedBorder)
                Button("Load Infra Tools") { orbio.refreshInfraTools() }.controlSize(.small).disabled(!orbio.isConnected)
            }
            if !orbio.infraTools.isEmpty {
                Picker("Infra operations", selection: $selectedInfraName) {
                    ForEach(orbio.infraTools) { t in Text("\(t.name)\(t.mutatesRemoteState ? " [funded]" : " [read-only]")").tag(t.name) }
                }
            }
            TextEditor(text: $infraArgsJSON).font(.caption.monospaced()).frame(minHeight: 56)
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
            LabeledContent("Serving provider", value: receipt.servingProvider)
            LabeledContent("Protocol", value: receipt.protocolName)
            LabeledContent("Model", value: receipt.model)
            LabeledContent("Upstream evidence", value: receipt.scope.upstreamEvidence)
            LabeledContent("Key source", value: receipt.scope.keySource)
            LabeledContent("Compose pinned", value: receipt.scope.composePinned ? "Yes" : "No")
            LabeledContent("Key custody appraised", value: receipt.scope.keyCustodyAppraised ? "Yes" : "No (false — honest upstream scope)")
            LabeledContent("Cost status", value: receipt.costStatus)
            if let notice = receipt.chargeNotice {
                Text(notice).font(.caption).foregroundStyle(.secondary)
            }
            Text(receipt.scope.honestyNote).font(.caption).foregroundStyle(.secondary)
            if !receipt.attestationChecks.isEmpty {
                Text("Attestation checks").font(.subheadline.weight(.semibold))
                ScrollView {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(receipt.attestationChecks, id: \.self) { line in
                            Text("• \(line)").font(.caption.monospaced()).textSelection(.enabled)
                        }
                        ForEach(receipt.receiptChecks, id: \.self) { line in
                            Text("• \(line)").font(.caption.monospaced()).textSelection(.enabled)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 160)
            }
        }
        .padding(18)
        .frame(width: 560)
    }
}
