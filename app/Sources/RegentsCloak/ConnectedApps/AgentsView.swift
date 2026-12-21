import CloakChat
import CloakDoor
import CloakFFI
import CloakSupervisor
import SwiftUI

/// Connected Apps: per-app destinations, spending limits, scoped pause, and inspectable request history.
struct AgentsView: View {
    let door: Door; let supervisor: Supervisor; @Bindable var settings: AppSettings; let download: ModelDownload
    let openDoor, showDetails, showDoorSettings, showFunds: () -> Void
    @Binding var pendingInspectRequestID: UUID?
    var selection: MainWindowSelection? = nil
    var inChat = false
    @State private var connectionRoute: Door.MacRoute = AppSettings.standard.boundlessRail.route
    @State private var tempoAllowance: AgentAppPolicy.TempoAllowance?
    @State private var tempoBudgetValid = true
    @State private var tempoModel: String?
    @State private var chosenTools: Set<String> = []
    @State private var batch: Task<Void, Never>?

    private var newAppPolicy: AgentAppPolicy {
        var policy = AgentAppPolicy.default
        if inChat {
            policy.route = connectionRoute
            if connectionRoute == .tempo {
                policy.tempoAllowance = tempoAllowance
                policy.modelOverride = tempoModel
            }
        }
        return policy
    }

    enum ActiveSheet: Identifiable {
        case addApp, firewallTest, subagentDelegation
        case configureApp(UUID), inspectReceipt(SentCloudReceipt), requestTexts(AgentRequest.ID)
        var id: String {
            switch self {
            case .addApp: "add-app"
            case .firewallTest: "firewall-test"
            case .subagentDelegation: "subagent-delegation"
            case .configureApp(let id): "configure-\(id.uuidString)"
            case .inspectReceipt(let r): "receipt-\(r.id.uuidString)"
            case .requestTexts(let id): "request-\(id.uuidString)"
            }
        }
    }

    @State var activeSheet: ActiveSheet?; @State private var removing: AgentApp?
    @State var checkingConnection = false; @State var connectionCheck: Door.ConnectionCheck?
    @State var showAdvancedDetails = false
    @State private var showDefaultRouteOptions = false
    @State var showMoreSpendLimits = false
    @State var showCustomFirewallRules = false
    @State var showNeuralPIIFailurePolicy = false
    @State private var showOtherAgents = false
    @State private var reloadingDoor = false
    @State private var detectedTools: [DetectedCodingTool] = []
    private struct WiredTool: Sendable { let registeredID: UUID? }
    @State private var wiredTools: [String: WiredTool] = [:]; @State private var wiredContextMCP: Set<String> = []
    @State private var wiringMCPToolIDs: Set<String> = []; @State private var lastMCPOutcome: AgentAutoWirer.ContextMCPWireOutcome?
    @State private var wiringToolIDs: Set<String> = []; @State private var checkingAppIDs: Set<UUID> = []
    @State private var appHealthChecks: [UUID: Door.ConnectionCheck] = [:]; @State private var testingToolIDs: Set<String> = []
    @State private var toolTestResults: [String: Door.ConnectionCheck] = [:]
    @State private var outcomes: [AgentAutoWirer.WireOutcome] = []
    @State private var wireError: String?
    @State private var detectToolsGen: UInt64 = 0
    @State var hermesRefreshGen: UInt64 = 0
    @State var hermesStatus: HermesInstallationStatusDTO?; @State var hermesSelectedProfile = "default"
    @State var hermesLocalAux = false; @State var hermesWireMCP = true; @State var hermesBusy = false; @State var showHermesOptions = false
    @State var hermesAuditing = false; @State var hermesAuditReport: HermesCloudAuditReportDTO?
    @State var hermesExportingBundle = false; @State var hermesBundleExport: HermesCloudBundleExportDTO?
    @State var hermesRemoteMCP: HermesRemoteMcpStatusDTO?; @State var hermesRemoteLeaseCreated: HermesRemoteMcpCreateOutcomeDTO?
    @State var hermesRemoteLabel = "Cloud Agent"; @State var hermesRemoteAllowContext = true; @State var hermesRemoteAllowMemory = false
    @State var hermesRemoteAllowDrafts = false
    @State var hermesRemoteDomains: [DomainMcpDescriptorDTO] = []
    @State var hermesRemoteDomainGrants: [String: RemoteMCPDomainGrantDTO] = [:]
    @State var hermesRemoteTTLMinutes: UInt32 = 60; @State var hermesRemoteBusy = false; @State var showHermesRemoteMCP = false
    @State var hermesNote: String?; @State var hermesError: String?

