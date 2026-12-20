import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

enum GrayPaneMode {
    case cloud
    case work
}

private enum GraySupplyTab: String, CaseIterable, Identifiable {
    case directAPI = "Direct API (v2.9)"
    case byoc = "BYOC Enclave"
    var id: Self { self }
}

struct GrayPane: View {
    let mode: GrayPaneMode
    @Bindable var settings: AppSettings
    let supervisor: Supervisor
    let isVisible: Bool
    var showFunds: (() -> Void)?
    var onOpenCloudSettings: (() -> Void)?
    var onExternalURL: ((URL) -> Void)?

    @State private var store = GrayStore.shared
    @State private var pinDraft = ""
    @State private var modelQuery = ""
    @State private var marketQuery = ""
    @State private var supplyTab: GraySupplyTab = .directAPI
    @State private var draft = GrayValidationDraft()
    @State private var probeKey = ""
    @State private var selfRefDraft = ""
    @State private var copiedID: String?
    @State private var pendingExternalURL: URL?

    private static let keysURL = URL(string: "https://gray.ai/app/keys")!
    private static let creditsURL = URL(string: "https://gray.ai/app/credits/add")!
    private static let provideURL = URL(string: "https://gray.ai/app/provide/setup")!
    private static let standardURL = URL(string: "https://gray.ai/docs/api-provider-standard")!
    private static let docsURL = URL(string: "https://gray.ai/docs")!

    private static let routingModes: [(id: String, label: String)] = [
        ("standard", "Standard (balanced)"),
        ("interactive", "Interactive (low TTFT)"),
        ("autonomous", "Autonomous (coding agents)"),
        ("flex", "Flex (lowest cost)"),
    ]

    private static let protocols: [(id: String, label: String)] = [
        ("open_ai_chat", "OpenAI Chat"),
        ("open_ai_responses", "OpenAI Responses"),
        ("anthropic_messages", "Anthropic Messages"),
        ("gemini", "Gemini"),
        ("aws_bedrock", "AWS Bedrock"),
        ("open_ai_videos", "OpenAI Videos v2.5"),
        ("embeddings", "Embeddings"),
        ("rerank", "Rerank"),
    ]

    private static let authHeaders: [(id: String, label: String)] = [
        ("authorization", "Authorization: Bearer"),
        ("x-api-key", "x-api-key"),
        ("x-goog-api-key", "x-goog-api-key"),
    ]

    private var torRunning: Bool {
        supervisor.phase == .running && supervisor.torSocket != nil
    }

    private var networkAllowed: Bool {
        settings.effectiveSecurityProfile == .privateCloud && !settings.offlineSessionEnforced
    }

    private var activeModels: [GrayCatalogModelDTO] {
        store.catalog?.models ?? []
    }

    private var selectedModelID: String {
        let saved = settings.compatModel(for: .gray).trimmingCharacters(in: .whitespacesAndNewlines)
        return saved.isEmpty ? (store.snapshot?.defaultModel ?? "deepseek/deepseek-v4.1-flash") : saved
    }

