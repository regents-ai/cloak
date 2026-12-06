import CloakChat
import CloakDoor
import CloakSupervisor
import SwiftUI

/// Connected Apps: per-app destinations, spending limits, scoped pause, and
/// inspectable request history (`App → Model/provider → Spending → Activity`).
/// Endpoint URLs, headers, protocol notes, and shell snippets live inside
/// **Connect App…** and **Advanced**.
struct AgentsView: View {
    let door: Door
    let supervisor: Supervisor
    @Bindable var settings: AppSettings
    /// The download of the model that rewords, for the Start row's fix.
    let download: ModelDownload
    /// Opens the door again, in turn with the app's own opens and closes.
    let openDoor: () -> Void
    let showDetails: () -> Void
    /// Settings, on its Advanced pane, where the port is chosen.
    let showDoorSettings: () -> Void
    /// Opens the unified Funds sheet.
    let showFunds: () -> Void
    /// Optional request ID deep-linked from MenuPanel's Traffic feed.
    @Binding var pendingInspectRequestID: UUID?

    @State private var showingAddApp = false
    /// App currently being edited in the per-app rules sheet.
    @State private var configuringAppID: UUID?
    @State private var removing: AgentApp?
    /// Cloud request currently inspected in the Receipt sheet.
    @State private var inspectingReceipt: SentCloudReceipt?
    /// Local / non-receipt request whose written/sent texts are open.
    @State private var openedTexts: AgentRequest.ID?
    @State var checkingConnection = false
    @State var connectionCheck: Door.ConnectionCheck?
    @State var showAdvancedDetails = false
    @State private var showDefaultRouteOptions = false
    @State var showMoreSpendLimits = false
    @State var showCustomFirewallRules = false
    @State var showNeuralPIIFailurePolicy = false
    @State var firewallDemoReport: SecretFirewallDemoReport?
    @State private var detectedTools: [DetectedCodingTool] = []
    private struct WiredTool: Sendable {
        let registeredID: UUID?
    }
    @State private var wiredTools: [String: WiredTool] = [:]
    @State private var wiredContextMCP: Set<String> = []
    @State private var wiringMCPToolID: String?
    @State private var lastMCPOutcome: AgentAutoWirer.ContextMCPWireOutcome?
    @State private var wiringToolID: String?
    @State private var testingToolID: String?
    @State private var toolTestResults: [String: Door.ConnectionCheck] = [:]
    @State private var lastWireOutcome: AgentAutoWirer.WireOutcome?
    @State private var wireError: String?
    /// A tool's symbol column, which grows with the tool's name.
    @ScaledMetric(relativeTo: .callout) private var toolSymbolWidth: CGFloat = 18

    private var anyAppUsesNoVMRail: Bool {
        let isNoVM: (Door.MacRoute) -> Bool = { route in
            guard AppSettings.doorRouteRefusal(for: route, in: .standard) == nil else { return false }
            switch route {
            case .local: return true
            case .near: return !settings.nearTor
            case .venice, .surplus: return !settings.tokenTor
            case .tempo, .zkapi: return false
            }
        }
        return isNoVM(settings.doorPayment.macRoute)
            || door.apps.contains { app in
                !app.policy.isPaused && (isNoVM(door.effectiveRoute(for: app)) || app.policy.allowedAlternatives.contains(where: isNoVM))
            }
    }

