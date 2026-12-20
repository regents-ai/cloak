import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

struct PearlWorkspaceView: View {
    @Bindable var settings: AppSettings
    let supervisor: Supervisor
    let isVisible: Bool
    @State private var store: PearlStore
    @State private var showReasoning = false
    @State private var showRawVisionURI = false
    @State private var isDropTargeted = false
    @State private var approvalQuery = ""
    @State private var receiptQuery = ""
    @State private var pendingExternalURL: URL?
    @FocusState private var keyFieldFocused: Bool
    @FocusState private var dailyCapFocused: Bool
    @Environment(\.layoutDirection) private var layoutDirection
    @ScaledMetric(relativeTo: .caption) private var uiScale: CGFloat = 100

    init(settings: AppSettings, supervisor: Supervisor, store: PearlStore = PearlStore(), isVisible: Bool = true) {
        self.settings = settings
        self.supervisor = supervisor
        self.isVisible = isVisible
        _store = State(initialValue: store)
    }

    private var scale: CGFloat { max(1, uiScale / 100) }
    private func clean(_ raw: String?) -> String? {
        let t = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return t.isEmpty ? nil : t
    }
    private var activeProfile: PearlConnectionProfileDTO { store.profile }
    private var activeCatalog: PearlCatalogSnapshotDTO? { store.catalogState.snapshot }
    private var activeAllowsCloud: Bool { !settings.offlineSessionEnforced && settings.effectiveSecurityProfile.allowsTokenInference }
    private var activeTorRunning: Bool { supervisor.torSocket != nil }
    private var hasUnappliedCustomResidency: Bool {
        store.residencyDraft == .enterpriseCustom && (
            activeProfile.residency != .enterpriseCustom
            || activeProfile.customBaseUrl != store.customBaseURLDraft.trimmingCharacters(in: .whitespacesAndNewlines)
            || PearlFormatting.validateCustomHTTPSURL(store.customBaseURLDraft) != nil
        )
    }
    private var activeActionGuide: PearlActionGuide? {
        PearlActionGuide.evaluate(
            offlineSession: settings.offlineSessionEnforced, allowsCloud: activeAllowsCloud,
            profileRefusalMessage: settings.effectiveSecurityProfile.refusalMessage(for: "Pearl"),
            hasAPIKey: store.hasAPIKey, connectionState: store.connectionState, profile: activeProfile,
            residencyDraft: store.residencyDraft, customBaseURLDraft: store.customBaseURLDraft,
            torRunning: activeTorRunning, catalog: activeCatalog, spentTodayMicroUSD: store.spentTodayMicroUSD,
            hasVisionAttachment: !store.visionDataURIDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
            doorPaused: settings.doorPaused, hasWiredAgents: !store.wiredAgents.isEmpty
        )
    }
    private var filteredModels: [PearlModelRecordDTO] {
        let q = clean(store.searchQuery)?.lowercased()
        return (activeCatalog?.models ?? []).filter { m in
            (q.map { m.id.lowercased().contains($0) || (m.ownedBy?.lowercased().contains($0) ?? false) } ?? true)
                && (store.capabilityFilter.map { m.capabilities.contains($0) } ?? true)
        }
    }
    private func searchFilter<T>(_ items: [T], query: String, text: (T) -> String) -> [T] {
        guard let q = clean(query)?.lowercased() else { return items }
        return items.filter { text($0).lowercased().contains(q) }
    }
    private var filteredApprovals: [PearlToolApprovalItem] {
        searchFilter(store.toolApprovals, query: approvalQuery) {
            "\($0.toolName) \($0.reason) \($0.riskTier.label) \($0.canonicalArgsJSON)"
        }
    }
    private var filteredReceipts: [PearlUsageReceiptDTO] {
        searchFilter(store.receipts, query: receiptQuery) {
            "\($0.modelId) \($0.endpointHost) \($0.status) \($0.redactedSummary)"
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            headerBar
            Divider()
            Form {
                bannersSection
                connectionSection
                dynamicCatalogSection
                playgroundAndValidationSection
                toolApprovalQueueSection
                codingAgentWiringSection
                spendAndReceiptsSection
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .contentMargins(.top, 8, for: .scrollContent)
            .textSelection(.enabled)
        }
        .task(id: policyTaskKey) {
            store.teardownIfBlocked(settings: settings)
            guard isVisible else { return }
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if BreakUIStore.shared.isActive {
                BreakUIStore.shared.applyPearlFixture(to: store)
                return
            }
            #endif
            store.syncExternalTorChange(settings.pearlTor)
            await store.handlePolicyChange(settings: settings)
        }
        .onReceive(NotificationCenter.default.publisher(for: .cloakEmergencyLockdown)) { _ in
            store.stopActiveRequest()
            store.teardownIfBlocked(settings: settings)
        }
        .cloakExternalBrowserSheet($pendingExternalURL)
    }

    private var policyTaskKey: String {
        let base = "\(isVisible)-\(settings.effectiveSecurityProfile.rawValue)-\(settings.offlineSessionEnforced)"
            + "-\(supervisor.torSocket != nil)-\(settings.pearlTor)"
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        return "\(base)-\(BreakUIStore.shared.mode.rawValue)"
        #else
        return base
        #endif
    }

    @ViewBuilder private func noteLine(_ text: String, color: Color = .secondary, font: Font = .caption) -> some View {
        Text(verbatim: text).font(font).foregroundStyle(color).fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private func smallBtn(
        _ title: String, prominent: Bool = false, push: Bool = false, destructive: Bool = false,
        tint: Color? = nil, disabled: Bool = false, action: @escaping () -> Void
    ) -> some View {
        let base = Button(title, role: destructive ? .destructive : nil, action: action)
            .controlSize(.small).fixedSize().disabled(disabled)
        if prominent {
            base.buttonStyle(.cloakProminent).tint(tint)
        } else if push {
            base.buttonStyle(.cloakPush)
        } else {
            base
        }
    }

    @ViewBuilder private var bannersSection: some View {
        if let guide = activeActionGuide {
            Section {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: guide.title).font(.callout.weight(.semibold))
                            .foregroundStyle(guide.isBlockingError ? .red : .orange)
                            .fixedSize(horizontal: false, vertical: true)
                        noteLine(guide.detail)
                    }
                } trailing: {
                    actionGuideButtons(for: guide.kind)
                }
            }
        }
        if let q = store.quarantinedNotice { Section { noteLine(q, color: .orange) } }
        if let err = store.errorNotice { Section { noteLine(err, color: .red) } }
        else if let st = store.statusNotice { Section { noteLine(st) } }
    }

    private func runAsync(_ work: @escaping () async -> Void) { Task { await work() } }

    @ViewBuilder private func actionGuideButtons(for kind: PearlActionGuide.Kind) -> some View {
        TMFlowLayout(spacing: 6) {
            switch kind {
            case .offlineSession, .profileBlocked:
                smallBtn("Connections…") { AppDelegate.current?.showSettings(on: .general) }
            case .noAPIKey:
                smallBtn("Get Pearl Key…", prominent: true) { pendingExternalURL = PearlConstants.dashboardURL }
                smallBtn("Enter Key") { keyFieldFocused = true }
            case .authFailed:
                smallBtn("Replace Key", prominent: true) {
                    store.beginReplaceKey()
                    keyFieldFocused = true
                }
                smallBtn("Pearl Keys…") { pendingExternalURL = PearlConstants.dashboardURL }
            case .creditExhausted:
                smallBtn("Top Up Credits…", prominent: true, tint: .orange) { pendingExternalURL = PearlConstants.dashboardURL }
                smallBtn("Re-test /models") { runAsync { await store.testConnectionAndRefreshCatalog(settings: settings) } }
            case .residencyInvalid:
                smallBtn("Use Global", prominent: true) { runAsync { await store.handleResidencyDraftChange(.global, settings: settings) } }
            case .residencyUnapplied:
                smallBtn("Apply URL", prominent: true) { runAsync { await store.applyResidencyDraft(settings: settings) } }
                smallBtn("Cancel") { store.cancelResidencyDraft() }
            case .torStopped:
                smallBtn("Start Tor", prominent: true) { supervisor.send(.start) }
                smallBtn("Use Direct HTTPS") { runAsync { await store.setViaTor(false, settings: settings) } }
            case .catalogEmpty, .modelRemoved:
                smallBtn("Refresh Models", prominent: true) { runAsync { await store.testConnectionAndRefreshCatalog(settings: settings) } }
            case .modelUnselected: EmptyView()
            case .spendCapReached: smallBtn("Adjust Daily Cap") { dailyCapFocused = true }
            case .visionUnsupported:
                smallBtn("Vision Models", prominent: true) { store.capabilityFilter = .vision }
                smallBtn("Remove Image") { store.clearVisionAttachment() }
            case .doorPaused:
                smallBtn("Resume Incognito", prominent: true) {
                    settings.doorPaused = false
                    AppDelegate.current?.turnDoor()
                }
            }
        }
    }

    private func headerBtn(
        _ title: String, icon: String, prominent: Bool, disabled: Bool = false, id: String, action: @escaping () -> Void
    ) -> some View {
        let b = Button(action: action) { Label(title, systemImage: icon) }
            .controlSize(.small).fixedSize().disabled(disabled).accessibilityIdentifier(id)
        return Group { if prominent { b.buttonStyle(.cloakProminent) } else { b.buttonStyle(.cloakPush) } }
    }

    private var headerBar: some View {
        let tel = store.telemetrySummary
        let transport = activeProfile.viaTor ? "Tor · TLS 1.3" : "Direct HTTPS · TLS 1.3"
        let lat = tel.avgLatencyMs.map { "\(PearlFormatting.formatLatencyMs(Int($0))) avg" } ?? "No turns"
        let cache = tel.cacheHitPct.map { "\($0)% cache" } ?? "Prefix cache ready"
        let allVerified = tel.totalReceiptCount > 0 && tel.verifiedReceiptCount == tel.totalReceiptCount
        return VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(spacing: 10, verticalSpacing: 8) {
                TMFlowLayout(spacing: 6) {
                    Text("Pearl Inference Platform").font(.headline)
                    CalmStatusLabel(store.connectionState.badgeTitle, connectionTone, sep: true)
                    CalmStatusLabel(activeProfile.residency.shortBadge, activeProfile.residency == .enterpriseEu ? .ready : .off, sep: true)
                    if activeProfile.viaTor { CalmStatusLabel("Tor", activeTorRunning ? .ready : .attention, sep: true) }
                }
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    headerBtn(
                        "Open in Chat",
                        icon: "bubble.left.and.bubble.right.fill",
                        prominent: true,
                        disabled: !store.hasAPIKey || !activeAllowsCloud,
                        id: "cloak.pearl.openInChat"
                    ) {
                        AppDelegate.current?.openProviderChat(.pearl, model: activeProfile.selectedModelId)
                    }
                    headerBtn(
                        "Connected Apps",
                        icon: "app.connected.to.app.below.fill",
                        prominent: false,
                        id: "cloak.pearl.connectedApps"
                    ) {
                        AppDelegate.current?.showAgents()
                    }
                    headerBtn("Top Up Credits", icon: "arrow.up.right.square", prominent: false, id: "cloak.pearl.topUpButton") {
                        pendingExternalURL = PearlConstants.dashboardURL
                    }
                    headerBtn("Refresh Models", icon: "arrow.clockwise", prominent: false,
                              disabled: refreshDisabled, id: "cloak.pearl.refreshModels") {
                        runAsync { await store.testConnectionAndRefreshCatalog(settings: settings) }
                    }
                }
            }
            Text(verbatim: "\(activeProfile.storePrompts.honestyLabel) · Endpoint: \(activeProfile.resolvedEndpointDisplay)")
                .font(.caption).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle)
                .help(activeProfile.resolvedEndpointDisplay)
            TMFlowLayout(spacing: 6) {
                CalmStatusLabel(transport, activeProfile.viaTor ? .ready : .off)
                CalmStatusLabel("\(tel.verifiedReceiptCount)/\(tel.totalReceiptCount) verified", allVerified ? .ready : .off, sep: true)
                noteLine("· \(lat) · \(cache) · Local AI $0.00 · \(tel.totalPrivacyMasked.formatted()) masked",
                         font: .caption2.monospacedDigit())
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 16).padding(.vertical, 10)
        .background(.bar.opacity(0.65))
    }

    private var connectionTone: Tone {
        switch store.connectionState {
        case .connected: .ready
        case .probing: .working
        case .unconfigured: .off
        case .keySaved, .networkError: .attention
        case .creditExhausted, .authFailed, .residencyBlocked, .profileBlocked: .blocked
        }
    }

    private var refreshDisabled: Bool {
        !store.hasAPIKey || !activeAllowsCloud || (activeProfile.viaTor && !activeTorRunning) || hasUnappliedCustomResidency
    }

    @ViewBuilder private var connectionSection: some View {
        Section {
            if store.hasAPIKey && !store.replacingKey && store.keyDraft.isEmpty {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    HStack(spacing: 6) {
                        Text("Pearl API Key").lineLimit(1)
                        CalmStatusLabel("Keychain", .ready, truncatable: false, sep: true)
                    }
                } trailing: {
                    TMFlowLayout(spacing: 8) {
                        smallBtn("Test /models", disabled: store.savingKey || refreshDisabled) {
                            Task { await store.testConnectionAndRefreshCatalog(settings: settings) }
                        }
                        smallBtn("Replace", disabled: store.savingKey) {
                            store.beginReplaceKey()
                            keyFieldFocused = true
                        }
                        smallBtn("Remove", destructive: true, disabled: store.savingKey) {
                            Task { await store.removeAPIKey(settings: settings) }
                        }
                    }
                }
            } else {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    Text("Pearl API Key").lineLimit(1)
                } trailing: {
                    HStack(spacing: 8) {
                        SecureField("Paste sk-prl-infapi-… key", text: $store.keyDraft, prompt: Text("sk-prl-infapi-…"))
                            .labelsHidden().textFieldStyle(.roundedBorder).focused($keyFieldFocused)
                            .onSubmit { Task { await store.saveAPIKey(settings: settings) } }
                            .disabled(store.savingKey).frame(maxWidth: 240)
                        smallBtn(
                            "Save Key", prominent: true,
                            disabled: store.savingKey || store.keyDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        ) { Task { await store.saveAPIKey(settings: settings) } }
                        if store.replacingKey { smallBtn("Cancel") { store.cancelReplaceKey() } }
                    }
                }
            }
            Picker("Residency Endpoint", selection: Binding(
                get: { store.residencyDraft }, set: { next in Task { await store.handleResidencyDraftChange(next, settings: settings) } }
            )) { ForEach(PearlResidency.allCases) { Text($0.title).tag($0) } }
            if store.residencyDraft == .enterpriseCustom {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    Text("Enterprise HTTPS Base URL")
                } trailing: {
                    HStack(spacing: 6) {
                        TextField("", text: $store.customBaseURLDraft, prompt: Text("https://inference.example.com/v1"))
                            .labelsHidden().textFieldStyle(.roundedBorder).frame(maxWidth: 260)
                            .environment(\.layoutDirection, .leftToRight)
                        smallBtn("Apply") { Task { await store.applyResidencyDraft(settings: settings) } }
                        if hasUnappliedCustomResidency { smallBtn("Cancel") { store.cancelResidencyDraft() } }
                    }
                }
                if let err = PearlFormatting.validateCustomHTTPSURL(store.customBaseURLDraft) {
                    noteLine(err, color: .orange)
                } else if hasUnappliedCustomResidency {
                    noteLine("Click Apply to activate this custom HTTPS endpoint (prior stays active until saved).")
                }
            }
            Picker("Store Prompts Declaration", selection: Binding(
                get: { store.profile.storePrompts }, set: { next in Task { await store.setStorePrompts(next, settings: settings) } }
            )) { ForEach(PearlStorePromptsPosture.allCases) { Text($0.pickerTitle).tag($0) } }
            Toggle("Route Pearl requests through Tor (blocks requests if Tor is stopped)", isOn: Binding(
                get: { store.profile.viaTor }, set: { next in Task { await store.setViaTor(next, settings: settings) } }
            ))
        } header: {
            Text("Connection, Residency & Data Posture")
        } footer: {
            Text("Pearl bills prepaid USD credits (no crypto/PRL wallet). Verify Store prompts directly at platform.pearlresearch.ai.")
        }
    }

    @ViewBuilder private var dynamicCatalogSection: some View {
        let allModels = activeCatalog?.models ?? []
        let matched = filteredModels
        let emptyFilterMsg: String = if clean(store.searchQuery) != nil, store.capabilityFilter != nil {
            "No models match the active filters."
        } else if let cap = store.capabilityFilter {
            "No models advertise \(cap.badgeLabel)."
        } else {
            "No models match \"\(clean(store.searchQuery) ?? "")\"."
        }
        Section {
            AdaptiveSegmentedPicker(title: "Capability", selection: $store.capabilityFilter, fixedSegmented: false) {
                Text("All").tag(PearlCapability?.none)
                ForEach(PearlCapability.allCases) { Text($0.badgeLabel).tag(PearlCapability?.some($0)) }
            }.controlSize(.small)
            filterableList(
                total: allModels.count, matchedCount: matched.count, query: $store.searchQuery,
                searchLabel: "Search live models", prompt: "Filter dynamic /models catalog…", alwaysShowSearch: true,
                emptyText: "No models cached yet. Save a Pearl API key and click Refresh Models to load GET /models.",
                noMatchText: emptyFilterMsg, clearLabel: "Clear filters",
                onClear: {
                    store.searchQuery = ""
                    store.capabilityFilter = nil
                }
            ) { ForEach(matched) { modelRow($0) } }
        } header: {
            Text("Dynamic Model Catalog (GET /models)")
        } footer: {
            if let snap = activeCatalog {
                let parts = [
                    clean(snap.endpointOrigin).map { "Origin: \($0)" },
                    "Updated \(PearlFormatting.formatRelativeTimestamp(snap.fetchedAt))",
                    "Explicit selection only.",
                ].compactMap { $0 }.joined(separator: " · ")
                Text(verbatim: parts).monospacedDigit()
            }
        }
    }

    private func modelRow(_ model: PearlModelRecordDTO) -> some View {
        let isSelected = activeProfile.selectedModelId == model.id
        let modelID = clean(model.id) ?? "Unnamed model"
        let priceText = PearlFormatting.formatPricingPair(input: model.inputUsdPerMtok, output: model.outputUsdPerMtok)
        let freshness = CloudModelFreshnessStore.shared.badge(provider: "pearl", modelID: model.id)
        let matches = CloudModelServingPlanner.findPrivateMatches(
            for: model.id, excludingProviderID: "pearl", candidates: CloudPickerProvider.privateRoutePoolForCurrentApp()
        )
        let privacy = CloudModelServingPlanner.privacyBadge(for: CloudModelServingPlanner.Context(
            providerID: "pearl", providerTitle: "Pearl", modelID: model.id, modelName: modelID,
            priceSummary: priceText == "Pricing unknown" ? nil : priceText, torEnabled: settings.pearlTor, privateMatches: matches
        ))
        return cardBox(highlighted: isSelected) {
            HStack(spacing: 8) {
                HStack(spacing: 5) {
                    Text(verbatim: modelID).font(.callout.monospaced().weight(isSelected ? .semibold : .regular))
                        .lineLimit(1).truncationMode(.middle).frame(minWidth: 0, alignment: .leading)
                        .environment(\.layoutDirection, .leftToRight).help(modelID)
                    if let freshness {
                        Text("· New").font(.caption2.weight(.semibold)).foregroundStyle(Color.accentColor)
                            .fixedSize().help(freshness.tooltip).accessibilityLabel("New model. \(freshness.tooltip)")
                    }
                    if let privacy {
                        CalmStatusLabel(privacy.label, privacy.isCurrentlyPrivate ? .ready : .off,
                                        symbol: privacy.symbol, truncatable: false, sep: true)
                    }
                }
                Spacer(minLength: 8)
                if isSelected, store.hasAPIKey, activeAllowsCloud {
                    smallBtn("Chat", prominent: true) {
                        AppDelegate.current?.openProviderChat(.pearl, model: model.id)
                    }
                }
                smallBtn(isSelected ? "Selected" : "Select", prominent: false, push: !isSelected, disabled: isSelected) {
                    runAsync { await store.selectModel(model.id, settings: settings) }
                }
            }
            let specs = [
                PearlFormatting.formatContextWindow(model.contextWindow),
                PearlFormatting.formatMaxOutputTokens(model.maxOutputTokens), clean(model.quantization),
            ].compactMap { $0 } + model.capabilities.map(\.badgeLabel)
            TMFlowLayout(spacing: 6) {
                noteLine(priceText, color: priceText == "Pricing unknown" ? .orange : .secondary, font: .caption2.monospacedDigit())
                if !specs.isEmpty { noteLine("· \(specs.joined(separator: " · "))", font: .caption2.monospacedDigit()) }
            }
        }
    }

    @ViewBuilder private var playgroundAndValidationSection: some View {
        let selectedModel = activeCatalog?.models.first { $0.id == activeProfile.selectedModelId }
        let hasVision = !store.visionDataURIDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let visionUnsupported = hasVision && selectedModel.map { !$0.supportsVision } == true
        Section("Inference, Streaming, Privacy Preview & Structured JSON") {
            Picker("Output Mode", selection: $store.outputMode) {
                ForEach(PearlOutputMode.allCases) { Text($0.title).tag($0) }
            }.accessibilityIdentifier("cloak.pearl.outputMode")
            TextField("Optional system prompt (stable prefix)", text: $store.systemPromptDraft)
                .textFieldStyle(.roundedBorder).accessibilityLabel("System prompt")
            codeEditor($store.promptDraft, minHeight: 68, monospaced: false)
                .accessibilityLabel("Pearl prompt").accessibilityIdentifier("cloak.pearl.promptEditor")
            visionAttachmentBar(selectedModel: selectedModel, hasVision: hasVision, visionUnsupported: visionUnsupported)
            if let model = selectedModel, model.supportsReasoning || model.supportsTopK || model.supportsMinP {
                capabilityControlsRow(for: model)
            }
            if store.outputMode == .validatedJson {
                Toggle("Auto-repair invalid JSON (max 1 bounded turn within spend cap)", isOn: $store.autoRepairValidatedJSON)
                    .font(.caption).accessibilityIdentifier("cloak.pearl.autoRepairToggle")
                noteLine("JSON Schema (enforced locally by Cloak; upstream receives json_object mode)", font: .caption2)
                codeEditor($store.jsonSchemaDraft, minHeight: 54).accessibilityLabel("JSON Schema")
            }
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                TMFlowLayout(spacing: 8) {
                    smallBtn("Preview Redaction & Cost ($0)", push: true, disabled: store.previewingEgress) {
                        Task { await store.previewEgress(settings: settings) }
                    }.accessibilityIdentifier("cloak.pearl.previewEgressButton")
                    smallBtn(
                        "Send via Pearl", prominent: true,
                        disabled: store.streamState.isInFlight || refreshDisabled || selectedModel == nil
                            || visionUnsupported || store.promptDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    ) { Task { await store.sendPrompt(settings: settings) } }
                        .keyboardShortcut(.return, modifiers: .command)
                        .accessibilityLabel("Send prompt via Pearl").accessibilityIdentifier("cloak.pearl.sendButton")
                    if store.streamState.isInFlight {
                        smallBtn("Stop", destructive: true) { store.stopActiveRequest() }
                            .keyboardShortcut(.escape, modifiers: [])
                            .accessibilityLabel("Stop active Pearl stream").accessibilityIdentifier("cloak.pearl.stopButton")
                    }
                }
            } trailing: {
                if let modelID = clean(activeProfile.selectedModelId) {
                    let missing = activeCatalog != nil && selectedModel == nil
                    Text(verbatim: missing ? "\(modelID) (unavailable)" : modelID)
                        .font(.caption.monospaced()).foregroundStyle(missing ? .orange : .secondary)
                        .lineLimit(1).truncationMode(.middle).environment(\.layoutDirection, .leftToRight).help(modelID)
                } else {
                    Text("No model selected").font(.caption).foregroundStyle(.orange)
                }
            }
            if let prev = store.lastEgressPreview { egressPreviewCard(prev) }
            streamResultView
            if let repair = store.repairNotice { noteLine(repair) }
            Divider()
            Text("Local JSON Schema Validator (Validated by Cloak)").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            codeEditor($store.jsonCandidateDraft).accessibilityLabel("JSON candidate")
            if store.outputMode != .validatedJson { codeEditor($store.jsonSchemaDraft).accessibilityLabel("JSON Schema") }
            TMFlowLayout(spacing: 8) {
                smallBtn("Validate JSON Locally", push: true) { Task { await store.validateLocalJSON() } }
                    .accessibilityIdentifier("cloak.pearl.validateJsonButton")
                if let val = store.lastValidation {
                    let lbl = val.valid
                        ? "Valid · Validated by \(val.validatedBy)"
                        : "Invalid (\(val.errors.count.formatted())) · Validated by \(val.validatedBy)"
                    CalmStatusLabel(lbl, val.valid ? .ready : .blocked)
                }
            }
            if let val = store.lastValidation, !val.errors.isEmpty {
                ForEach(Array(val.errors.prefix(5).enumerated()), id: \.offset) { _, err in
                    Text(verbatim: "\(err.path): \(err.message)").font(.caption2.monospaced()).foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true).environment(\.layoutDirection, .leftToRight)
                }
                if val.errors.count > 5 { noteLine("+ \((val.errors.count - 5).formatted()) more", font: .caption2.monospacedDigit()) }
            }
        }
    }

    private func egressPreviewCard(_ prev: PearlEgressPreviewDTO) -> some View {
        let est = PearlFormatting.formatMicroUSD(prev.estimatedMicroUsd)
        let cache = prev.estimatedCachedSavingsPct.map { " · \($0)% cache" } ?? ""
        return cardBox(highlighted: !prev.allowed) {
            AdaptiveSplitRow(spacing: 6, verticalSpacing: 4) {
                CalmStatusLabel(
                    prev.allowed ? "Ready · \(prev.maskedPiiCount) PII masked" : "Blocked: \(prev.blockedSecrets.joined(separator: ", "))",
                    prev.allowed ? .ready : .blocked
                )
            } trailing: {
                noteLine(
                    "\(prev.residencyHost) · \(prev.transportLabel) · Est. \(est) (Local AI $0.00)\(cache)",
                    font: .caption2.monospacedDigit()
                )
            }
            ScrollView(.vertical) {
                Text(verbatim: prev.previewPrompt).font(.caption2.monospaced())
                    .frame(maxWidth: .infinity, alignment: .leading).environment(\.layoutDirection, .leftToRight)
            }
            .frame(maxHeight: 72).padding(6)
            .background(Color(nsColor: .textBackgroundColor).opacity(0.6), in: RoundedRectangle(cornerRadius: 6))
        }
    }

    @ViewBuilder
    private func visionAttachmentBar(selectedModel: PearlModelRecordDTO?, hasVision: Bool, visionUnsupported: Bool) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                Label("Vision Image (Inline Base64 Only)", systemImage: "photo").font(.caption.weight(.medium))
            } trailing: {
                TMFlowLayout(spacing: 6) {
                    smallBtn("Choose Image…", push: true) { store.pickVisionImage() }
                        .accessibilityIdentifier("cloak.pearl.chooseImageButton")
                    smallBtn("Paste Image", push: true) { store.pasteVisionImage() }
                        .accessibilityIdentifier("cloak.pearl.pasteImageButton")
                    smallBtn(showRawVisionURI ? "Hide URI" : "Data URI") { showRawVisionURI.toggle() }
                    if hasVision {
                        smallBtn("Remove", destructive: true) { store.clearVisionAttachment() }
                            .accessibilityIdentifier("cloak.pearl.removeImageButton")
                    }
                }
            }
            if hasVision {
                let attachName = clean(store.visionAttachmentName) ?? "Inline data URI image"
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    HStack(spacing: 10) {
                        if let preview = store.visionPreviewImage {
                            Image(nsImage: preview).resizable().scaledToFill().frame(width: 44, height: 44)
                                .clipShape(RoundedRectangle(cornerRadius: 6)).accessibilityHidden(true)
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: attachName).font(.caption.weight(.medium)).lineLimit(1).truncationMode(.middle)
                                .frame(minWidth: 0, alignment: .leading).help(attachName)
                            let meta = [
                                store.visionDimensions,
                                store.visionByteCount.map { ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file) },
                            ].compactMap { $0 }.joined(separator: " · ")
                            if !meta.isEmpty { noteLine(meta, font: .caption2.monospacedDigit()) }
                        }.frame(minWidth: 0, alignment: .leading)
                    }
                } trailing: {
                    if let selectedModel {
                        CalmStatusLabel(selectedModel.supportsVision ? "Vision ready" : "Model lacks Vision",
                                        selectedModel.supportsVision ? .ready : .blocked)
                    }
                }
            } else {
                noteLine("Drop an image, choose from Finder, or paste. Inline base64 only (remote URLs blocked).", font: .caption2)
            }
            if showRawVisionURI {
                TextField("data:image/png;base64,…", text: $store.visionDataURIDraft)
                    .textFieldStyle(.roundedBorder).font(.caption.monospaced())
                    .environment(\.layoutDirection, .leftToRight).accessibilityLabel("Inline vision data URI")
            }
            if let visionErr = PearlFormatting.validateInlineVisionDataURI(store.visionDataURIDraft) {
                noteLine(visionErr, color: .red)
            } else if visionUnsupported, let selectedModel {
                noteLine("Selected model '\(selectedModel.id)' does not advertise Vision — remove image or switch models.", color: .orange)
            }
        }
        .padding(8)
        .background(isDropTargeted ? Color.accentColor.opacity(0.12) : Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(
            isDropTargeted ? Color.accentColor : Color.primary.opacity(0.10),
            style: StrokeStyle(lineWidth: isDropTargeted ? 1.5 : 0.75, dash: isDropTargeted ? [4] : [])
        ))
        .dropDestination(for: URL.self) { urls, _ in
            guard let first = urls.first(where: { LocalAttachment.imageExtensions.contains($0.pathExtension.lowercased()) }) else {
                store.errorNotice = "Dropped file is not a supported image format."
                return false
            }
            store.attachVisionImage(from: first)
            return true
        } isTargeted: { isDropTargeted = $0 }
    }

    private func samplingParamField(_ label: String, text: Binding<String>, a11y: String) -> some View {
        HStack(spacing: 6) {
            Text(label).font(.caption.monospaced()).foregroundStyle(.secondary)
            TextField("auto", text: text).textFieldStyle(.roundedBorder).controlSize(.small)
                .font(.caption.monospacedDigit()).frame(minWidth: 68 * scale, maxWidth: 104 * scale).accessibilityLabel(a11y)
        }
    }

    @ViewBuilder
    private func capabilityControlsRow(for model: PearlModelRecordDTO) -> some View {
        TMFlowLayout(spacing: 10) {
            if model.supportsReasoning {
                HStack(spacing: 6) {
                    Text("Reasoning").font(.caption).foregroundStyle(.secondary)
                    Picker("Reasoning effort", selection: $store.samplingControls.reasoningEffort) {
                        ForEach(PearlReasoningEffort.allCases) { Text($0.title).tag($0) }
                    }.labelsHidden().controlSize(.small).accessibilityLabel("Reasoning effort")
                }
            }
            if model.supportsTopK { samplingParamField("top_k", text: $store.topKDraft, a11y: "Top K sampling parameter") }
            if model.supportsMinP { samplingParamField("min_p", text: $store.minPDraft, a11y: "Min P sampling parameter") }
        }
    }

    @ViewBuilder private var streamResultView: some View {
        switch store.streamState {
        case .idle: EmptyView()
        case .preparing: ProgressView("Sending through Cloak Privacy Shield…").controlSize(.small)
        case .streaming(let c, let r, _): resultBox(badge: ("Streaming", .working), content: c, reasoning: r, note: nil)
        case .completed(let c, let r, let pt, let ct, let cached):
            let note = [
                pt.map { "\($0.formatted()) in" }, ct.map { "\($0.formatted()) out" },
                cached.flatMap { $0 > 0 ? "\($0.formatted()) cached" : nil },
            ].compactMap { $0 }.joined(separator: " · ")
            resultBox(badge: ("Completed", .ready), content: c, reasoning: r, note: note.isEmpty ? nil : note)
        case .partialStream(let c, let r, let reason): resultBox(badge: ("Partial stream", .attention), content: c, reasoning: r, note: reason)
        case .clientStopped(let c, let r):
            resultBox(badge: ("Client stream stopped", .off), content: c, reasoning: r, note: "Upstream may still settle tokens.")
        case .failed(let code, let message, let preCharge):
            VStack(alignment: .leading, spacing: 4) {
                CalmStatusLabel(preCharge ? "Stopped pre-charge (\(code))" : "Failed (\(code))", .blocked)
                noteLine(message, color: .red)
            }
        }
    }

    private func resultBox(badge: (String, Tone), content: String, reasoning: String, note: String?) -> some View {
        cardBox {
            TMFlowLayout(spacing: 6) {
                CalmStatusLabel(badge.0, badge.1)
                if let note { noteLine("· \(note)", font: .caption2.monospacedDigit()) }
            }
            if !reasoning.isEmpty {
                DisclosureGroup("Reasoning trace (excluded from multi-turn history)", isExpanded: $showReasoning) {
                    ScrollView(.vertical) {
                        Text(verbatim: reasoning).font(.caption.monospaced()).foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true).padding(.top, 4)
                    }.frame(maxHeight: 200)
                }.font(.caption)
            }
            if !content.isEmpty { Text(verbatim: content).font(.callout).fixedSize(horizontal: false, vertical: true) }
        }
    }

    @ViewBuilder private var toolApprovalQueueSection: some View {
        let toolField = TextField("Tool name", text: $store.toolNameDraft)
            .textFieldStyle(.roundedBorder).environment(\.layoutDirection, .leftToRight)
        let argsField = TextField("JSON arguments", text: $store.toolArgsDraft)
            .textFieldStyle(.roundedBorder).font(.caption.monospaced()).environment(\.layoutDirection, .leftToRight)
        let checkBtn = smallBtn("Check Gate", push: true) { Task { await store.evaluateToolCall() } }
        let matched = filteredApprovals
        Section("Safe Tool-Call Gate & Approval Queue") {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    toolField.frame(maxWidth: 180)
                    argsField.frame(minWidth: 140)
                    checkBtn
                }
                VStack(alignment: .leading, spacing: 6) {
                    toolField
                    argsField
                    checkBtn
                }
            }
            filterableList(
                total: store.toolApprovals.count, matchedCount: matched.count, query: $approvalQuery,
                searchLabel: "Filter tool approvals", prompt: "Filter queued approvals…",
                emptyText: "Read-only auto-allows; mutating/high-risk require Touch ID; secret-bearing arguments block.",
                noMatchText: "No tool approvals match \"\(clean(approvalQuery) ?? "")\".", clearLabel: "Clear filter",
                maxHeight: 360, spacing: 8, onClear: { approvalQuery = "" }
            ) { ForEach(matched) { approvalRow($0) } }
        }
    }

    private func approvalRow(_ item: PearlToolApprovalItem) -> some View {
        let tName = clean(item.toolName) ?? "Unnamed tool"
        let riskTone: Tone = item.riskTier == .secretBearing ? .blocked : (item.riskTier == .readOnly ? .ready : .attention)
        return cardBox {
            AdaptiveSplitRow(spacing: 6, verticalSpacing: 4) {
                Text(verbatim: tName).font(.callout.monospaced().weight(.semibold))
                    .lineLimit(1).truncationMode(.middle).frame(minWidth: 0, alignment: .leading)
                    .environment(\.layoutDirection, .leftToRight).help(tName)
            } trailing: {
                TMFlowLayout(spacing: 6) {
                    CalmStatusLabel(item.riskTier.label, riskTone)
                    approvalStatusPill(item.status, sep: true)
                }
            }
            noteLine(item.reason)
            ScrollView(.vertical) {
                Text(verbatim: item.canonicalArgsJSON).font(.caption2.monospaced())
                    .frame(maxWidth: .infinity, alignment: .leading).environment(\.layoutDirection, .leftToRight)
            }
            .frame(maxHeight: 96).padding(6)
            .background(Color(nsColor: .textBackgroundColor).opacity(0.6), in: RoundedRectangle(cornerRadius: 6))
            if item.status == .pendingApproval {
                let lbl = store.approvingToolID == item.id ? "Authenticating…" : "Approve (Touch ID)"
                TMFlowLayout(spacing: 8) {
                    smallBtn(lbl, prominent: true, disabled: store.approvingToolID != nil) {
                        Task { await store.approveToolCall(item.id) }
                    }
                    smallBtn("Deny", destructive: true) { store.denyToolCall(item.id) }
                }
            }
        }
    }

    private func approvalStatusPill(_ status: PearlToolApprovalItem.Status, sep: Bool = false) -> CalmStatusLabel {
        switch status {
        case .pendingApproval: CalmStatusLabel("Needs Approval", .attention, sep: sep)
        case .approved: CalmStatusLabel("Approved", .ready, sep: sep)
        case .denied: CalmStatusLabel("Denied", .off, sep: sep)
        case .blocked: CalmStatusLabel("Blocked", .blocked, sep: sep)
        }
    }

    @ViewBuilder private var codingAgentWiringSection: some View {
        let doorAddr = AppDelegate.current?.door.address ?? "http://127.0.0.1:8742/v1"
        Section {
            ForEach(PearlStore.supportedCodingAgents, id: \.id) { card in
                let isWired = store.wiredAgents.contains(card.id)
                let busy = store.wiringBusyID == card.id
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    VStack(alignment: .leading, spacing: 2) {
                        TMFlowLayout(spacing: 6) {
                            Text(card.name).font(.callout.weight(.medium))
                            if store.detectedAgents.contains(card.id) { CalmStatusLabel("Installed", .off, sep: true) }
                            if isWired { CalmStatusLabel("Wired", .ready, sep: true) }
                        }
                        noteLine(card.summary)
                    }
                } trailing: {
                    smallBtn(
                        isWired ? "Disconnect" : (busy ? "Wiring…" : "Connect via Cloak"),
                        prominent: !isWired, push: isWired, destructive: isWired, disabled: busy
                    ) { Task { await store.toggleCodingAgent(id: card.id, name: card.name) } }
                }
            }
        } header: {
            Text("1-Click Coding Agent Localhost Wiring (8 Flagship Agents)")
        } footer: {
            Text(verbatim: "Agents route strictly to \(doorAddr) with isolated cloak-… passes. Your Pearl API key stays in Keychain.")
        }
    }

    @ViewBuilder private var spendAndReceiptsSection: some View {
        let spent = store.spentTodayMicroUSD
        let cap = activeProfile.dailySpendCapMicroUsd
        let progress = PearlFormatting.clampedSpendProgress(spentMicroUSD: spent, capMicroUSD: cap)
        let matched = filteredReceipts
        Section("Spend Guardrails & Verified Audit Receipts") {
            VStack(alignment: .leading, spacing: 6) {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                    Text("Estimated Today / Session").font(.callout.weight(.medium))
                } trailing: {
                    let inF = store.inFlightReservedMicroUSD > 0
                        ? " (incl. \(PearlFormatting.formatMicroUSD(store.inFlightReservedMicroUSD)) in-flight)" : ""
                    let sCap = activeProfile.effectiveSessionCapMicroUsd
                    let sPart = " · Session \(PearlFormatting.formatMicroUSD(store.sessionSpentMicroUSD))"
                        + (sCap > 0 ? " / \(PearlFormatting.formatMicroUSD(sCap))" : "")
                    let lbl = (cap == 0
                        ? "\(PearlFormatting.formatMicroUSD(spent)) spent today\(inF) · No local cap"
                        : "\(PearlFormatting.formatMicroUSD(spent)) / \(PearlFormatting.formatMicroUSD(cap))\(inF)") + sPart
                    Text(verbatim: lbl).font(.callout.monospacedDigit()).fixedSize(horizontal: false, vertical: true)
                }
                if cap > 0 { ProgressView(value: progress).tint(progress >= 0.8 ? .orange : .accentColor) }
                noteLine("Local caps are advisory; Pearl enforces prepaid USD credits authoritatively (HTTP 402).", font: .caption2)
            }
            spendLimitRows
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                TMFlowLayout(spacing: 8) {
                    Button { store.exportReceiptsJSON() } label: { Label("Export Redacted JSON…", systemImage: "square.and.arrow.up") }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        .disabled(store.receipts.isEmpty).accessibilityIdentifier("cloak.pearl.exportReceiptsButton")
                    smallBtn("Clear Receipts", destructive: true, disabled: store.receipts.isEmpty) {
                        Task { await store.clearReceipts() }
                    }.accessibilityIdentifier("cloak.pearl.clearReceiptsButton")
                }
            } trailing: {
                Text(verbatim: PearlFormatting.formatCount(store.receipts.count, singular: "receipt", plural: "receipts"))
                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
            }
            filterableList(
                total: store.receipts.count, matchedCount: matched.count, query: $receiptQuery,
                searchLabel: "Filter receipts", prompt: "Filter receipts by model, host, or status…",
                emptyText: "No Pearl receipts recorded yet.", noMatchText: "No receipts match \"\(clean(receiptQuery) ?? "")\".",
                clearLabel: "Clear filter", onClear: { receiptQuery = "" }
            ) { ForEach(matched) { receiptRow($0) } }
        }
    }

    private func receiptRow(_ r: PearlUsageReceiptDTO) -> some View {
        let rModel = clean(r.modelId) ?? "Unknown model"
        let isClean = r.status == "completed" && !r.partialStream && !r.clientStopped
        let verified = r.residencyVerified(customBaseURL: activeProfile.customBaseUrl)
        return cardBox {
            HStack(spacing: 8) {
                Text(verbatim: rModel).font(.caption.monospaced().weight(.medium))
                    .lineLimit(1).truncationMode(.middle).frame(minWidth: 0, alignment: .leading)
                    .environment(\.layoutDirection, .leftToRight).help(rModel)
                Spacer(minLength: 6)
                Text(verbatim: PearlFormatting.formatMicroUSD(r.estimatedMicroUsd))
                    .font(.caption.monospacedDigit()).fixedSize(horizontal: true, vertical: false)
            }
            TMFlowLayout(spacing: 6) {
                CalmStatusLabel(receiptStatusLabel(r), isClean ? .ready : .attention)
                CalmStatusLabel("\(verified ? "Verified" : "Host mismatch") · \(r.transportLabel)", verified ? .ready : .blocked, sep: true)
                if let host = clean(r.endpointHost) {
                    Text(verbatim: "· \(host)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle).environment(\.layoutDirection, .leftToRight).help(host)
                }
                if let ms = r.latencyMs, ms > 0 {
                    noteLine("· \(PearlFormatting.formatLatencyMs(Int(ms)))", font: .caption2.monospacedDigit())
                }
                if r.maskedCount > 0 { noteLine("· \(r.maskedCount) masked", font: .caption2.monospacedDigit()) }
                Text(verbatim: "· \(PearlFormatting.formatRelativeTimestamp(r.timestamp))")
                    .font(.caption2.monospacedDigit()).foregroundStyle(.tertiary)
            }
            noteLine(r.redactedSummary, font: .caption2)
        }
    }

    private func receiptStatusLabel(_ r: PearlUsageReceiptDTO) -> String {
        if r.clientStopped || r.status == "client_stopped" { return "Client stopped" }
        if r.partialStream || r.status == "partial_stream" { return "Partial stream" }
        return clean(r.status)?.replacingOccurrences(of: "_", with: " ").capitalized ?? "Unknown"
    }

    private func capRow(_ label: String, prompt: String, value: Binding<String>, a11y: String, id: String) -> some View {
        let dirty = Binding(get: { value.wrappedValue }, set: {
            store.limitsDirty = true
            value.wrappedValue = $0
        })
        return LabeledContent(label) {
            TextField("", text: dirty, prompt: Text(prompt))
                .labelsHidden().textFieldStyle(.roundedBorder).controlSize(.small)
                .font(.caption.monospacedDigit()).multilineTextAlignment(.trailing)
                .frame(width: 96 * scale).accessibilityLabel(a11y).accessibilityIdentifier(id)
        }
    }

    @ViewBuilder private var spendLimitRows: some View {
        capRow("Daily Cap (USD)", prompt: "25.00", value: $store.dailyCapDraft,
               a11y: "Daily spend cap in USD", id: "cloak.pearl.dailyCapField").focused($dailyCapFocused)
        capRow("Session Cap (USD)", prompt: "0.00", value: $store.sessionCapDraft,
               a11y: "Session spend cap in USD", id: "cloak.pearl.sessionCapField")
        capRow("Per-Request Cap (USD)", prompt: "2.00", value: $store.perReqCapDraft,
               a11y: "Per-request spend cap in USD", id: "cloak.pearl.perReqCapField")
        let conc = Binding(get: { max(1, min(16, store.concurrencyDraft)) }, set: {
            store.limitsDirty = true
            store.concurrencyDraft = max(1, min(16, $0))
        })
        Stepper(value: conc, in: 1...16) { Text("Max Concurrency: \(conc.wrappedValue)").monospacedDigit() }
            .accessibilityIdentifier("cloak.pearl.concurrencyStepper")
        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
            noteLine("Enter 0 to disable a local spend cap.")
        } trailing: {
            TMFlowLayout(spacing: 8) {
                smallBtn("Reset Session", disabled: store.sessionSpentMicroUSD == 0) { runAsync { await store.resetSessionSpend() } }
                    .accessibilityIdentifier("cloak.pearl.resetSessionButton")
                smallBtn("Save Limits", push: true) { runAsync { await store.saveSpendAndConcurrencyPolicy(settings: settings) } }
                    .accessibilityIdentifier("cloak.pearl.saveLimitsButton")
            }
        }
    }

    @ViewBuilder
    private func filterableList<Content: View>(
        total: Int, matchedCount: Int, query: Binding<String>, searchLabel: String, prompt: String,
        alwaysShowSearch: Bool = false, emptyText: String, noMatchText: String, clearLabel: String,
        maxHeight: CGFloat = 340, spacing: CGFloat = 6, onClear: @escaping () -> Void, @ViewBuilder content: () -> Content
    ) -> some View {
        if total == 0 {
            noteLine(emptyText)
        } else {
            if alwaysShowSearch || total > 5 {
                let cnt = matchedCount == total ? "\(total.formatted())" : "\(matchedCount.formatted()) of \(total.formatted())"
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    TextField(searchLabel, text: query, prompt: Text(prompt)).labelsHidden().textFieldStyle(.roundedBorder)
                } trailing: {
                    Text(verbatim: cnt).font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize()
                }
            }
            if matchedCount == 0 {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    noteLine(noMatchText)
                } trailing: {
                    smallBtn(clearLabel, action: onClear)
                }
            } else {
                virtualizedList(count: matchedCount, maxHeight: maxHeight, spacing: spacing, content: content)
            }
        }
    }

    @ViewBuilder
    private func virtualizedList<Content: View>(
        count: Int, maxHeight: CGFloat = 340, spacing: CGFloat = 6, @ViewBuilder content: () -> Content
    ) -> some View {
        if count > 5 {
            ScrollView(.vertical) {
                LazyVStack(alignment: .leading, spacing: spacing) { content() }.padding(.trailing, 4)
            }.frame(maxHeight: maxHeight * scale)
        } else {
            LazyVStack(alignment: .leading, spacing: spacing) { content() }
        }
    }

    private func codeEditor(_ text: Binding<String>, minHeight: CGFloat = 54, maxHeight: CGFloat = 160, monospaced: Bool = true) -> some View {
        TextEditor(text: text)
            .font(monospaced ? .caption.monospaced() : .callout).scrollContentBackground(.hidden).autocorrectionDisabled()
            .frame(minHeight: minHeight * scale, maxHeight: maxHeight * scale).padding(4).cloakTextWell(cornerRadius: 6)
            .environment(\.layoutDirection, monospaced ? .leftToRight : layoutDirection)
    }

    private func cardBox<Content: View>(highlighted: Bool = false, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 5, content: content)
            .padding(8).frame(maxWidth: .infinity, alignment: .leading)
            .background(highlighted ? Color.accentColor.opacity(0.08) : Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
    }
}

private struct PearlExternalURL: Identifiable {
    let url: URL
    var id: String { url.absoluteString }
}
