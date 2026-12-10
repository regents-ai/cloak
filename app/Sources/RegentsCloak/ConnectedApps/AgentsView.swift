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
            openPendingRequestIfNeeded()
            if case .refused = line { showAdvancedDetails = true }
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

    @ViewBuilder private func appsSection(line: DoorLine, snapshot: SpendSnapshot, dailyLimit: UInt64?) -> some View {
        let effApps: [AgentApp] = {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if let apps = BreakUIStore.shared.sampleApps { return apps }
            #endif
            return door.apps
        }()
        Section {
            if effApps.isEmpty {
                Text("No apps yet. Connect any OpenAI or Anthropic app or script.").font(.callout).foregroundStyle(.secondary).padding(.vertical, 2)
            } else {
                ForEach(effApps) { app in
                    let route = door.effectiveRoute(for: app)
                    let projectName = app.policy.projectID.flatMap { pid in settings.projectProfiles.first { $0.id == pid }?.name }
                    AppRow(
                        app: app, state: appState(app, line: line), effectiveRoute: route, usesDefaultRoute: app.policy.route == nil,
                        spendSummary: snapshot.spendSummary(for: app.id),
                        effectiveDailyLimit: app.policy.dailyLimitMicroUSD ?? (route.usesSpendLedger ? dailyLimit : nil),
                        projectName: projectName, onConfigure: { activeSheet = .configureApp(app.id) },
                        onTogglePin: { door.updateAppPolicy(app.id) { $0.pinnedToMenuBar.toggle() } },
                        onTogglePause: { door.setAppPaused(app.id, paused: !app.policy.isPaused) },
                        onRemove: { removing = app })
                }
            }
            if !detectedTools.isEmpty { detectedToolsRows }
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

    private func appState(_ app: AgentApp, line: DoorLine) -> (text: String, tone: Tone) {
        (settings.doorPaused || app.policy.isPaused) ? ("Paused", .attention) : (line == .open ? ("Ready", .ready) : ("Waiting", .off))
    }

    private func toolState(wired: Bool, busy: Bool) -> (text: String, tone: Tone) {
        switch (busy, wired) {
        case (true, false): ("Connecting", .working)
        case (true, true): ("Disconnecting", .working)
        case (false, true): ("Connected", .ready)
        case (false, false): ("Not connected", .off)
        }
    }

    @ViewBuilder private var detectedToolsRows: some View {
        ForEach(detectedTools) { tool in
            let wiring = wiredTools[tool.id], isWired = wiring != nil, isBusy = wiringToolIDs.contains(tool.id)
            let isTesting = testingToolIDs.contains(tool.id), testResult = toolTestResults[tool.id]
            let state = toolState(wired: isWired, busy: isBusy), isMCPWired = wiredContextMCP.contains(tool.id), isMCPBusy = wiringMCPToolIDs.contains(tool.id)
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: "terminal").font(.callout).foregroundStyle(.secondary).frame(width: toolSymbolWidth).accessibilityHidden(true)
                    HStack(spacing: 6) {
                        HStack(spacing: 2) { Text(tool.name).font(.callout.weight(.medium)); InfoButton("About \(tool.name)", note: tool.path) }
                        StatusPill(state.text, state.tone)
                        if isWired && isMCPWired { StatusPill("Context MCP", .ready) }
                    }
                    Spacer(minLength: 8)
                    if isWired {
                        if let id = wiring?.registeredID, let app = door.apps.first(where: { $0.id == id }) {
                            PinAppButton(app: app) { door.updateAppPolicy(id) { $0.pinnedToMenuBar.toggle() } }
                        }
                        Button(isMCPBusy ? "Updating…" : (isMCPWired ? "Remove MCP" : "Wire Context MCP")) {
                            toggleContextMCP(for: tool, currentlyWired: isMCPWired)
                        }.controlSize(.small).disabled(isBusy || isTesting || isMCPBusy)
                            .tip(isMCPWired ? "Removes Cloak’s Context API MCP entry and restores the prior config." : "Wires Cloak’s localhost Context API MCP server into \(tool.name) with a reversible backup.")
                        Button(isTesting ? "Testing…" : "Test") { testWiredTool(tool) }.controlSize(.small).disabled(isBusy || isTesting)
                            .tip("Checks the connection and the Firewall without spending anything.")
                        Button("Disconnect") { disconnectTool(tool) }.controlSize(.small).disabled(isBusy || isTesting)
                    } else {
                        Button("Connect") { connectTool(tool) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(isBusy)
                    }
                }
                if let testResult {
                    HStack(spacing: 5) {
                        Image(systemName: testResult.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                            .font(.caption2).foregroundStyle(testResult.ok ? .green : .orange).accessibilityHidden(true)
                        Text(toolTestLine(testResult)).font(.caption2.monospacedDigit()).foregroundStyle(testResult.ok ? Color.secondary : .orange)
                    }.padding(.leading, 28)
                }
            }.padding(.vertical, 2)
        }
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
            } catch {
                // Roll back the freshly created AgentApp so a failed wire never leaves an orphan API key behind.
                if let createdID { door.remove(createdID) }
                wireError = "Couldn't configure \(tool.name): \(error.localizedDescription)"
            }
        }
    }

    private func disconnectTool(_ tool: DetectedCodingTool) {
        guard !wiringToolIDs.contains(tool.id) else { return }
        wiringToolIDs.insert(tool.id); wireError = nil
        Task { @MainActor in
            defer { wiringToolIDs.remove(tool.id) }
            do {
                _ = try AgentAutoWirer.unwire(toolID: tool.id)
                if let existing = door.apps.first(where: { $0.name == tool.name }) { door.remove(existing.id) }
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

    private func testWiredTool(_ tool: DetectedCodingTool) {
        guard !testingToolIDs.contains(tool.id) else { return }
        testingToolIDs.insert(tool.id); wireError = nil
        Task { @MainActor in
            defer { testingToolIDs.remove(tool.id) }
            let wiredKey = await Task.detached(priority: .userInitiated) { AgentAutoWirer.wiredAPIKey(toolID: tool.id) }.value
            toolTestResults[tool.id] = await door.verifyConnection(using: wiredKey)
        }
    }

    private func toolTestLine(_ check: Door.ConnectionCheck) -> String {
        guard check.ok else { return check.summary }
        var parts = ["Working"]
        if let ms = check.latencyMs { parts.append("\(ms)ms") }
        if check.modelCount > 0 { parts.append("\(check.modelCount) \(check.modelCount == 1 ? "model" : "models")") }
        parts.append(settings.doorMaskEntities || settings.doorBlockSecrets ? "Firewall on" : "Firewall off")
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