    var body: some View {
        let line = DoorLine(door.state, running: supervisor.phase == .running || anyAppUsesNoVMRail)
        let dailyLimit: UInt64? = settings.spendGuardEnabled
            ? (ArcUSDC.parseUSD(settings.spendDailyLimitUSD)?.microUnits ?? SpendPolicy.defaultDailyLimitMicroUSD)
            : nil
        let snapshot = door.spendSnapshot

        Form {
            // Card 1 — Apps (connected apps, found tools, the door's fixes & default route)
            appsSection(line: line, snapshot: snapshot, dailyLimit: dailyLimit)

            // Card 2 — Firewall (Level preset, Private words, Daily spend cap & Customize rules)
            firewallSection(snapshot: snapshot)

            // Card 3 — Recent Activity (what Cloak blocked or sent)
            activitySection

            // Collapsed bottom disclosure — Connection URLs, CLI MCP Firewall & Git Hook
            advancedConnectionSection(line: line)
        }
        .task {
            await door.load()
            await door.refreshSpendSnapshot()
            await refreshDetectedTools()
            openPendingRequestIfNeeded()
            if case .refused = line {
                showAdvancedDetails = true
            }
        }
        .onChange(of: pendingInspectRequestID) {
            openPendingRequestIfNeeded()
        }
        .textSelection(.enabled)
        .sheet(isPresented: $showingAddApp) {
            AddApp(door: door)
        }
        .sheet(
            item: Binding(
                get: { configuringAppID.flatMap { id in door.apps.first { $0.id == id } } },
                set: { configuringAppID = $0?.id })
        ) { app in
            AppPolicySheet(
                app: app,
                door: door,
                settings: settings,
                spendSummary: door.spendSnapshot.spendSummary(for: app.id),
                onClose: { configuringAppID = nil })
        }
        .sheet(item: $inspectingReceipt) { receipt in
            SentCloudReceiptSheet(
                receipt: receipt,
                onClose: { inspectingReceipt = nil })
        }
        .sheet(
            item: Binding(
                get: { openedTexts.flatMap { id in door.requests.first { $0.id == id } } },
                set: { openedTexts = $0?.id })
        ) { request in
            RequestTexts(request: request, sender: door.sender(of: request))
        }
        .confirmationDialog(
            "Remove \(removing?.name ?? "")",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing
        ) { app in
            Button("Remove", role: .destructive) { door.remove(app.id) }
        } message: { _ in
            Text("Its API key stops working at once.")
        }
    }

    // MARK: - Card 1: Apps

