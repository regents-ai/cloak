import CloakChat
import CloakDoor
import CloakFFI
import CloakSupervisor
import SwiftUI

/// Connected Apps: per-app destinations, spending limits, scoped pause, and inspectable request history.
struct AgentsView: View {
    let door: Door
    let supervisor: Supervisor
    @Bindable var settings: AppSettings
    let download: ModelDownload
    let openDoor: () -> Void
    let showDetails: () -> Void
    let showDoorSettings: () -> Void
    let showFunds: () -> Void
    @Binding var pendingInspectRequestID: UUID?

    enum ActiveSheet: Identifiable {
        case addApp
        case firewallTest
        case configureApp(UUID)
        case inspectReceipt(SentCloudReceipt)
        case requestTexts(AgentRequest.ID)

        var id: String {
            switch self {
            case .addApp: "add-app"
            case .firewallTest: "firewall-test"
            case .configureApp(let id): "configure-\(id.uuidString)"
            case .inspectReceipt(let r): "receipt-\(r.id.uuidString)"
            case .requestTexts(let id): "request-\(id.uuidString)"
            }
        }
    }

    @State var activeSheet: ActiveSheet?
    @State private var removing: AgentApp?
    @State var checkingConnection = false
    @State var connectionCheck: Door.ConnectionCheck?
    @State var showAdvancedDetails = false
    @State private var showDefaultRouteOptions = false
    @State var showMoreSpendLimits = false
    @State var showCustomFirewallRules = false
    @State var showNeuralPIIFailurePolicy = false
    @State private var reloadingDoor = false
    @State private var detectedTools: [DetectedCodingTool] = []
    private struct WiredTool: Sendable { let registeredID: UUID? }
    @State private var wiredTools: [String: WiredTool] = [:]
    @State private var wiredContextMCP: Set<String> = []
    @State private var wiringMCPToolIDs: Set<String> = []
    @State private var lastMCPOutcome: AgentAutoWirer.ContextMCPWireOutcome?
    @State private var wiringToolIDs: Set<String> = []
    @State private var checkingAppIDs: Set<UUID> = []
    @State private var appHealthChecks: [UUID: Door.ConnectionCheck] = [:]
    @State private var testingToolIDs: Set<String> = []
    @State private var toolTestResults: [String: Door.ConnectionCheck] = [:]
    @State private var lastWireOutcome: AgentAutoWirer.WireOutcome?
    @State private var wireError: String?
    @State var showYukonOptions = false
    @State var yukonSkillInstalled = false
    @State var yukonInstallingSkill = false
    @State var yukonTools = YukonToolStatus(yukonPath: nil, regentsPath: nil)
    @State var yukonNote: String?
    @State var hermesStatus: HermesInstallationStatusDTO?
    @State var hermesSelectedProfile = "default"
    @State var hermesLocalAux = false
    @State var hermesWireMCP = true
    @State var hermesBusy = false
    @State var showHermesOptions = false
    @State var hermesAuditing = false
    @State var hermesAuditReport: HermesCloudAuditReportDTO?
    @State var hermesExportingBundle = false
    @State var hermesBundleExport: HermesCloudBundleExportDTO?
    @State var hermesRemoteMCP: HermesRemoteMcpStatusDTO?
    @State var hermesRemoteLeaseCreated: HermesRemoteMcpCreateOutcomeDTO?
    @State var hermesRemoteLabel = "Cloud Agent"
    @State var hermesRemoteAllowContext = true
    @State var hermesRemoteAllowMemory = false
    @State var hermesRemoteAllowDrafts = false
    @State var hermesRemoteAllowTaskmarketRead = false
    @State var hermesRemoteAllowTaskmarketPropose = false
    @State var hermesRemoteTTLMinutes: UInt32 = 60
    @State var hermesRemoteBusy = false
    @State var showHermesRemoteMCP = false
    @State var hermesNote: String?
    @State var hermesError: String?
    @ScaledMetric(relativeTo: .callout) private var toolSymbolWidth: CGFloat = 18