    private var filteredModels: [GrayCatalogModelDTO] {
        let q = modelQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return activeModels }
        return activeModels.filter { m in
            m.id.lowercased().contains(q)
                || m.displayName.lowercased().contains(q)
                || m.protocols.contains { $0.lowercased().contains(q) }
        }
    }

    private var filteredMarket: [GrayCatalogModelDTO] {
        let q = marketQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let base = activeModels.filter { $0.pricing.inputMicrousdPerMillion != nil }
        guard !q.isEmpty else { return base }
        return base.filter { m in
            m.id.lowercased().contains(q) || m.displayName.lowercased().contains(q)
        }
    }

    private func openURL(_ url: URL) {
        if let onExternalURL {
            onExternalURL(url)
        } else {
            pendingExternalURL = url
        }
    }

    private func copySnippet(_ id: String, text: String) {
        Clipboard.copy(text)
        copiedID = id
    }

    var body: some View {
        let modeTag = mode == .cloud ? "cloud" : "work"
        let taskKey = "\(modeTag)-\(isVisible)-\(settings.effectiveSecurityProfile.rawValue)"
            + "-\(settings.offlineSessionEnforced)-\(torRunning)-\(settings.grayViaTor)"
        Group {
            if mode == .cloud {
                cloudSections
            } else {
                Form { workSections }
                    .formStyle(.grouped)
            }
        }
        .textSelection(.enabled)
        .cloakExternalBrowserSheet($pendingExternalURL)
        .onDisappear {
            probeKey = ""
            store.invalidatePending(clearTransient: false)
        }
        .task(id: taskKey) {
            if !networkAllowed {
                probeKey = ""
                store.clearSensitiveState()
            }
            guard isVisible else {
                probeKey = ""
                store.invalidatePending(clearTransient: true)
                return
            }
            pinDraft = settings.grayPinRef
            await store.refreshStatus(
                settings: settings,
                torSocket: supervisor.torSocket,
                doorPort: settings.doorPort
            )
            if settings.grayViaTor != store.snapshot?.config.viaTor {
                GrayStore.syncViaTor(settings.grayViaTor)
            }
        }
    }

    @ViewBuilder
    private var bannersSection: some View {
        if settings.grayViaTor && !torRunning {
            Section {
                InlineStartTorBanner(
                    message: "Tor is enabled for MegaETH Gray.ai, and Tor is stopped.",
                    supervisor: supervisor,
                    settings: settings
                )
            }
        }
        if !networkAllowed {
            Section {
                Text(
                    settings.offlineSessionEnforced
                        ? "Offline Session is active — Gray.ai network requests are paused."
                        : "MegaETH Gray.ai requires Cloud allowed (disabled under Local only / Anon only)."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        if let err = store.errorMessage, !err.isEmpty {
            Section {
                Label(err, systemImage: "exclamationmark.triangle.fill")
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
        } else if let ok = store.statusBanner, !ok.isEmpty {
            Section {
                Label(ok, systemImage: "checkmark.circle")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder
    private var cloudSections: some View {
        let ctx = SettingsView.CloudPrivacyTaxonomy.Context(settings: settings, torRunning: torRunning)
        PrivateCloudBrandHeader(spec: .gray, showFunds: showFunds ?? {})
        bannersSection

        Section {
            PrivacyFactMatrixView(providerID: "gray", context: ctx)
            Text(
                "Intel TDX gateway · serving hosts see plaintext · "
                    + "receipts verifiable via gray-lane-verify within 30 days."
            )
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }

        Section {
            CloudAPIKeyRow(
                ops: .forCompat(
                    id: "gray",
                    keychain: .gray,
                    route: .gray,
                    label: "MegaETH Gray.ai",
                    allowNetwork: networkAllowed,
                    torBlocked: settings.grayViaTor && !torRunning,
                    chutesE2EE: false
                )
            )
            if let key = store.keyStatus {
                LabeledContent("Key Label", value: key.name)
                if let bal = key.balanceMicroUsd {
                    LabeledContent("Balance (gCREDIT)", value: GrayStore.formatMicroUSD(bal))
                }
                if let rem = key.limitRemainingMicroUsd {
                    LabeledContent("Limit Remaining", value: GrayStore.formatMicroUSD(rem))
                }
            }
            Button {
                Task { await store.checkBalance(settings: settings, torSocket: supervisor.torSocket) }
            } label: {
                Text(store.busyOp == "balance" ? "Checking /v1/key…" : "Check Balance (GET /v1/key)")
            }
            .disabled(!networkAllowed || (settings.grayViaTor && !torRunning) || store.busyOp != nil)
        } header: {
            Text("API Key & Credits")
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("1 gCREDIT = $1.00 USD on MegaETH chain 4326. Key stays in macOS Keychain.")
                HStack(spacing: 12) {
                    Button("Manage Keys ↗") { openURL(Self.keysURL) }.buttonStyle(.link)
                    Button("Add gCREDIT ↗") { openURL(Self.creditsURL) }.buttonStyle(.link)
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
        }

        Section {
            Toggle(
                "Route Gray.ai through Tor",
                isOn: Binding(
                    get: { settings.grayViaTor },
                    set: { next in
                        settings.grayViaTor = next
                        store.invalidatePending(clearTransient: true)
                        Task {
                            await store.saveConfig(
                                settings: settings,
                                viaTor: next,
                                torSocket: supervisor.torSocket,
                                doorPort: settings.doorPort,
                                banner: next ? "Gray.ai set to route via Tor." : "Gray.ai set to direct HTTPS."
                            )
                        }
                    }
                )
            )
            Picker(
                "Routing mode",
                selection: Binding(
                    get: { settings.grayRoutingMode },
                    set: { next in
                        Task {
                            await store.saveConfig(
                                settings: settings,
                                routingMode: next,
                                torSocket: supervisor.torSocket,
                                doorPort: settings.doorPort,
                                banner: "Saved x-gray-routing mode: \(next)."
                            )
                        }
                    }
                )
            ) {
                ForEach(Self.routingModes, id: \.id) { item in
                    Text(item.label).tag(item.id)
                }
            }
            Toggle(
                "Trusted hosts only",
                isOn: Binding(
                    get: { settings.grayTrustedHosts },
                    set: { next in
                        Task {
                            await store.saveConfig(
                                settings: settings,
                                trustedHosts: next,
                                torSocket: supervisor.torSocket,
                                doorPort: settings.doorPort,
                                banner: next ? "Pinned trusted hosts only." : "Allowed open-market hosts."
                            )
                        }
                    }
                )
            )
            Toggle(
                "Exclude relay changes",
                isOn: Binding(
                    get: { settings.grayExcludeRelayChanges },
                    set: { next in
                        Task {
                            await store.saveConfig(
                                settings: settings,
                                excludeRelayChanges: next,
                                torSocket: supervisor.torSocket,
                                doorPort: settings.doorPort,
                                banner: "Updated relay-change routing preference."
                            )
                        }
                    }
                )
            )
            VStack(alignment: .leading, spacing: 6) {
                TextField("Optional 64-hex route pin (provider_ref / supplier_ref)", text: $pinDraft)
                    .font(.system(.caption, design: .monospaced))
                HStack(spacing: 8) {
                    Button("Save Pin") {
                        let trimmed = pinDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                        if !trimmed.isEmpty && !GrayStore.isValidHexRef(trimmed) {
                            store.setValidationError("Route pin must be empty or exactly 64 hex characters.")
                            return
                        }
                        Task {
                            await store.saveConfig(
                                settings: settings,
                                pinRef: trimmed,
                                torSocket: supervisor.torSocket,
                                doorPort: settings.doorPort,
                                banner: trimmed.isEmpty ? "Cleared Gray route pin." : "Saved 64-hex Gray route pin."
                            )
                        }
                    }
                    .disabled(store.busyOp != nil)
                    if !settings.grayPinRef.isEmpty {
                        Button("Clear") {
                            pinDraft = ""
                            Task {
                                await store.saveConfig(
                                    settings: settings,
                                    pinRef: "",
                                    torSocket: supervisor.torSocket,
                                    doorPort: settings.doorPort,
                                    banner: "Cleared Gray route pin."
                                )
                            }
                        }
                        .disabled(store.busyOp != nil)
                    }
                }
            }
        } header: {
            Text("Routing & Transport")
        } footer: {
            Text("Gray.ai's Tor toggle is independent of Private Funds' mandatory Tor routing.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }

        if let incidents = store.catalog?.incidents, !incidents.isEmpty {
            Section("Active Incidents (\(incidents.count))") {
                ForEach(incidents) { inc in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(inc.title).font(.subheadline.weight(.medium))
                        Text(inc.status.capitalized).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        }

        Section("Catalog & Models") {
            LabeledContent("Selected Model", value: selectedModelID)
            Button {
                Task {
                    await store.refreshCatalog(
                        settings: settings,
                        torSocket: supervisor.torSocket,
                        doorPort: settings.doorPort
                    )
                }
            } label: {
                Text(store.busyOp == "catalog" ? "Refreshing Catalog…" : "Refresh Catalog & Incidents")
            }
            .disabled(!networkAllowed || (settings.grayViaTor && !torRunning) || store.busyOp != nil)

            if !activeModels.isEmpty {
                TextField("Filter models or protocols", text: $modelQuery)
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 6) {
                        ForEach(filteredModels) { model in
                            Button {
                                settings.setCompatModel(model.id, for: .gray)
                                Task {
                                    await store.saveConfig(
                                        settings: settings,
                                        selectedModel: model.id,
                                        torSocket: supervisor.torSocket,
                                        doorPort: settings.doorPort,
                                        banner: "Selected \(model.id)."
                                    )
                                }
                            } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Text(model.id)
                                            .font(.system(.caption, design: .monospaced))
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                        Spacer(minLength: 4)
                                        if model.id == selectedModelID {
                                            Image(systemName: "checkmark")
                                                .font(.caption.weight(.semibold))
                                        }
                                    }
                                    Text(modelPriceLine(model))
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.vertical, 3)
                            }
                            .buttonStyle(.plain)
                            Divider()
                        }
                    }
                }
                .frame(maxHeight: 220)
            } else {
                Text("Press Refresh to load live models from gray.ai/api/v1/catalog.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }

        if let plan = store.snapshot?.routePlan {
            Section {
                snippetBlock(
                    id: "incognito",
                    title: "Cloak Incognito (127.0.0.1:\(settings.doorPort)/v1)",
                    code: plan.envSnippet
                )
                snippetBlock(
                    id: "routing",
                    title: "Active x-gray-routing Header",
                    code: plan.routingHeaderJson
                )
                snippetBlock(
                    id: "verify",
                    title: "Verify x-receipt-id Locally",
                    code: plan.laneVerifySnippet
                )
            } header: {
                Text("Cloak Incognito & Receipt Verification")
            } footer: {
                Text("4 local-only MCP tools available (cloak_gray_*). Remote leases are blocked.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private var workSections: some View {
        Section {
            HStack(spacing: 10) {
                BrandLogoView(asset: .gray, size: 28)
                VStack(alignment: .leading, spacing: 2) {
                    Text("MegaETH Gray.ai · Provide").font(.headline)
                    Text("Supply inference via Direct API (Standard v2.9) or BYOC CVM.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                if let onOpenCloudSettings {
                    Button("Open Cloud Settings") { onOpenCloudSettings() }
                }
                HStack(spacing: 12) {
                    Button("Provide Setup ↗") { openURL(Self.provideURL) }.buttonStyle(.link)
                    Button("Standard v2.9 ↗") { openURL(Self.standardURL) }.buttonStyle(.link)
                    Button("Docs ↗") { openURL(Self.docsURL) }.buttonStyle(.link)
                }
            }
            .font(.caption)
        }

        bannersSection

        Section("Economics & Disclosures") {
            let d = store.snapshot?.disclosures
            Text(
                d?.providerEconomicsNote
                    ?? "Direct API providers keep 100% of their set price (Gray adds 5% to buyers). "
                    + "Earnings accrue in gCREDIT on MegaETH; withdrawals are not open yet (no ROI claims)."
            )
            .font(.caption)
            .fixedSize(horizontal: false, vertical: true)
            Text(
                d?.providerHoldbackAndChecksNote
                    ?? "Holdback: 25% for 14d (new) -> 10% for 7d (30d clean) on Direct API, "
                    + "or 5% for 7d on BYOC CVM. Automated check spend caps at max($10/day, 1% of 24h earnings)."
            )
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }

        Section("Supply Mode") {
            Picker("Mode", selection: $supplyTab) {
                ForEach(GraySupplyTab.allCases) { tab in
                    Text(tab.rawValue).tag(tab)
                }
            }
            .pickerStyle(.segmented)
            if supplyTab == .byoc {
                Text(
                    "BYOC runs inside a Gray-managed confidential VM image with a lower 5% / 7-day holdback. "
                        + "Onboard and verify images in the Gray Console → Provide Setup."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                Button("Launch Provide Setup ↗") { openURL(Self.provideURL) }
            }
        }

        if supplyTab == .directAPI {
            Section("Standard v2.9 Pre-Flight Validator") {
                TextField("https://api.yourdomain.com/v1 or Bedrock ARN", text: $draft.baseUrl)
                    .font(.system(.caption, design: .monospaced))
                Picker("Protocol", selection: $draft.protocolId) {
                    ForEach(Self.protocols, id: \.id) { p in Text(p.label).tag(p.id) }
                }
                Picker("Auth Header", selection: $draft.authHeader) {
                    ForEach(Self.authHeaders, id: \.id) { h in Text(h.label).tag(h.id) }
                }
                TextField("Optional custom model path", text: $draft.customModelPath)
                    .font(.system(.caption, design: .monospaced))
                if draft.protocolId == "aws_bedrock" {
                    TextField("AWS Bedrock inference profile ARN", text: $draft.bedrockProfileArn)
                        .font(.system(.caption, design: .monospaced))
                }
                SecureField("Optional endpoint key (live probe only, never saved)", text: $probeKey)
                    .font(.system(.caption, design: .monospaced))
                HStack(spacing: 10) {
                    Button("Validate Offline") {
                        Task { await store.validateV29(draft, probeKey: probeKey) }
                    }
                    .disabled(store.busyOp != nil)
                    Button("Live TLS Probe") {
                        Task {
                            await store.probeEndpoint(
                                draft,
                                probeKey: probeKey,
                                settings: settings,
                                torSocket: supervisor.torSocket
                            )
                        }
                    }
                    .disabled(!networkAllowed || (settings.grayViaTor && !torRunning) || store.busyOp != nil)
                }
                if let report = store.validation {
                    Label(
                        report.readyToConnect ? "Ready to connect" : "Blocking issues detected",
                        systemImage: report.readyToConnect ? "checkmark.circle.fill" : "xmark.circle.fill"
                    )
                    .font(.caption.weight(.medium))
                    .foregroundStyle(report.readyToConnect ? .green : .orange)
                    ForEach(report.checks) { chk in
                        HStack(alignment: .top, spacing: 6) {
                            Image(systemName: chk.passed ? "checkmark" : "xmark")
                                .font(.caption2)
                                .foregroundStyle(chk.passed ? .green : .orange)
                            Text("[\(chk.clause)] \(chk.message)")
                                .font(.caption2)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                if let probe = store.probeResult {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(probe.summary).font(.caption.weight(.medium))
                        Text("HTTP \(probe.httpStatus) · \(probe.latencyMs) ms · \(probe.urlProbed)")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                }
            }
        }

        Section("Your Live Routes (Self-Lookup)") {
            TextField("64-hex provider_ref or supplier_ref", text: $selfRefDraft)
                .font(.system(.caption, design: .monospaced))
            Button("Find Routes in Cached Catalog") {
                Task { await store.findSelfRoutes(refHex: selfRefDraft) }
            }
            .disabled(store.busyOp != nil)
            ForEach(store.matchedRoutes) { r in
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(r.modelId) (\(r.protocolName))").font(.system(.caption, design: .monospaced))
                    Text("\(r.verificationStatus) · \(r.supplierLabel)").font(.caption2).foregroundStyle(.secondary)
                }
            }
        }

        Section("Market Opportunity (Max Supplier Price = buyer / 1.05)") {
            Button {
                Task {
                    await store.refreshCatalog(
                        settings: settings,
                        torSocket: supervisor.torSocket,
                        doorPort: settings.doorPort
                    )
                }
            } label: {
                Text(store.busyOp == "catalog" ? "Refreshing…" : "Refresh Market Catalog")
            }
            .disabled(!networkAllowed || (settings.grayViaTor && !torRunning) || store.busyOp != nil)
            if !activeModels.isEmpty {
                TextField("Filter market models", text: $marketQuery)
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 6) {
                        ForEach(filteredMarket) { m in
                            let buyerIn = m.pricing.inputMicrousdPerMillion ?? 0
                            let maxSupIn = GrayStore.maxSupplierMicroUSD(buyerIn)
                            let buyerOut = m.pricing.outputMicrousdPerMillion ?? 0
                            let maxSupOut = GrayStore.maxSupplierMicroUSD(buyerOut)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(m.id)
                                    .font(.system(.caption, design: .monospaced))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                Text(
                                    "\(m.providerCount) provider(s) · Buyer "
                                        + "\(GrayStore.formatMicroUSD(buyerIn))/\(GrayStore.formatMicroUSD(buyerOut)) · "
                                        + "Max supplier \(GrayStore.formatMicroUSD(maxSupIn))/\(GrayStore.formatMicroUSD(maxSupOut)) / 1M"
                                )
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                            }
                            Divider()
                        }
                    }
                }
                .frame(maxHeight: 240)
            } else {
                Text("Refresh to inspect live buyer pricing and maximum supplier rates.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func modelPriceLine(_ m: GrayCatalogModelDTO) -> String {
        let protos = m.protocols.prefix(3).joined(separator: ", ")
        let inStr = m.pricing.inputMicrousdPerMillion.map(GrayStore.formatMicroUSD) ?? "—"
        let outStr = m.pricing.outputMicrousdPerMillion.map(GrayStore.formatMicroUSD) ?? "—"
        return "\(m.providerCount) host(s) · \(inStr) in / \(outStr) out / 1M"
            + (protos.isEmpty ? "" : " · \(protos)")
    }

    private func snippetBlock(id: String, title: String, code: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title).font(.caption.weight(.medium))
                Spacer(minLength: 4)
                Button(copiedID == id ? "Copied" : "Copy") {
                    copySnippet(id, text: code)
                }
                .buttonStyle(.link)
                .font(.caption)
            }
            Text(code)
                .font(.system(.caption2, design: .monospaced))
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 6))
        }
    }
}