    @ViewBuilder
    private func appsSection(line: DoorLine, snapshot: SpendSnapshot, dailyLimit: UInt64?) -> some View {
        Section {
            if door.apps.isEmpty {
                Text("No apps yet. Connect any OpenAI or Anthropic app or script.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .padding(.vertical, 2)
            } else {
                ForEach(door.apps) { app in
                    let effectiveRoute = door.effectiveRoute(for: app)
                    let projectName = app.policy.projectID.flatMap { pid in
                        settings.projectProfiles.first { $0.id == pid }?.name
                    }
                    AppRow(
                        app: app,
                        state: appState(app, line: line),
                        effectiveRoute: effectiveRoute,
                        usesDefaultRoute: app.policy.route == nil,
                        spendSummary: snapshot.spendSummary(for: app.id),
                        effectiveDailyLimit: app.policy.dailyLimitMicroUSD ?? (effectiveRoute.usesSpendLedger ? dailyLimit : nil),
                        projectName: projectName,
                        onConfigure: { configuringAppID = app.id },
                        onTogglePin: { door.updateAppPolicy(app.id) { $0.pinnedToMenuBar.toggle() } },
                        onTogglePause: { door.setAppPaused(app.id, paused: !app.policy.isPaused) },
                        onRemove: { removing = app }
                    )
                }
            }

            if !detectedTools.isEmpty {
                detectedToolsRows
            }

            if let problem = door.problem {
                HStack(spacing: 8) {
                    Label(problem, systemImage: "exclamationmark.triangle.fill")
                        .symbolRenderingMode(.multicolor)
                    Spacer()
                    Button("Try Again") { Task { await door.load() } }
                }
            }

            switch line {
            case .open, .opening:
                EmptyView()
            case .stopped:
                if !settings.doorPaused {
                    HStack(spacing: 2) {
                        StartRow(supervisor: supervisor, download: download, showDetails: showDetails)
                        InfoButton(
                            "About Tor",
                            note: "Apps sending to NEAR AI or Private Cloud over Tor, or to Anon Inference, wait until Cloak runs Tor. Local answers at once."
                        )
                    }
                }
            case .refused(let refusal):
                HStack(spacing: 8) {
                    Text(refusal.words)
                        .foregroundStyle(.secondary)
                    Spacer()
                    if case .portTaken = refusal {
                        Button("Change Port…", action: showDoorSettings)
                    }
                    Button("Try Again", action: openDoor)
                }
            }

            defaultDestinationRows
        } header: {
            let state = doorState(line)
            HStack(spacing: 8) {
                Text("Apps")
                StatusPill(state.text, state.tone)
                Spacer()
                Button("Permissions…") {
                    AppDelegate.current?.showLocalWorkspace()
                }
                .controlSize(.small)
                Button(settings.doorPaused ? "Resume" : "Pause") {
                    settings.doorPaused.toggle()
                }
                .controlSize(.small)
                .tip(
                    settings.doorPaused
                        ? "Lets apps send through Cloak again."
                        : "Stops new requests through Cloak and cancels queued ones. Local chat stays ready.")
                Button {
                    showingAddApp = true
                } label: {
                    Label("Connect App…", systemImage: "plus")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.borderless)
            }
        } footer: {
            Text("Connect gives each app its own key and backs up its settings, so Disconnect puts them back.")
        }
    }

    /// Every app's door at a glance, beside the Apps heading.
    private func doorState(_ line: DoorLine) -> (text: String, tone: Tone) {
        if settings.doorPaused { return ("Paused", .attention) }
        return switch line {
        case .open: ("Ready", .ready)
        case .opening: ("Opening", .working)
        case .stopped: ("Needs Tor", .attention)
        case .refused: ("Can't open", .blocked)
        }
    }

    /// One app's state: paused on its own or with every app, ready while
    /// the door is open, and waiting while it isn't.
    private func appState(_ app: AgentApp, line: DoorLine) -> (text: String, tone: Tone) {
        if settings.doorPaused || app.policy.isPaused { return ("Paused", .attention) }
        return line == .open ? ("Ready", .ready) : ("Waiting", .off)
    }

    /// A found tool's state: connecting or disconnecting while its press is
    /// under way, then connected or not.
    private func toolState(wired: Bool, busy: Bool) -> (text: String, tone: Tone) {
        switch (busy, wired) {
        case (true, false): ("Connecting", .working)
        case (true, true): ("Disconnecting", .working)
        case (false, true): ("Connected", .ready)
        case (false, false): ("Not connected", .off)
        }
    }

    @ViewBuilder
    private var detectedToolsRows: some View {
        ForEach(detectedTools) { tool in
            let wiring = wiredTools[tool.id]
            let isWired = wiring != nil
            let isBusy = wiringToolID == tool.id
            let isTesting = testingToolID == tool.id
            let testResult = toolTestResults[tool.id]
            let state = toolState(wired: isWired, busy: isBusy)
            let isMCPWired = wiredContextMCP.contains(tool.id)
            let isMCPBusy = wiringMCPToolID == tool.id
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: "terminal")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .frame(width: toolSymbolWidth)
                        .accessibilityHidden(true)
                    HStack(spacing: 6) {
                        HStack(spacing: 2) {
                            Text(tool.name)
                                .font(.callout.weight(.medium))
                            InfoButton("About \(tool.name)", note: tool.path)
                        }
                        StatusPill(state.text, state.tone)
                        if isWired && isMCPWired {
                            StatusPill("Context MCP", .ready)
                        }
                    }
                    Spacer(minLength: 8)
                    if isWired {
                        if let id = wiring?.registeredID, let app = door.apps.first(where: { $0.id == id }) {
                            PinAppButton(app: app) {
                                door.updateAppPolicy(id) { $0.pinnedToMenuBar.toggle() }
                            }
                        }
                        Button(isMCPBusy ? "Updating…" : (isMCPWired ? "Remove MCP" : "Wire Context MCP")) {
                            toggleContextMCP(for: tool, currentlyWired: isMCPWired)
                        }
                        .controlSize(.small)
                        .disabled(isBusy || isTesting || isMCPBusy)
                        .tip(isMCPWired
                            ? "Removes Cloak’s Context API MCP entry and restores the prior config."
                            : "Wires Cloak’s localhost Context API MCP server into \(tool.name) with a reversible backup.")
                        Button(isTesting ? "Testing…" : "Test") {
                            testWiredTool(tool)
                        }
                        .controlSize(.small)
                        .disabled(isBusy || isTesting)
                        .tip("Checks the connection and the Firewall without spending anything.")
                        Button("Disconnect") {
                            disconnectTool(tool)
                        }
                        .controlSize(.small)
                        .disabled(isBusy || isTesting)
                    } else {
                        Button("Connect") {
                            connectTool(tool)
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        .disabled(isBusy)
                    }
                }
                if let testResult {
                    HStack(spacing: 5) {
                        Image(systemName: testResult.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                            .font(.caption2)
                            .foregroundStyle(testResult.ok ? Color.green : Color.orange)
                            .accessibilityHidden(true)
                        Text(toolTestLine(testResult))
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(testResult.ok ? Color.secondary : Color.orange)
                    }
                    .padding(.leading, 28)
                }
            }
            .padding(.vertical, 2)
        }
        if let outcome = lastWireOutcome {
            HStack(spacing: 8) {
                HStack(spacing: 2) {
                    Text("Settings saved")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    InfoButton(
                        "Changes",
                        note: [outcome.summary, outcome.launchHint].compactMap { $0 }.joined(separator: "\n\n"))
                }
                Spacer(minLength: 4)
                if let hint = outcome.launchHint {
                    Button("Copy Command") {
                        Clipboard.copy(hint)
                    }
                    .controlSize(.mini)
                }
            }
            .padding(.vertical, 2)
        }
        if let mcpOutcome = lastMCPOutcome {
            HStack(spacing: 8) {
                Text(mcpOutcome.summary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer(minLength: 4)
                Button("Permissions…") {
                    AppDelegate.current?.showLocalWorkspace()
                }
                .controlSize(.mini)
            }
            .padding(.vertical, 2)
        }
        if let wireError {
            Text(wireError)
                .font(.caption)
                .foregroundStyle(.orange)
        }
    }

    private func refreshDetectedTools() async {
        let baseURL = door.baseURL
        let openAIBaseURL = door.address
        let contextMCPURL = door.contextMCPURL
        let registeredApps = door.apps
        let (tools, wired, mcpWired) = await Task.detached(priority: .utility) {
            let found = LocalToolDetector.detectInstalled()
            var connections: [String: WiredTool] = [:]
            var mcpSet: Set<String> = []
            for tool in found {
                if AgentAutoWirer.isWired(toolID: tool.id, baseURL: baseURL, openAIBaseURL: openAIBaseURL) {
                    let registeredID = AgentAutoWirer.wiredAPIKey(toolID: tool.id).flatMap { key in
                        registeredApps.first { $0.matches(apiKey: key) }?.id
                    }
                    connections[tool.id] = WiredTool(registeredID: registeredID)
                }
                if AgentAutoWirer.isContextMCPWired(toolID: tool.id, contextMCPURL: contextMCPURL) {
                    mcpSet.insert(tool.id)
                }
            }
            return (found, connections, mcpSet)
        }.value
        detectedTools = tools
        wiredTools = wired
        wiredContextMCP = mcpWired
    }

    private func connectTool(_ tool: DetectedCodingTool) {
        wiringToolID = tool.id
        wireError = nil
        Task { @MainActor in
            defer { wiringToolID = nil }
            // Revoke any existing duplicate pass with the exact same name before creating a fresh pass.
            if let existing = door.apps.first(where: { $0.name == tool.name }) {
                door.remove(existing.id)
            }
            guard let pass = await door.add(tool.name) else {
                wireError = door.problem ?? "Couldn't issue a Cloak API key for \(tool.name)."
                return
            }
            do {
                let outcome = try AgentAutoWirer.wire(
                    tool: tool,
                    baseURL: door.baseURL,
                    openAIBaseURL: door.address,
                    apiKey: pass
                )
                lastWireOutcome = outcome
                wiredTools[tool.id] = WiredTool(registeredID: door.apps.first { $0.matches(apiKey: pass) }?.id)
            } catch {
                wireError = "Couldn't configure \(tool.name): \(error.localizedDescription)"
            }
        }
    }

    private func disconnectTool(_ tool: DetectedCodingTool) {
        wiringToolID = tool.id
        wireError = nil
        Task { @MainActor in
            defer { wiringToolID = nil }
            do {
                _ = try AgentAutoWirer.unwire(toolID: tool.id)
                if let existing = door.apps.first(where: { $0.name == tool.name }) {
                    door.remove(existing.id)
                }
                wiredTools[tool.id] = nil
                wiredContextMCP.remove(tool.id)
                toolTestResults.removeValue(forKey: tool.id)
                if lastWireOutcome?.toolID == tool.id {
                    lastWireOutcome = nil
                }
                if lastMCPOutcome?.toolID == tool.id {
                    lastMCPOutcome = nil
                }
            } catch {
                wireError = "Couldn't restore \(tool.name) config: \(error.localizedDescription)"
            }
        }
    }

    private func toggleContextMCP(for tool: DetectedCodingTool, currentlyWired: Bool) {
        wiringMCPToolID = tool.id
        wireError = nil
        Task { @MainActor in
            defer { wiringMCPToolID = nil }
            do {
                if currentlyWired {
                    _ = try AgentAutoWirer.unwireContextMCP(toolID: tool.id)
                    wiredContextMCP.remove(tool.id)
                    if lastMCPOutcome?.toolID == tool.id {
                        lastMCPOutcome = nil
                    }
                } else {
                    guard let apiKey = AgentAutoWirer.wiredAPIKey(toolID: tool.id) else {
                        wireError = "Reconnect \(tool.name) first so Cloak can wire its API key for Context MCP."
                        return
                    }
                    let outcome = try AgentAutoWirer.wireContextMCP(
                        toolID: tool.id,
                        toolName: tool.name,
                        contextMCPURL: door.contextMCPURL,
                        apiKey: apiKey
                    )
                    wiredContextMCP.insert(tool.id)
                    lastMCPOutcome = outcome
                }
            } catch {
                wireError = "Couldn't update Context MCP for \(tool.name): \(error.localizedDescription)"
            }
        }
    }

    private func testWiredTool(_ tool: DetectedCodingTool) {
        testingToolID = tool.id
        wireError = nil
        Task { @MainActor in
            defer { testingToolID = nil }
            let wiredKey = await Task.detached(priority: .userInitiated) {
                AgentAutoWirer.wiredAPIKey(toolID: tool.id)
            }.value
            let result = await door.verifyConnection(using: wiredKey)
            toolTestResults[tool.id] = result
        }
    }

    private func toolTestLine(_ check: Door.ConnectionCheck) -> String {
        guard check.ok else { return check.summary }
        var parts = ["Working"]
        if let ms = check.latencyMs {
            parts.append("\(ms)ms")
        }
        if check.modelCount > 0 {
            parts.append("\(check.modelCount) \(check.modelCount == 1 ? "model" : "models")")
        }
        parts.append(settings.doorMaskEntities || settings.doorBlockSecrets ? "Firewall on" : "Firewall off")
        return parts.joined(separator: " · ")
    }

    private func openPendingRequestIfNeeded() {
        guard let targetID = pendingInspectRequestID else { return }
        pendingInspectRequestID = nil
        guard let request = door.requests.first(where: { $0.id == targetID }) else { return }
        if let receipt = request.sentReceipt {
            inspectingReceipt = receipt
        } else if !request.messages.isEmpty {
            openedTexts = request.id
        }
    }

    // MARK: - Default Route Rows (nested inside Card 1)

    @ViewBuilder
    private var defaultDestinationRows: some View {
        let allowedRails = DoorPayment.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
        SettingsMenuRow("Default route", value: settings.doorPayment.title, selection: $settings.doorPayment) {
            ForEach(allowedRails) { rail in
                Text(rail.title).tag(rail)
            }
        }
        if settings.securityProfile != .privateCloud {
            Label(
                "\(settings.securityProfile.title) limits apps to \(allowedRails.map(\.shortTitle).joined(separator: " & ")).",
                systemImage: settings.securityProfile.symbol
            )
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
        DisclosureGroup("Model Options", isExpanded: $showDefaultRouteOptions) {
            LabeledContent {
                TextField("Default model", text: $settings.doorModel, prompt: Text("Auto"))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .font(.callout.monospaced())
                    .frame(maxWidth: 220)
            } label: {
                HStack(spacing: 2) {
                    Text("Default model")
                    InfoButton(
                        "About Default Model",
                        note: "The model apps use when they don't name one. Leave blank for Auto."
                    )
                }
            }
            if settings.securityProfile == .privateCloud {
                LabeledContent {
                    Toggle("Backup provider", isOn: $settings.smartAutoFailover)
                        .toggleStyle(.switch)
                        .labelsHidden()
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Backup provider")
                        Text("If a cloud provider is busy, offline or out of funds, Cloak tries the next. Local stays on this Mac; caps still apply.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
    }

    // MARK: - 4. Activity & Receipts

    @ViewBuilder
    private var activitySection: some View {
        Section {
            if door.requests.isEmpty {
                Text("Nothing sent yet.")
                    .foregroundStyle(.secondary)
            } else {
                TimelineView(.everyMinute) { context in
                    let summary = summary(at: context.date)
                    LabeledContent("24 hours") {
                        Text(summary.joined(separator: " · "))
                            .accessibilityLabel(summary.joined(separator: ", "))
                    }
                }
                ForEach(door.requests.prefix(Door.latest)) { request in
                    let openAction: (() -> Void)? = {
                        if let receipt = request.sentReceipt {
                            return { inspectingReceipt = receipt }
                        }
                        if !request.messages.isEmpty {
                            return { openedTexts = request.id }
                        }
                        return nil
                    }()
                    RequestRow(
                        request: request,
                        sender: door.sender(of: request),
                        hasCloudReceipt: request.sentReceipt != nil,
                        open: openAction)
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
        let answered = Double(finished.count { $0.stage == .answered }) / Double(finished.count)
        return [count, "\(answered.formatted(.percent.precision(.fractionLength(0)).rounded(rule: .down))) answered"]
    }
}