    private var anyAppUsesNoVMRail: Bool {
        let isNoVM: (Door.MacRoute) -> Bool = { route in
            guard AppSettings.doorRouteRefusal(for: route, in: .standard) == nil else { return false }
            return switch route {
            case .local: true
            case .near: !settings.nearTor
            case .venice, .surplus, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified: !settings.tokenTor
            case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes: true
            case .tempo, .zkapi: false
            }
        }
        return isNoVM(settings.doorPayment.macRoute) || door.apps.contains {
            !$0.policy.isPaused && (isNoVM(door.effectiveRoute(for: $0)) || $0.policy.allowedAlternatives.contains(where: isNoVM))
        }
    }

    var body: some View {
        let line = DoorLine(door.state, running: supervisor.phase == .running || anyAppUsesNoVMRail)
        let dailyLimit: UInt64? = settings.spendGuardEnabled
            ? (ArcUSDC.parseUSD(settings.spendDailyLimitUSD)?.microUnits ?? SpendPolicy.defaultDailyLimitMicroUSD) : nil
        let snapshot = door.spendSnapshot

        ScrollViewReader { proxy in
            Form {
                appsSection(line: line, snapshot: snapshot, dailyLimit: dailyLimit)
                hermesPrivacySection(line: line)
                firewallSection(snapshot: snapshot)
                yukonRunnerSection(line: line)
                activitySection
                advancedConnectionSection(line: line)
            }
            .onAppear { handleFirewallArrival(proxy: proxy) }
            .onChange(of: ArrivalCueStore.shared.activeToken) { _, _ in handleFirewallArrival(proxy: proxy) }
        }
        .task {
            await door.load(); await door.refreshSpendSnapshot(); await refreshDetectedTools(); await refreshHermesState(); await refreshYukonState()
            await probeConnectedApps()
            openPendingRequestIfNeeded()
            if case .refused = line { showAdvancedDetails = true }
        }
        .onChange(of: settings.doorPaused) { _, paused in
            if !paused { Task { await probeConnectedApps() } }
        }
        .onChange(of: door.state) { _, next in
            if next == .open { Task { await probeConnectedApps() } }
        }
        .onChange(of: door.apps.map { "\($0.id.uuidString):\($0.policy.isPaused)" }) { _, _ in
            Task { await refreshDetectedTools(); await probeConnectedApps() }
        }
        .onChange(of: pendingInspectRequestID) { openPendingRequestIfNeeded() }
        .textSelection(.enabled)
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .addApp:
                AddApp(door: door)
            case .firewallTest:
                FirewallTestSheet(
                    settings: settings,
                    onOpenFirewallSettings: {
                        activeSheet = nil
                        showCustomFirewallRules = true
                        ArrivalCueStore.shared.pulse(.firewallRules)
                    },
                    onClose: { activeSheet = nil }
                )
            case .configureApp(let id):
                let resolvedApp: AgentApp? = {
                    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                    if let apps = BreakUIStore.shared.sampleApps, let hit = apps.first(where: { $0.id == id }) { return hit }
                    #endif
                    return door.apps.first(where: { $0.id == id })
                }()
                if let app = resolvedApp {
                    AppPolicySheet(app: app, door: door, settings: settings, spendSummary: door.spendSnapshot.spendSummary(for: app.id), onClose: { activeSheet = nil })
                } else {
                    Color.clear.frame(width: 1, height: 1).onAppear { activeSheet = nil }
                }
            case .inspectReceipt(let receipt):
                SentCloudReceiptSheet(receipt: receipt, onClose: { activeSheet = nil })
            case .requestTexts(let id):
                let resolvedReq: AgentRequest? = {
                    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                    if let reqs = BreakUIStore.shared.sampleRequests, let hit = reqs.first(where: { $0.id == id }) { return hit }
                    #endif
                    return door.requests.first(where: { $0.id == id })
                }()
                if let req = resolvedReq {
                    RequestTexts(request: req, sender: door.sender(of: req))
                } else {
                    Color.clear.frame(width: 1, height: 1).onAppear { activeSheet = nil }
                }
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
        let effApps: [AgentApp] = {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if let apps = BreakUIStore.shared.sampleApps { return apps }
            #endif
            return door.apps
        }()
        let firewallOn = settings.doorMaskEntities || settings.doorBlockSecrets
        let matchedToolIDs = Set(effApps.compactMap { matchedTool(for: $0)?.id })
        let orphanWiredTools = detectedTools.filter { wiredTools[$0.id] != nil && !matchedToolIDs.contains($0.id) }
        let unconnectedTools = detectedTools.filter { wiredTools[$0.id] == nil && !matchedToolIDs.contains($0.id) }
        Section {
            if effApps.isEmpty && orphanWiredTools.isEmpty {
                Text("No apps yet. Connect any OpenAI or Anthropic app or script.").font(.callout).foregroundStyle(.secondary).padding(.vertical, 2)
            } else {
                VStack(spacing: 8) {
                    ForEach(effApps) { app in
                        let route = door.effectiveRoute(for: app)
                        let projectName = app.policy.projectID.flatMap { pid in settings.projectProfiles.first { $0.id == pid }?.name }
                        let tool = matchedTool(for: app)
                        let toolWired = tool.map { wiredTools[$0.id] != nil } ?? false
                        let grants = door.permissionCenter.activeGrants(for: app.id)
                        let appEffectivelyPaused = settings.doorPaused || app.policy.isPaused
                        let health = appHealthChecks[app.id] ?? tool.flatMap { toolTestResults[$0.id] }
                        let isChecking = checkingAppIDs.contains(app.id) || (tool.map { testingToolIDs.contains($0.id) } ?? false)
                        AppRow(
                            app: app,
                            state: appState(app, line: line, isWiredTool: toolWired, health: health),
                            effectiveRoute: route,
                            usesDefaultRoute: app.policy.route == nil,
                            spendSummary: snapshot.spendSummary(for: app.id),
                            effectiveDailyLimit: app.policy.dailyLimitMicroUSD ?? (route.usesSpendLedger ? dailyLimit : nil),
                            projectName: projectName,
                            detectedTool: tool,
                            healthCheck: health,
                            isCheckingHealth: isChecking,
                            firewallEnabled: firewallOn,
                            isGloballyPaused: settings.doorPaused,
                            isMCPWired: tool.map { wiredContextMCP.contains($0.id) } ?? false,
                            isMCPBusy: tool.map { wiringMCPToolIDs.contains($0.id) } ?? false,
                            isDisconnecting: tool.map { wiringToolIDs.contains($0.id) } ?? false,
                            activeGrantCount: appEffectivelyPaused ? 0 : grants.count,
                            pausedGrantCount: appEffectivelyPaused ? grants.count : 0,
                            onConfigure: { activeSheet = .configureApp(app.id) },
                            onTogglePin: { door.updateAppPolicy(app.id) { $0.pinnedToMenuBar.toggle() } },
                            onTogglePause: { door.setAppPaused(app.id, paused: !app.policy.isPaused) },
                            onRemove: { removing = app },
                            onToggleMCP: (toolWired ? tool : nil).map { t in { toggleContextMCP(for: t, currentlyWired: wiredContextMCP.contains(t.id)) } },
                            onRetest: { probeSingleApp(app, tool: toolWired ? tool : nil) },
                            onDisconnect: (toolWired ? tool : nil).map { t in { disconnectTool(t, linkedAppID: app.id) } },
                            onOpenPermissions: { AppDelegate.current?.showPermissions() }
                        )
                    }
                    ForEach(orphanWiredTools) { tool in orphanWiredToolCard(tool, firewallOn: firewallOn) }
                }
                .padding(.vertical, 2)
            }
            if !unconnectedTools.isEmpty { availableDetectedToolsRows(unconnectedTools) }
            toolOutcomeNotices
            if let problem = door.problem {
                HStack(spacing: 8) {
                    Label(problem, systemImage: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor)
                    Spacer()
                    if reloadingDoor { ProgressView().controlSize(.small) }
                    Button(reloadingDoor ? "Retrying…" : "Try Again") {
                        reloadingDoor = true
                        Task { await door.load(); reloadingDoor = false }
                    }.disabled(reloadingDoor)
                }
            }
            switch line {
            case .open, .opening: EmptyView()
            case .stopped:
                if !settings.doorPaused {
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
            defaultDestinationRows
        } header: {
            let state = doorState(line)
            let actions = HStack(spacing: 8) {
                Button("Permissions…") { AppDelegate.current?.showPermissions() }.controlSize(.small)
                Button(settings.doorPaused ? "Resume" : "Pause") { settings.doorPaused.toggle() }.controlSize(.small)
                    .tip(settings.doorPaused ? "Lets apps send through Cloak again." : "Stops new requests through Cloak and cancels queued ones. Local chat stays ready.")
                Button { activeSheet = .addApp } label: { Label("Connect App…", systemImage: "plus").font(.caption.weight(.medium)) }
                    .buttonStyle(.borderless)
                    .padding(.horizontal, 6).padding(.vertical, 3)
                    .arrivalPulse(.connectedAppsPrimary, cornerRadius: 6)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    Text("Apps"); StatusPill(state.text, state.tone); Spacer(minLength: 8); actions.fixedSize(horizontal: true, vertical: false)
                }
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) { Text("Apps"); StatusPill(state.text, state.tone) }
                    actions
                }
            }
        } footer: {
            Text("Connect gives each app its own key and backs up its settings, so Disconnect puts them back.")
        }
    }

    private func doorState(_ line: DoorLine) -> (text: String, tone: Tone) {
        if settings.doorPaused { return ("Paused", .attention) }
        return switch line { case .open: ("Ready", .ready); case .opening: ("Opening", .working); case .stopped: ("Needs Tor", .attention); case .refused: ("Can't open", .blocked) }
    }

    private func appState(_ app: AgentApp, line: DoorLine, isWiredTool: Bool, health: Door.ConnectionCheck?) -> (text: String, tone: Tone) {
        if settings.doorPaused || app.policy.isPaused { return ("Paused", .attention) }
        if let health, !health.ok { return ("Check failed", .attention) }
        if line == .open { return (isWiredTool ? "Connected" : "Ready", .ready) }
        return ("Waiting", .off)
    }

    @ViewBuilder private func orphanWiredToolCard(_ tool: DetectedCodingTool, firewallOn: Bool) -> some View {
        let isBusy = wiringToolIDs.contains(tool.id), isTesting = testingToolIDs.contains(tool.id)
        let testResult = toolTestResults[tool.id], isMCPWired = wiredContextMCP.contains(tool.id), isMCPBusy = wiringMCPToolIDs.contains(tool.id)
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 8) {
                Image(systemName: "terminal").font(.system(size: 13, weight: .medium)).foregroundStyle(.primary)
                    .frame(width: 28, height: 28).background(Color.primary.opacity(0.07), in: RoundedRectangle(cornerRadius: 7, style: .continuous)).accessibilityHidden(true)
                HStack(spacing: 6) {
                    Text(tool.name).font(.callout.weight(.semibold)); InfoButton("About \(tool.name)", note: tool.path)
                    StatusPill(isBusy ? "Disconnecting" : "Connected", isBusy ? .working : .ready)
                }
                Spacer(minLength: 8)
                Button(isMCPBusy ? "Updating…" : (isMCPWired ? "Remove MCP" : "Wire Context MCP")) {
                    toggleContextMCP(for: tool, currentlyWired: isMCPWired)
                }.controlSize(.small).disabled(isBusy || isTesting || isMCPBusy)
                Button("Disconnect") { disconnectTool(tool, linkedAppID: nil) }.controlSize(.small).disabled(isBusy || isTesting)
            }
            if let testResult {
                HStack(spacing: 6) {
                    Image(systemName: testResult.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .font(.caption).foregroundStyle(testResult.ok ? .green : .orange).accessibilityHidden(true)
                    Text(toolTestLine(testResult, firewallOn: firewallOn)).font(.caption.monospacedDigit()).foregroundStyle(testResult.ok ? Color.secondary : .orange)
                }.padding(.leading, 36)
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.11), lineWidth: 0.75))
    }

    @ViewBuilder private func availableDetectedToolsRows(_ tools: [DetectedCodingTool]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Detected on This Mac").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            ForEach(tools) { tool in
                let isBusy = wiringToolIDs.contains(tool.id)
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: "terminal").font(.callout).foregroundStyle(.secondary).frame(width: toolSymbolWidth).accessibilityHidden(true)
                    HStack(spacing: 6) {
                        Text(tool.name).font(.callout.weight(.medium))
                        InfoButton("About \(tool.name)", note: tool.path)
                        StatusPill(isBusy ? "Connecting" : "Not connected", isBusy ? .working : .off)
                    }
                    Spacer(minLength: 8)
                    Button(isBusy ? "Connecting…" : "Connect") { connectTool(tool) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(isBusy)
                }
                .padding(.horizontal, 10).padding(.vertical, 7)
                .background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.75))
            }
        }.padding(.vertical, 2)
    }

    @ViewBuilder private var toolOutcomeNotices: some View {
        if let outcome = lastWireOutcome {
            HStack(spacing: 8) {
                HStack(spacing: 2) {
                    Text("Settings saved").font(.caption).foregroundStyle(.secondary)
                    InfoButton("Changes", note: [outcome.summary, outcome.launchHint].compactMap { $0 }.joined(separator: "\n\n"))
                }
                Spacer(minLength: 4)
                if let hint = outcome.launchHint { CopyButton("Copy Command", side: 22, text: hint) }
            }.padding(.vertical, 2)
        }
        if let mcpOutcome = lastMCPOutcome {
            HStack(spacing: 8) {
                Text(mcpOutcome.summary).font(.caption).foregroundStyle(.secondary); Spacer(minLength: 4)
                Button("Permissions…") { AppDelegate.current?.showPermissions() }.controlSize(.mini)
            }.padding(.vertical, 2)
        }
        if let wireError { Text(wireError).font(.caption).foregroundStyle(.orange) }
    }

    func refreshDetectedTools() async {
        let baseURL = door.baseURL, openAIBaseURL = door.address, contextMCPURL = door.contextMCPURL, registeredApps = door.apps
        let (tools, wired, mcpWired) = await Task.detached(priority: .utility) {
            let found = LocalToolDetector.detectInstalled()
            var connections: [String: WiredTool] = [:], mcpSet: Set<String> = []
            for tool in found {
                if AgentAutoWirer.isWired(toolID: tool.id, baseURL: baseURL, openAIBaseURL: openAIBaseURL) {
                    let regID = AgentAutoWirer.wiredAPIKey(toolID: tool.id).flatMap { k in registeredApps.first { $0.matches(apiKey: k) }?.id }
                    connections[tool.id] = WiredTool(registeredID: regID)
                }
                if AgentAutoWirer.isContextMCPWired(toolID: tool.id, contextMCPURL: contextMCPURL) { mcpSet.insert(tool.id) }
            }
            return (found, connections, mcpSet)
        }.value
        detectedTools = tools; wiredTools = wired; wiredContextMCP = mcpWired
    }

    private func probeConnectedApps() async {
        guard door.state == .open, !settings.doorPaused else { return }
        let activeApps = door.apps.filter { !$0.policy.isPaused }
        let matchedMap: [(AgentApp, DetectedCodingTool?)] = activeApps.map { app in
            let t = matchedTool(for: app)
            return (app, (t.map { wiredTools[$0.id] != nil } ?? false) ? t : nil)
        }
        let allMatchedIDs = Set(door.apps.compactMap { matchedTool(for: $0)?.id })
        let orphanTools = detectedTools.filter { wiredTools[$0.id] != nil && !allMatchedIDs.contains($0.id) }
        var manualAppIDs: [UUID] = []
        var keyedTargets: [(UUID?, DetectedCodingTool)] = []
        for (app, wiredTool) in matchedMap {
            if let wiredTool { keyedTargets.append((app.id, wiredTool)); checkingAppIDs.insert(app.id); testingToolIDs.insert(wiredTool.id) }
            else { manualAppIDs.append(app.id); checkingAppIDs.insert(app.id) }
        }
        for tool in orphanTools { keyedTargets.append((nil, tool)); testingToolIDs.insert(tool.id) }
        defer {
            for (appID, tool) in keyedTargets { if let appID { checkingAppIDs.remove(appID) }; testingToolIDs.remove(tool.id) }
            for appID in manualAppIDs { checkingAppIDs.remove(appID) }
        }
        if !manualAppIDs.isEmpty {
            let sharedCheck = await door.verifyConnection(using: nil)
            for appID in manualAppIDs { appHealthChecks[appID] = sharedCheck }
        }
        for (appID, tool) in keyedTargets {
            let wiredKey = await Task.detached(priority: .utility) { AgentAutoWirer.wiredAPIKey(toolID: tool.id) }.value
            let check = await door.verifyConnection(using: wiredKey)
            toolTestResults[tool.id] = check
            if let appID { appHealthChecks[appID] = check }
        }
    }

    private func probeSingleApp(_ app: AgentApp, tool: DetectedCodingTool?) {
        guard !checkingAppIDs.contains(app.id) else { return }
        checkingAppIDs.insert(app.id)
        if let tool { testingToolIDs.insert(tool.id) }
        Task { @MainActor in
            defer { checkingAppIDs.remove(app.id); if let tool { testingToolIDs.remove(tool.id) } }
            let wiredKey: String? = if let tool { await Task.detached(priority: .userInitiated) { AgentAutoWirer.wiredAPIKey(toolID: tool.id) }.value } else { nil }
            let check = await door.verifyConnection(using: wiredKey)
            appHealthChecks[app.id] = check
            if let tool { toolTestResults[tool.id] = check }
        }
    }

    private func connectTool(_ tool: DetectedCodingTool) {
        guard !wiringToolIDs.contains(tool.id) else { return }
        wiringToolIDs.insert(tool.id); wireError = nil
        Task { @MainActor in
            defer { wiringToolIDs.remove(tool.id) }
            if let existing = door.apps.first(where: { $0.name == tool.name }) { door.remove(existing.id) }
            guard let pass = await door.add(tool.name) else { wireError = door.problem ?? "Couldn't issue a Cloak API key for \(tool.name)."; return }
            let createdID = door.apps.first { $0.matches(apiKey: pass) }?.id
            do {
                let primeModel = tool.id == "prime-agent" ? AppDelegate.current?.currentPrimeModelProfile() : nil
                lastWireOutcome = try AgentAutoWirer.wire(tool: tool, baseURL: door.baseURL, openAIBaseURL: door.address, apiKey: pass, primeModel: primeModel)
                wiredTools[tool.id] = WiredTool(registeredID: createdID)
                if let createdID, let app = door.apps.first(where: { $0.id == createdID }) { probeSingleApp(app, tool: tool) }
            } catch {
                if let createdID { door.remove(createdID) }
                wireError = "Couldn't configure \(tool.name): \(error.localizedDescription)"
            }
        }
    }

    private func disconnectTool(_ tool: DetectedCodingTool, linkedAppID: UUID?) {
        guard !wiringToolIDs.contains(tool.id) else { return }
        wiringToolIDs.insert(tool.id); wireError = nil
        Task { @MainActor in
            defer { wiringToolIDs.remove(tool.id) }
            do {
                _ = try AgentAutoWirer.unwire(toolID: tool.id)
                if let linkedAppID { door.remove(linkedAppID); appHealthChecks.removeValue(forKey: linkedAppID) }
                else if let existing = door.apps.first(where: { $0.name == tool.name }) { door.remove(existing.id); appHealthChecks.removeValue(forKey: existing.id) }
                wiredTools[tool.id] = nil; wiredContextMCP.remove(tool.id); toolTestResults.removeValue(forKey: tool.id)
                if lastWireOutcome?.toolID == tool.id { lastWireOutcome = nil }
                if lastMCPOutcome?.toolID == tool.id { lastMCPOutcome = nil }
            } catch { wireError = "Couldn't restore \(tool.name) config: \(error.localizedDescription)" }
        }
    }

    private func toggleContextMCP(for tool: DetectedCodingTool, currentlyWired: Bool) {
        guard !wiringMCPToolIDs.contains(tool.id) else { return }
        wiringMCPToolIDs.insert(tool.id); wireError = nil
        Task { @MainActor in
            defer { wiringMCPToolIDs.remove(tool.id) }
            do {
                if currentlyWired {
                    _ = try AgentAutoWirer.unwireContextMCP(toolID: tool.id)
                    wiredContextMCP.remove(tool.id)
                    if lastMCPOutcome?.toolID == tool.id { lastMCPOutcome = nil }
                } else {
                    guard let apiKey = AgentAutoWirer.wiredAPIKey(toolID: tool.id) else {
                        wireError = "Reconnect \(tool.name) first so Cloak can wire its API key for Context MCP."; return
                    }
                    lastMCPOutcome = try AgentAutoWirer.wireContextMCP(toolID: tool.id, toolName: tool.name, contextMCPURL: door.contextMCPURL, apiKey: apiKey)
                    wiredContextMCP.insert(tool.id)
                }
            } catch { wireError = "Couldn't update Context MCP for \(tool.name): \(error.localizedDescription)" }
        }
    }

    private func toolTestLine(_ check: Door.ConnectionCheck, firewallOn: Bool) -> String {
        guard check.ok else { return check.summary }
        var parts = ["Working"]
        if let ms = check.latencyMs { parts.append("\(ms)ms") }
        if check.modelCount > 0 { parts.append("\(check.modelCount) \(check.modelCount == 1 ? "model" : "models")") }
        parts.append(firewallOn ? "Firewall on" : "Firewall off")
        return parts.joined(separator: " · ")
    }

    private func handleFirewallArrival(proxy: ScrollViewProxy) {
        guard ArrivalCueStore.shared.isFresh(.firewallRules) else { return }
        showCustomFirewallRules = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) {
            withAnimation(Motion.settle) { proxy.scrollTo("firewall-rules", anchor: .center) }
        }
    }

    private func openPendingRequestIfNeeded() {
        guard let targetID = pendingInspectRequestID else { return }
        pendingInspectRequestID = nil
        guard let req = door.requests.first(where: { $0.id == targetID }) else { return }
        if let receipt = req.sentReceipt { activeSheet = .inspectReceipt(receipt) } else if !req.messages.isEmpty { activeSheet = .requestTexts(req.id) }
    }

    @ViewBuilder private var defaultDestinationRows: some View {
        let allowedRails = DoorPayment.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
        SettingsMenuRow("Default route", value: settings.doorPayment.title, selection: $settings.doorPayment) {
            ForEach(allowedRails) { Text($0.title).tag($0) }
        }
        if settings.securityProfile != .privateCloud {
            Label("\(settings.securityProfile.title) limits apps to \(allowedRails.map(\.shortTitle).joined(separator: " & ")).", systemImage: settings.securityProfile.symbol)
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        DisclosureGroup("Model Options", isExpanded: $showDefaultRouteOptions) {
            LabeledContent {
                TextField("Default model", text: $settings.doorModel, prompt: Text("Auto"))
                    .labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospaced()).frame(maxWidth: 220)
            } label: {
                HStack(spacing: 2) {
                    Text("Default model")
                    InfoButton("About Default Model", note: "The model apps use when they don't name one. Leave blank for Auto.")
                }
            }
            if settings.securityProfile == .privateCloud {
                LabeledContent {
                    Toggle("Backup provider", isOn: $settings.smartAutoFailover).toggleStyle(.switch).labelsHidden()
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Backup provider")
                        Text("If a cloud provider is busy, offline or out of funds, Cloak tries the next. Local stays on this Mac; caps still apply.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
    }

    @ViewBuilder private var activitySection: some View {
        let effReqs: [AgentRequest] = {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if let reqs = BreakUIStore.shared.sampleRequests { return reqs }
            #endif
            return door.requests
        }()
        Section {
            if effReqs.isEmpty {
                Text("Nothing sent yet.").foregroundStyle(.secondary)
            } else {
                TimelineView(.everyMinute) { context in
                    let items = summary(at: context.date)
                    LabeledContent("24 hours") { Text(items.joined(separator: " · ")).accessibilityLabel(items.joined(separator: ", ")) }
                }
                ForEach(effReqs.prefix(Door.latest)) { req in
                    let openAction: (() -> Void)? = req.sentReceipt.map { r in { activeSheet = .inspectReceipt(r) } } ?? (!req.messages.isEmpty ? { activeSheet = .requestTexts(req.id) } : nil)
                    RequestRow(request: req, sender: door.sender(of: req), hasCloudReceipt: req.sentReceipt != nil, open: openAction)
                }
            }
        } header: {
            HStack(spacing: 2) {
                Text("Activity")
                InfoButton("About Activity", note: "Kept in memory only, and gone when Cloak quits. Click a cloud request to see its Receipt.")
            }
        }
    }

    private func summary(at now: Date) -> [String] {
        let recent = door.requests.filter { now.timeIntervalSince($0.started) < 24 * 60 * 60 }
        guard !recent.isEmpty else { return ["None"] }
        let count = recent.count == 1 ? "1 request" : "\(recent.count.formatted()) requests"
        let finished = recent.filter { $0.stage != .rewording && $0.stage != .sending }
        guard !finished.isEmpty else { return [count] }
        let pct = Double(finished.count { $0.stage == .answered }) / Double(finished.count)
        return [count, "\(pct.formatted(.percent.precision(.fractionLength(0)).rounded(rule: .down))) answered"]
    }
}