    private var previewingApps: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        BreakUIStore.shared.isActive
        #else
        false
        #endif
    }

    private var routeUnavailable: Bool {
        AppSettings.doorRouteRefusal(for: connectionRoute, in: .standard) != nil
            || (connectionRoute == .tempo && !tempoBudgetValid)
    }

    private var effectiveApps: [AgentApp] {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let apps = BreakUIStore.shared.sampleApps { return apps }
        #endif
        return door.apps
    }

    private var effectiveRequests: [AgentRequest] {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let reqs = BreakUIStore.shared.sampleRequests { return reqs }
        #endif
        return door.requests
    }

    private var anyAppUsesNoVMRail: Bool {
        let isNoVM: (Door.MacRoute) -> Bool = { $0.runsWithoutVM(in: settings) }
        return isNoVM(settings.doorPayment.macRoute)
            || door.apps.contains {
                !$0.policy.isPaused
                    && (isNoVM(door.effectiveRoute(for: $0))
                        || $0.policy.allowedAlternatives.contains(where: isNoVM))
            }
    }

    var body: some View {
        let line = DoorLine(door.state, running: supervisor.phase == .running || anyAppUsesNoVMRail)
        let dailyLimit: UInt64? = settings.spendGuardEnabled ? (ArcUSDC.parseUSD(settings.spendDailyLimitUSD)?.microUnits ?? SpendPolicy.defaultDailyLimitMicroUSD) : nil
        let snapshot = door.spendSnapshot
        ScrollViewReader { proxy in
            Form {
                if inChat {
                    AgentSetup(settings: settings, supervisor: supervisor, route: $connectionRoute,
                               allowance: $tempoAllowance, tempoModel: $tempoModel,
                               tempoBudgetValid: $tempoBudgetValid)
                        .disabled(batch != nil)
                } else {
                    if let selection {
                        UnifiedAgentProposalsSection(settings: settings, selection: selection)
                    }
                    Section {
                        let conduitSummary = ActivityDashboardSummary.build(
                            apps: effectiveApps, requests: effectiveRequests, auditEvents: door.permissionCenter.auditLog,
                            activeGrants: door.permissionCenter.activeGrants, spendSnapshot: snapshot,
                            defaultRoute: settings.doorPayment.macRoute
                        )
                        IncognitoTokenConduitView(
                            summary: conduitSummary, door: door, settings: settings, initiallyExpanded: false,
                            onInspectReceipt: { activeSheet = .inspectReceipt($0) },
                            onTestFirewall: { activeSheet = .firewallTest },
                            onOpenActivity: { selection?.connectedAppsTab = .activity }
                        ).listRowInsets(EdgeInsets())
                    }
                    CloudWaterfallSection(
                        settings: settings,
                        door: door,
                        supervisor: supervisor,
                        onOpenCloudProvider: { tab in
                            if let delegate = AppDelegate.current {
                                delegate.showPrivateCloudSettings(tab)
                            } else {
                                showFunds()
                            }
                        },
                        onConfigureSubagents: {
                            activeSheet = .subagentDelegation
                        }
                    )
                }
                appsSection(line: line, snapshot: snapshot, dailyLimit: dailyLimit)
                    .disabled(inChat && previewingApps)
                if inChat {
                    Section {
                        Text("Restart your apps. Select Cloak for main and background models, then check Activity for your first request.")
                        Button("Manage apps, permissions and activity") { AppDelegate.current?.showAgents() }
                    }
                } else {
                    hermesPrivacySection(line: line)
                    firewallSection(snapshot: snapshot)
                    yukonRunnerSection(line: line)
                    activitySection
                    advancedConnectionSection(line: line)
                }
            }
            .onAppear { handleFirewallArrival(proxy: proxy) }
            .onChange(of: ArrivalCueStore.shared.activeToken) { _, _ in handleFirewallArrival(proxy: proxy) }
            .onChange(of: BoundlessTourController.shared.scrollNonce) { _, _ in handleTourScroll(proxy: proxy) }
        }
        .task {
            if inChat && previewingApps { return }
            await door.load()
            await door.refreshSpendSnapshot()
            await refreshDetectedTools()
            if inChat { return }
            await refreshHermesState()
            await UnifiedAgentProposalsStore.shared.refresh(settings: settings)
            await probeConnectedApps(); openPendingRequestIfNeeded()
            if case .refused = line { showAdvancedDetails = true }
        }
        .onChange(of: settings.doorPaused) { _, paused in if !paused { Task { await probeConnectedApps() } } }
        .onChange(of: settings.cloudAgentRoute) { _, _ in Task { await probeConnectedApps() } }
        .onChange(of: settings.cloudAgentRoutingEnabled) { _, _ in Task { await probeConnectedApps() } }
        .onChange(of: door.state) { _, next in if next == .open { Task { await probeConnectedApps() } } }
        .onChange(of: door.apps.map { "\($0.id.uuidString):\($0.policy.isPaused)" }) { _, _ in
            if !inChat || !previewingApps {
                Task {
                    await refreshDetectedTools()
                    await probeConnectedApps()
                }
            }
        }
        .onChange(of: pendingInspectRequestID) { openPendingRequestIfNeeded() }
        .onChange(of: connectionRoute) {
            chosenTools.removeAll()
            tempoModel = nil
            tempoBudgetValid = true
        }
        .onDisappear { batch?.cancel() }
        .textSelection(.enabled)
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .addApp: AddApp(door: door, policy: newAppPolicy)
            case .subagentDelegation:
                SubagentDelegationSheet(settings: settings, supervisor: supervisor, onClose: { activeSheet = nil })
            case .firewallTest:
                FirewallTestSheet(settings: settings, onOpenFirewallSettings: { activeSheet = nil; showCustomFirewallRules = true; ArrivalCueStore.shared.pulse(.firewallRules) }, onClose: { activeSheet = nil })
            case .configureApp(let id):
                if let app = effectiveApps.first(where: { $0.id == id }) { AppPolicySheet(app: app, door: door, settings: settings, spendSummary: door.spendSnapshot.spendSummary(for: app.id), onClose: { activeSheet = nil }) }
                else { Color.clear.frame(width: 1, height: 1).onAppear { activeSheet = nil } }
            case .inspectReceipt(let receipt):
                let latest = effectiveRequests.first { $0.id == receipt.turnID }?.sentReceipt
                SentCloudReceiptSheet(receipt: latest ?? receipt, onClose: { activeSheet = nil })
            case .requestTexts(let id):
                if let req = effectiveRequests.first(where: { $0.id == id }) { RequestTexts(request: req, sender: door.sender(of: req)) }
                else { Color.clear.frame(width: 1, height: 1).onAppear { activeSheet = nil } }
            }
        }
        .confirmationDialog("Remove \(removing?.name ?? "")", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing) { app in
            Button("Remove", role: .destructive) { door.remove(app.id) }
        } message: { _ in Text("Its API key stops working at once.") }
    }

    private func matchedTool(for app: AgentApp) -> DetectedCodingTool? {
        if let exact = detectedTools.first(where: { wiredTools[$0.id]?.registeredID == app.id }) { return exact }
        if let wiredByName = detectedTools.first(where: { wiredTools[$0.id] != nil && $0.name.caseInsensitiveCompare(app.name) == .orderedSame }) { return wiredByName }
        return detectedTools.first { $0.name.caseInsensitiveCompare(app.name) == .orderedSame }
    }

    @ViewBuilder private func appsSection(line: DoorLine, snapshot: SpendSnapshot, dailyLimit: UInt64?) -> some View {
        let effApps = effectiveApps
        let firewallOn = settings.doorMaskEntities || settings.doorBlockSecrets
        let matchedToolIDs = Set(effApps.compactMap { matchedTool(for: $0)?.id })
        let orphanWiredTools = detectedTools.filter { wiredTools[$0.id] != nil && !matchedToolIDs.contains($0.id) }
        let unconnectedTools = detectedTools.filter { wiredTools[$0.id] == nil && !matchedToolIDs.contains($0.id) }
        let detectedIDs = Set(detectedTools.map(\.id))
        let notInstalledAgents = inChat ? [] : CloudAgentRoutingController.priorityAgents.filter {
            !detectedIDs.contains($0.id) && wiredTools[$0.id] == nil && !matchedToolIDs.contains($0.id)
        }
        let defaultDestLabel = CloudAgentRoutingController.defaultAppsDestinationLabel(settings: settings)
        Section {
            if let payments = AppDelegate.current?.boundless { BoundlessTaskRow(payments: payments) }
            if effApps.isEmpty && orphanWiredTools.isEmpty {
                if unconnectedTools.isEmpty {
                    Text("Don’t see your app? Choose Connect App to get a local address and an app key.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .padding(.vertical, 2)
                        .boundlessTourAnchor(.connectedAppsTempoAllowance)
                } else {
                    availableDetectedToolsRows(unconnectedTools)
                        .boundlessTourAnchor(.connectedAppsTempoAllowance)
                }
            } else {
                VStack(spacing: 8) {
                    ForEach(effApps) { app in
                        let route = door.effectiveRoute(for: app), projectName = app.policy.projectID.flatMap { pid in settings.projectProfiles.first { $0.id == pid }?.name }
                        let tool = matchedTool(for: app), toolWired = tool.map { wiredTools[$0.id] != nil } ?? false
                        let grants = door.permissionCenter.activeGrants(for: app.id), appEffectivelyPaused = settings.doorPaused || app.policy.isPaused
                        let health = appHealthChecks[app.id] ?? tool.flatMap { toolTestResults[$0.id] }
                        let isChecking = checkingAppIDs.contains(app.id) || (tool.map { testingToolIDs.contains($0.id) } ?? false)
                        AppRow(
                            app: app,
                            state: appState(app, line: line, isWiredTool: toolWired, health: health, isChecking: isChecking),
                            effectiveRoute: route,
                            usesDefaultRoute: app.policy.route == nil,
                            defaultRouteLabel: defaultDestLabel,
                            spendSummary: snapshot.spendSummary(for: app.id), effectiveDailyLimit: app.policy.dailyLimitMicroUSD ?? (route.usesSpendLedger ? dailyLimit : nil),
                            projectName: projectName, detectedTool: tool, healthCheck: health, isCheckingHealth: isChecking, firewallEnabled: firewallOn,
                            isGloballyPaused: settings.doorPaused, isMCPWired: tool.map { wiredContextMCP.contains($0.id) } ?? false,
                            isMCPBusy: tool.map { wiringMCPToolIDs.contains($0.id) } ?? false, isDisconnecting: tool.map { wiringToolIDs.contains($0.id) } ?? false,
                            activeGrantCount: appEffectivelyPaused ? 0 : grants.count, pausedGrantCount: appEffectivelyPaused ? grants.count : 0,
                            globalGatewayPolicy: settings.doorGatewayPolicy,
                            onConfigure: { activeSheet = .configureApp(app.id) }, onTogglePin: { door.updateAppPolicy(app.id) { $0.pinnedToMenuBar.toggle() } },
                            onTogglePause: { door.setAppPaused(app.id, paused: !app.policy.isPaused) }, onRemove: { removing = app },
                            onSetGatewayPermission: { next in door.updateAppPolicy(app.id) { $0.gatewayPermissionOverride = next } },
                            onToggleMCP: (toolWired ? tool : nil).map { t in { toggleContextMCP(for: t, currentlyWired: wiredContextMCP.contains(t.id)) } },
                            onRetest: { probeSingleApp(app, tool: toolWired ? tool : nil) }, onDisconnect: (toolWired ? tool : nil).map { t in { disconnectTool(t, linkedAppID: app.id) } },
                            onOpenPermissions: { AppDelegate.current?.showPermissions() }
                        )
                    }
                    ForEach(orphanWiredTools) { orphanWiredToolCard($0, line: line, firewallOn: firewallOn) }
                }
                .padding(.vertical, 2)
                .boundlessTourAnchor(.connectedAppsTempoAllowance)
                if !unconnectedTools.isEmpty {
                    availableDetectedToolsRows(unconnectedTools)
                }
            }
            if !notInstalledAgents.isEmpty {
                DisclosureGroup("Other supported coding agents (\(notInstalledAgents.count))", isExpanded: $showOtherAgents) {
                    VStack(spacing: 6) {
                        ForEach(notInstalledAgents) { agent in
                            let isBusy = wiringToolIDs.contains(agent.id)
                            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .trailing) {
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(agent.displayName).font(.callout.weight(.medium))
                                    Text(agent.subtitle).font(.caption2.monospaced()).foregroundStyle(.secondary)
                                }
                            } trailing: {
                                Button(isBusy ? "Connecting…" : "Wire Config") {
                                    let knownName = LocalToolDetector.knownSpecs.first { $0.id == agent.id }?.name ?? agent.displayName
                                    let tool = DetectedCodingTool(id: agent.id, name: knownName, path: agent.id)
                                    connectToolToCloak(tool)
                                }
                                .controlSize(.small)
                                .disabled(isBusy)
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        }
                    }
                    .padding(.top, 4)
                }
            }
            toolOutcomeNotices
            if let problem = door.problem {
                HStack(spacing: 8) {
                    Label(problem, systemImage: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor); Spacer()
                    if reloadingDoor { ProgressView().controlSize(.small) }
                    Button(reloadingDoor ? "Retrying…" : "Try Again") { reloadingDoor = true; Task { await door.load(); reloadingDoor = false } }.disabled(reloadingDoor)
                }
            }
            switch line {
            case .open, .opening: EmptyView()
            case .stopped:
                if !settings.doorPaused && !(inChat && (connectionRoute.isPinnedBoundless || connectionRoute == .tempo)) {
                    HStack(spacing: 2) {
                        StartRow(supervisor: supervisor, download: download, showDetails: showDetails)
                        InfoButton("About Tor", note: "Apps sending to NEAR AI or Private Cloud over Tor, or to Anon Inference, wait until Cloak runs Tor. Local answers at once.")
                    }
                }
            case .refused(let refusal):
                HStack(spacing: 8) {
                    Text(refusal.words).foregroundStyle(.secondary); Spacer()
                    if case .portTaken = refusal { Button("Change Port…", action: showDoorSettings) }
                    Button("Try Again", action: openDoor)
                }
            }
            if !inChat { defaultDestinationRows }
        } header: {
            let state = doorState(line)
            let actions = TMFlowLayout(spacing: 8) {
                if !inChat {
                    Button("Permissions…") { AppDelegate.current?.showPermissions() }.controlSize(.small)
                    Button(settings.doorPaused ? "Resume" : "Pause") { settings.doorPaused.toggle() }.controlSize(.small)
                        .tip("Pause or resume requests from connected apps. Cloak Chat stays available.")
                }
                Button { activeSheet = .addApp } label: { Label("Connect App…", systemImage: "plus").font(.caption.weight(.medium)) }
                    .buttonStyle(.borderless).padding(.horizontal, 6).padding(.vertical, 3).arrivalPulse(.connectedAppsPrimary, cornerRadius: 6)
                    .disabled(inChat && (previewingApps || routeUnavailable))
            }
            AdaptiveSplitRow {
                HStack(spacing: 8) {
                    Text(inChat ? "Your apps" : "Apps")
                    if !inChat || line != .open || settings.doorPaused {
                        CalmStatusLabel(state.text, state.tone, sep: true)
                    }
                }
            } trailing: {
                actions
            }
            .boundlessTourAnchor(.connectedAppsBoundlessTask)
        } footer: {
            Text("Connect saves a backup of detected app settings. Disconnect restores it. For manual setup, keep your original settings.")
        }
    }

    private func doorState(_ line: DoorLine) -> (text: String, tone: Tone) {
        if settings.doorPaused { return ("Paused", .attention) }
        return switch line { case .open: ("Ready", .ready); case .opening: ("Opening", .working); case .stopped: ("Needs Tor", .attention); case .refused: ("Can't open", .blocked) }
    }
    private func appState(
        _ app: AgentApp,
        line: DoorLine,
        isWiredTool: Bool,
        health: Door.ConnectionCheck?,
        isChecking: Bool
    ) -> (text: String, tone: Tone) {
        if settings.doorPaused || app.policy.isPaused { return ("Paused", .attention) }
        if door.effectiveRoute(for: app) == .tempo, app.policy.tempoAllowance?.remaining == 0 {
            return ("Budget used", .attention)
        }
        guard line == .open else { return ("Waiting", .off) }
        if let health {
            return health.ok ? (isWiredTool ? ("Connected", .ready) : ("Ready", .ready)) : ("Check failed", .attention)
        }
        return isChecking ? ("Checking…", .working) : ("Unchecked", .off)
    }

    private func orphanToolState(
        _ tool: DetectedCodingTool,
        line: DoorLine,
        isBusy: Bool,
        isTesting: Bool,
        testResult: Door.ConnectionCheck?
    ) -> (text: String, tone: Tone) {
        if isBusy { return ("Disconnecting", .working) }
        if settings.doorPaused { return ("Paused", .attention) }
        if line != .open { return ("Waiting", .off) }
        if let testResult { return testResult.ok ? ("Connected", .ready) : ("Key missing", .attention) }
        return isTesting ? ("Checking…", .working) : ("Key missing", .attention)
    }

    @ViewBuilder private func orphanWiredToolCard(_ tool: DetectedCodingTool, line: DoorLine, firewallOn: Bool) -> some View {
        let isBusy = wiringToolIDs.contains(tool.id), isTesting = testingToolIDs.contains(tool.id)
        let testResult = toolTestResults[tool.id], isMCPWired = wiredContextMCP.contains(tool.id), isMCPBusy = wiringMCPToolIDs.contains(tool.id)
        let pill = orphanToolState(tool, line: line, isBusy: isBusy, isTesting: isTesting, testResult: testResult)
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 8) {
                Image(systemName: "terminal").font(.system(size: 13, weight: .medium)).foregroundStyle(.primary).frame(width: 28, height: 28)
                    .background(Color.primary.opacity(0.07), in: RoundedRectangle(cornerRadius: 7, style: .continuous)).accessibilityHidden(true)
                HStack(spacing: 6) {
                    Text(tool.name).font(.callout.weight(.semibold))
                    InfoButton("About \(tool.name)", note: tool.path)
                    CalmStatusLabel(pill.text, pill.tone, sep: true)
                }
                Spacer(minLength: 8)
                Button("Reconnect") { connectTool(tool) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(isBusy || isTesting)
                    .tip("Creates a fresh Cloak API key for \(tool.name) and updates its config.")
                Button(isMCPBusy ? "Updating…" : (isMCPWired ? "Remove MCP" : "Wire Context MCP")) { toggleContextMCP(for: tool, currentlyWired: isMCPWired) }.controlSize(.small).disabled(isBusy || isTesting || isMCPBusy)
                Button("Disconnect") { disconnectTool(tool, linkedAppID: nil) }.controlSize(.small).disabled(isBusy || isTesting)
            }
            if let testResult {
                HStack(spacing: 6) {
                    Image(systemName: testResult.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill").font(.caption).foregroundStyle(testResult.ok ? .green : .orange).accessibilityHidden(true)
                    Text(AppRow.healthLine(testResult, firewallOn: firewallOn)).font(.caption.monospacedDigit()).foregroundStyle(testResult.ok ? Color.secondary : .orange)
                }.padding(.leading, 36)
            }
        }.padding(.horizontal, 12).padding(.vertical, 10).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.11), lineWidth: 0.75))
    }

    @ViewBuilder private func availableDetectedToolsRows(_ tools: [DetectedCodingTool]) -> some View {
        let selected = tools.filter { chosenTools.contains($0.id) && !unsupported($0) }
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Detected on this Mac").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                Spacer()
                if !inChat && tools.count > 1 {
                    Button("Connect All \(tools.count) to Cloak") {
                        connectAllToCloak(tools)
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(!wiringToolIDs.isEmpty || batch != nil)
                }
            }
            ForEach(tools) { tool in
                let isBusy = wiringToolIDs.contains(tool.id)
                AdaptiveSplitRow(spacing: 10, verticalSpacing: 6, trailingWrap: .trailing) {
                    HStack(spacing: 6) {
                        let name = tool.id == "codex" ? "Codex" : tool.name
                        if inChat && !unsupported(tool) {
                            Toggle(name, isOn: Binding(
                                get: { chosenTools.contains(tool.id) },
                                set: { on in
                                    if on { chosenTools.insert(tool.id) }
                                    else { chosenTools.remove(tool.id) }
                                }
                            ))
                            .toggleStyle(.checkbox)
                            .disabled(batch != nil || routeUnavailable)
                        } else {
                            Text(name).font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                        }
                        InfoButton("About \(tool.name)", note: tool.path)
                    }
                } trailing: {
                    if unsupported(tool) {
                        Text("Needs \(tool.id == "codex" ? "Responses" : "Messages") · Choose another route")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    } else if inChat {
                        if isBusy { ProgressView().controlSize(.small) }
                    } else {
                        Button(isBusy ? "Connecting…" : "Connect to Cloak") { connectToolToCloak(tool) }
                            .buttonStyle(.cloakProminent).controlSize(.small)
                            .disabled(isBusy)
                            .accessibilityLabel("Connect \(tool.name) to Cloak")
                    }
                }.padding(.horizontal, 10).padding(.vertical, 7).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.75))
            }
            if inChat && tools.contains(where: { !unsupported($0) }) {
                if connectionRoute == .tempo, let tempoAllowance, selected.count > 1, batch == nil {
                    let total = ArcUSDC(microUnits: UInt64(selected.count) * tempoAllowance.limit)
                    Text("\(selected.count) separate budgets · \(total.formattedUSD) total")
                        .font(.callout).monospacedDigit()
                }
                if batch != nil {
                    Button("Stop after this app") { batch?.cancel() }
                } else {
                    Button(selected.count > 1 ? "Connect \(selected.count) apps" : "Connect selected app") {
                        connectSelected(selected)
                    }
                    .buttonStyle(.cloakProminent)
                    .disabled(selected.isEmpty || previewingApps || routeUnavailable || !wiringToolIDs.isEmpty)
                }
            }
        }.padding(.vertical, 2)
    }

    private func unsupported(_ tool: DetectedCodingTool) -> Bool {
        inChat && connectionRoute == .boundlessX402
            && ["claude-code", "claude-desktop", "codex", "t3-desktop"].contains(tool.id)
    }

    @ViewBuilder private var toolOutcomeNotices: some View {
        ForEach(outcomes, id: \.toolID) { outcome in
            VStack(alignment: .leading, spacing: 5) {
                Label("\(outcome.toolName) settings saved", systemImage: "checkmark.circle")
                if let hint = outcome.launchHint {
                    Copyable(text: hint).fixedSize(horizontal: false, vertical: true)
                }
            }.font(.callout)
        }
        if let mcpOutcome = lastMCPOutcome {
            HStack(spacing: 8) { Text(mcpOutcome.summary).font(.caption).foregroundStyle(.secondary); Spacer(minLength: 4); Button("Permissions…") { AppDelegate.current?.showPermissions() }.controlSize(.mini) }.padding(.vertical, 2)
        }
        if let wireError { Text(wireError).font(.caption).foregroundStyle(.orange) }
    }

    func refreshDetectedTools() async {
        detectToolsGen &+= 1
        let gen = detectToolsGen
        let baseURL = door.baseURL, openAIBaseURL = door.address, contextMCPURL = door.contextMCPURL, registeredApps = door.apps
        let (tools, wired, mcpWired) = await Task.detached(priority: .utility) {
            let found = LocalToolDetector.detectInstalled(); var connections: [String: WiredTool] = [:], mcpSet: Set<String> = []
            for tool in found {
                if AgentAutoWirer.isWired(toolID: tool.id, baseURL: baseURL, openAIBaseURL: openAIBaseURL) {
                    let regID = AgentAutoWirer.wiredAPIKey(toolID: tool.id).flatMap { k in registeredApps.first { $0.matches(apiKey: k) }?.id }
                    connections[tool.id] = WiredTool(registeredID: regID)
                }
                if AgentAutoWirer.isContextMCPWired(toolID: tool.id, contextMCPURL: contextMCPURL) { mcpSet.insert(tool.id) }
            }
            return (found, connections, mcpSet)
        }.value
        guard gen == detectToolsGen else { return }
        detectedTools = tools; wiredTools = wired; wiredContextMCP = mcpWired
    }

    private func probeConnectedApps() async {
        if inChat { return }
        guard door.state == .open, !settings.doorPaused else { return }
        let matchedMap: [(AgentApp, DetectedCodingTool?)] = door.apps.filter { !$0.policy.isPaused }.map { app in
            let t = matchedTool(for: app); return (app, (t.map { wiredTools[$0.id] != nil } ?? false) ? t : nil)
        }
        let allMatchedIDs = Set(door.apps.compactMap { matchedTool(for: $0)?.id })
        let orphanTools = detectedTools.filter { wiredTools[$0.id] != nil && !allMatchedIDs.contains($0.id) }
        var manualAppIDs: [UUID] = [], keyedTargets: [(UUID?, DetectedCodingTool)] = []
        for (app, wiredTool) in matchedMap {
            if let wiredTool { keyedTargets.append((app.id, wiredTool)); checkingAppIDs.insert(app.id); testingToolIDs.insert(wiredTool.id) }
            else { manualAppIDs.append(app.id); checkingAppIDs.insert(app.id) }
        }
        for tool in orphanTools { keyedTargets.append((nil, tool)); testingToolIDs.insert(tool.id) }
        defer {
            for (appID, tool) in keyedTargets { if let appID { checkingAppIDs.remove(appID) }; testingToolIDs.remove(tool.id) }
            for appID in manualAppIDs { checkingAppIDs.remove(appID) }
        }
        for appID in manualAppIDs {
            appHealthChecks[appID] = await door.verifyAppRoute(appID)
        }
        for (appID, tool) in keyedTargets {
            let wiredKey = await Task.detached(priority: .utility) { AgentAutoWirer.wiredAPIKey(toolID: tool.id) }.value
            let check = await door.verifyConnection(using: wiredKey)
            toolTestResults[tool.id] = check; if let appID { appHealthChecks[appID] = check }
        }
    }

    private func probeSingleApp(_ app: AgentApp, tool: DetectedCodingTool?) {
        guard !checkingAppIDs.contains(app.id) else { return }; checkingAppIDs.insert(app.id); if let tool { testingToolIDs.insert(tool.id) }
        Task { @MainActor in
            defer { checkingAppIDs.remove(app.id); if let tool { testingToolIDs.remove(tool.id) } }
            let check: Door.ConnectionCheck
            if let tool {
                let wiredKey = await Task.detached(priority: .userInitiated) { AgentAutoWirer.wiredAPIKey(toolID: tool.id) }.value
                check = await door.verifyConnection(using: wiredKey)
                toolTestResults[tool.id] = check
            } else {
                check = await door.verifyAppRoute(app.id)
            }
            appHealthChecks[app.id] = check
        }
    }

    private func runToolAction(toolID: String, isMCP: Bool = false, errorPrefix: String, _ body: @escaping @MainActor () async throws -> Void) {
        if isMCP {
            guard wiringMCPToolIDs.insert(toolID).inserted else { return }
        } else {
            guard wiringToolIDs.insert(toolID).inserted else { return }
        }
        wireError = nil
        Task { @MainActor in
            defer { if isMCP { wiringMCPToolIDs.remove(toolID) } else { wiringToolIDs.remove(toolID) } }
            do { try await body() }
            catch { wireError = "\(errorPrefix): \(error.localizedDescription)" }
        }
    }

    private func connectSelected(_ tools: [DetectedCodingTool]) {
        let policy = newAppPolicy
        wireError = nil
        batch = Task { @MainActor in
            defer { batch = nil }
            var errors: [String] = []
            for tool in tools {
                if Task.isCancelled || routeUnavailable { break }
                wiringToolIDs.insert(tool.id)
                defer { wiringToolIDs.remove(tool.id) }
                do {
                    try await connect(tool, policy: policy)
                    chosenTools.remove(tool.id)
                } catch {
                    if !Task.isCancelled { errors.append("\(tool.name) · \(error.localizedDescription)") }
                }
            }
            wireError = errors.isEmpty ? nil : errors.joined(separator: "\n")
        }
    }

    private func connectTool(_ tool: DetectedCodingTool) {
        let policy = newAppPolicy
        runToolAction(toolID: tool.id, errorPrefix: "Couldn't configure \(tool.name)") {
            try await connect(tool, policy: policy)
        }
    }

    private func connectToolToCloak(_ tool: DetectedCodingTool) {
        let policy = CloudAgentRoutingController.connectToCloakPolicy(settings: settings, door: door)
        runToolAction(toolID: tool.id, errorPrefix: "Couldn't configure \(tool.name)") {
            try await connect(tool, policy: policy)
        }
    }

    private func connectAllToCloak(_ tools: [DetectedCodingTool]) {
        wireError = nil
        batch?.cancel()
        batch = Task { @MainActor in
            defer { batch = nil }
            var errors: [String] = []
            for tool in tools {
                if Task.isCancelled { break }
                wiringToolIDs.insert(tool.id)
                defer { wiringToolIDs.remove(tool.id) }
                let policy = CloudAgentRoutingController.connectToCloakPolicy(settings: settings, door: door)
                do {
                    try await connect(tool, policy: policy)
                } catch {
                    if !Task.isCancelled {
                        errors.append("\(tool.name) · \(error.localizedDescription)")
                    }
                }
            }
            wireError = errors.isEmpty ? nil : errors.joined(separator: "\n")
        }
    }

    private func connect(_ tool: DetectedCodingTool, policy: AgentAppPolicy) async throws {
        let prior = door.apps.first { $0.name == tool.name }
        guard let pass = await door.add(tool.name, policy: policy) else {
            throw NSError(domain: "Cloak", code: 1, userInfo: [NSLocalizedDescriptionKey: door.problem ?? "Couldn’t create an app key."])
        }
        let createdID = door.apps.first { $0.matches(apiKey: pass) }?.id
        do {
            try Task.checkCancellation()
            let primeModel = tool.id == "prime-agent" ? AppDelegate.current?.currentPrimeModelProfile() : nil
            let result = try AgentAutoWirer.wire(
                tool: tool, baseURL: door.baseURL, openAIBaseURL: door.address, apiKey: pass, primeModel: primeModel
            )
            outcomes.removeAll { $0.toolID == tool.id }
            outcomes.append(result)
            if let prior {
                door.remove(prior.id)
                appHealthChecks.removeValue(forKey: prior.id)
            }
            wiredTools[tool.id] = WiredTool(registeredID: createdID)
            if AgentAutoWirer.isContextMCPWired(toolID: tool.id, contextMCPURL: door.contextMCPURL) {
                wiredContextMCP.insert(tool.id)
            }
            if let createdID, let app = door.apps.first(where: { $0.id == createdID }) {
                probeSingleApp(app, tool: tool)
            }
        } catch {
            if let createdID { door.remove(createdID) }
            throw error
        }
    }

    private func disconnectTool(_ tool: DetectedCodingTool, linkedAppID: UUID?) {
        runToolAction(toolID: tool.id, errorPrefix: "Couldn't restore \(tool.name) config") {
            _ = try AgentAutoWirer.unwire(toolID: tool.id)
            if let linkedAppID { door.remove(linkedAppID); appHealthChecks.removeValue(forKey: linkedAppID) }
            else if let existing = door.apps.first(where: { $0.name == tool.name }) { door.remove(existing.id); appHealthChecks.removeValue(forKey: existing.id) }
            wiredTools[tool.id] = nil; wiredContextMCP.remove(tool.id); toolTestResults.removeValue(forKey: tool.id)
            outcomes.removeAll { $0.toolID == tool.id }
            if lastMCPOutcome?.toolID == tool.id { lastMCPOutcome = nil }
        }
    }

    private func toggleContextMCP(for tool: DetectedCodingTool, currentlyWired: Bool) {
        runToolAction(toolID: tool.id, isMCP: true, errorPrefix: "Couldn't update Context MCP for \(tool.name)") {
            if currentlyWired {
                _ = try AgentAutoWirer.unwireContextMCP(toolID: tool.id); wiredContextMCP.remove(tool.id); if lastMCPOutcome?.toolID == tool.id { lastMCPOutcome = nil }
            } else {
                guard let apiKey = AgentAutoWirer.wiredAPIKey(toolID: tool.id) else { wireError = "Reconnect \(tool.name) first so Cloak can wire its API key for Context MCP."; return }
                lastMCPOutcome = try AgentAutoWirer.wireContextMCP(toolID: tool.id, toolName: tool.name, contextMCPURL: door.contextMCPURL, apiKey: apiKey); wiredContextMCP.insert(tool.id)
            }
        }
    }

    private func handleFirewallArrival(proxy: ScrollViewProxy) {
        guard ArrivalCueStore.shared.isFresh(.firewallRules) else { return }; showCustomFirewallRules = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) { withAnimation(Motion.settle) { proxy.scrollTo("firewall-rules", anchor: .center) } }
    }

    private func handleTourScroll(proxy: ScrollViewProxy) {
        guard !inChat, let anchor = BoundlessTourController.shared.pendingScrollAnchor else { return }
        withAnimation(Motion.settle) {
            proxy.scrollTo(anchor.scrollID, anchor: .center)
        }
    }

    private func openPendingRequestIfNeeded() {
        guard let targetID = pendingInspectRequestID else { return }; pendingInspectRequestID = nil
        guard let req = door.requests.first(where: { $0.id == targetID }) else { return }
        if let receipt = req.sentReceipt { activeSheet = .inspectReceipt(receipt) } else if !req.messages.isEmpty { activeSheet = .requestTexts(req.id) }
    }

    @ViewBuilder private var defaultDestinationRows: some View {
        let allowedRails = DoorPayment.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
        if settings.securityProfile != .privateCloud {
            Label("\(settings.securityProfile.title) limits apps to \(allowedRails.map(\.shortTitle).joined(separator: " & ")).", systemImage: settings.securityProfile.symbol)
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        DisclosureGroup("Model Options", isExpanded: $showDefaultRouteOptions) {
            LabeledContent {
                TextField("Default model", text: $settings.doorModel, prompt: Text("Auto")).labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospaced()).frame(maxWidth: 220)
            } label: { HStack(spacing: 2) { Text("Default model"); InfoButton("About Default Model", note: "The model apps use when they don't name one. Leave blank for Auto.") } }
            if settings.securityProfile == .privateCloud {
                SubtitledLabeledToggle(
                    "Smart cloud backup",
                    subtitle:
                        "Falls back across other healthy cloud providers after your Cloud Waterfall if a provider is unavailable.",
                    isOn: $settings.smartAutoFailover
                )
            }
        }
    }

    @ViewBuilder private var activitySection: some View {
        let effReqs = effectiveRequests
        Section {
            if effReqs.isEmpty { Text("Nothing sent yet.").foregroundStyle(.secondary) }
            else {
                TimelineView(.everyMinute) { context in
                    let items = summary(at: context.date)
                    LabeledContent("24 hours") { Text(items.joined(separator: " · ")).accessibilityLabel(items.joined(separator: ", ")) }
                }
                ForEach(effReqs.prefix(Door.latest)) { req in
                    let openAction: (() -> Void)? = req.sentReceipt.map { r in { activeSheet = .inspectReceipt(r) } } ?? (!req.messages.isEmpty ? { activeSheet = .requestTexts(req.id) } : nil)
                    HStack {
                        RequestRow(request: req, sender: door.sender(of: req), hasCloudReceipt: req.sentReceipt != nil, open: openAction)
                        if req.route == .boundlessX402, req.stage == .sending {
                            Button("Stop") { door.stopBoundlessRequest(req.id) }
                                .accessibilityLabel("Stop request from \(door.sender(of: req))")
                        }
                    }
                }
            }
        } header: {
            HStack(spacing: 2) {
                Text("Activity")
                InfoButton(
                    "About Activity",
                    note: "Quitting clears request text. Select a request for its receipt."
                )
            }
        }
    }

    private func summary(at now: Date) -> [String] {
        let recent = door.requests.filter { now.timeIntervalSince($0.started) < 24 * 60 * 60 }; guard !recent.isEmpty else { return ["None"] }
        let count = recent.count == 1 ? "1 request" : "\(recent.count.formatted()) requests"
        let finished = recent.filter { $0.stage != .rewording && $0.stage != .sending }; guard !finished.isEmpty else { return [count] }
        let pct = Double(finished.count { $0.stage == .answered }) / Double(finished.count)
        return [count, "\(pct.formatted(.percent.precision(.fractionLength(0)).rounded(rule: .down))) answered"]
    }
}
