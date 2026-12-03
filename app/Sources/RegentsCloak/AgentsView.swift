import AppKit
import CloakChat
import CloakDoor
import CloakSupervisor
import SwiftUI

/// Connected Apps: per-app destinations, spending limits, scoped pause, and
/// inspectable request history (`App → Model/provider → Spending → Activity`).
/// Endpoint URLs, headers, protocol notes, and shell snippets live inside
/// **Connect an app…** and **Advanced & Connection Details**.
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
    /// Optional request ID deep-linked from MenuPanel's Live AI Traffic feed.
    @Binding var pendingInspectRequestID: UUID?

    @State private var showingAddApp = false
    /// App currently being edited in the per-app rules sheet.
    @State private var configuringAppID: UUID?
    @State private var removing: AgentApp?
    /// Cloud request currently inspected in the unified "What Cloak sent" sheet.
    @State private var inspectingReceipt: SentCloudReceipt?
    /// Local / non-receipt request whose written/sent texts are open.
    @State private var openedTexts: AgentRequest.ID?
    @State private var checkingConnection = false
    @State private var connectionCheck: Door.ConnectionCheck?
    @State private var showAdvancedDetails = false
    @State private var showDefaultRouteOptions = false
    @State private var showMoreSpendLimits = false
    @State private var showCustomFirewallRules = false
    @State private var showNeuralPIIFailurePolicy = false
    @State private var detectedTools: [DetectedCodingTool] = []
    private struct WiredTool: Sendable {
        let registeredID: UUID?
    }
    @State private var wiredTools: [String: WiredTool] = [:]
    @State private var wiringToolID: String?
    @State private var testingToolID: String?
    @State private var toolTestResults: [String: Door.ConnectionCheck] = [:]
    @State private var lastWireOutcome: AgentAutoWirer.WireOutcome?
    @State private var wireError: String?

    private var anyAppUsesNoVMRail: Bool {
        let isNoVM: (Door.MacRoute) -> Bool = { route in
            guard AppSettings.doorRouteRefusal(for: route, in: .standard) == nil else { return false }
            switch route {
            case .local: return true
            case .near: return !settings.nearTor
            case .venice: return !settings.tokenTor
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
            // Card 1 — Apps on this Mac (Status, 1-Click Detected Tools, Connected Apps & Default Route)
            appsOnThisMacSection(line: line, snapshot: snapshot, dailyLimit: dailyLimit)

            // Card 2 — Cloak Firewall (Level preset, Private words, Daily spend cap & Customize rules)
            cloakFirewallSection(snapshot: snapshot)

            // Card 3 — Recent Activity ("What Cloak blocked or sent")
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
            "Remove \(removing?.name ?? "")?",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing
        ) { app in
            Button("Remove", role: .destructive) { door.remove(app.id) }
        } message: { _ in
            Text("Its API key stops working at once.")
        }
    }

    // MARK: - Card 1: Apps on this Mac

    @ViewBuilder
    private func appsOnThisMacSection(line: DoorLine, snapshot: SpendSnapshot, dailyLimit: UInt64?) -> some View {
        Section {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: settings.doorPaused ? "pause.circle.fill" : (line == .open ? "checkmark.circle.fill" : "circle.dashed"))
                    .font(.title3)
                    .foregroundStyle(settings.doorPaused ? .orange : (line == .open ? .green : .secondary))
                    .padding(.top, 1)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 8) {
                        Text(settings.doorPaused ? "Connected apps paused" : statusTitle(for: line))
                            .font(.callout.weight(.semibold))
                        if snapshot.spentTodayMicroUSD > 0 || snapshot.reservedMicroUSD > 0 || settings.spendGuardEnabled {
                            Text(
                                SpendSnapshot.formatTodayLine(
                                    spentMicroUSD: snapshot.spentTodayMicroUSD,
                                    limitMicroUSD: dailyLimit,
                                    pendingMicroUSD: snapshot.reservedMicroUSD)
                            )
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                        }
                    }
                    Text(
                        settings.doorPaused
                            ? "New and queued requests through Cloak are blocked. Local chat stays ready."
                            : "Stops new requests through Cloak and cancels queued requests. Controls traffic routed through Cloak."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Button(settings.doorPaused ? "Resume" : "Pause apps") {
                    settings.doorPaused.toggle()
                }
                .controlSize(.small)
            }
            .padding(.vertical, 2)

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
                    StartRow(supervisor: supervisor, download: download, showDetails: showDetails)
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

            if !detectedTools.isEmpty {
                detectedToolsRows
            }

            if door.apps.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("No custom apps connected yet.")
                        .font(.callout.weight(.medium))
                    Text("Use 1-Click Connect above or add a scoped key for any OpenAI/Anthropic coding agent or script.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 2)
            } else {
                ForEach(door.apps) { app in
                    let effectiveRoute = door.effectiveRoute(for: app)
                    let projectName = app.policy.projectID.flatMap { pid in
                        settings.projectProfiles.first { $0.id == pid }?.name
                    }
                    AppRow(
                        app: app,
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

            defaultDestinationRows
        } header: {
            HStack {
                Text("Apps on this Mac")
                Spacer()
                Button {
                    showingAddApp = true
                } label: {
                    Label("Connect an app…", systemImage: "plus")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.borderless)
            }
        } footer: {
            Text("1-Click Connect creates a scoped Cloak key and backs up existing settings before editing so Disconnect restores them cleanly. Per-app Rules override the default route.")
        }
    }

    private func statusTitle(for line: DoorLine) -> String {
        switch line {
        case .open: "Connected apps ready"
        case .opening: "Opening local gateway…"
        case .stopped: "Tor required for current cloud routes"
        case .refused: "Local gateway couldn't open"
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
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: isWired ? "checkmark.shield.fill" : "terminal")
                        .font(.callout)
                        .foregroundStyle(isWired ? Color.green : Color.secondary)
                        .frame(width: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(tool.name)
                                .font(.callout.weight(.medium))
                            if isWired {
                                Text("Wired")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.green)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .background(Color.green.opacity(0.14), in: Capsule())
                            }
                        }
                        Text(tool.path)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    Spacer(minLength: 8)
                    if isWired {
                        if let id = wiring?.registeredID, let app = door.apps.first(where: { $0.id == id }) {
                            PinAppButton(app: app) {
                                door.updateAppPolicy(id) { $0.pinnedToMenuBar.toggle() }
                            }
                        }
                        Button(isTesting ? "Testing…" : "Test") {
                            testWiredTool(tool)
                        }
                        .controlSize(.small)
                        .disabled(isBusy || isTesting)
                        .tip("Verify live localhost auth, latency, and Cloak Firewall status without spending cloud tokens.")
                        Button("Disconnect") {
                            disconnectTool(tool)
                        }
                        .controlSize(.small)
                        .disabled(isBusy || isTesting)
                    } else {
                        Button(isBusy ? "Connecting…" : "Connect 1-Click") {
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
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                        .font(.caption)
                    Text(outcome.summary)
                        .font(.caption)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let hint = outcome.launchHint {
                    HStack(spacing: 8) {
                        Text(hint)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                        Spacer(minLength: 4)
                        Button("Copy") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(hint, forType: .string)
                        }
                        .controlSize(.mini)
                    }
                }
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
        let registeredApps = door.apps
        let (tools, wired) = await Task.detached(priority: .utility) {
            let found = LocalToolDetector.detectInstalled()
            var connections: [String: WiredTool] = [:]
            for tool in found {
                if AgentAutoWirer.isWired(toolID: tool.id, baseURL: baseURL, openAIBaseURL: openAIBaseURL) {
                    let registeredID = AgentAutoWirer.wiredAPIKey(toolID: tool.id).flatMap { key in
                        registeredApps.first { $0.matches(apiKey: key) }?.id
                    }
                    connections[tool.id] = WiredTool(registeredID: registeredID)
                }
            }
            return (found, connections)
        }.value
        detectedTools = tools
        wiredTools = wired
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
                toolTestResults.removeValue(forKey: tool.id)
                if lastWireOutcome?.toolID == tool.id {
                    lastWireOutcome = nil
                }
            } catch {
                wireError = "Couldn't restore \(tool.name) config: \(error.localizedDescription)"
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
        var parts = ["200 OK"]
        if let ms = check.latencyMs {
            parts.append("\(ms)ms")
        }
        if check.modelCount > 0 {
            parts.append("\(check.modelCount) \(check.modelCount == 1 ? "model" : "models")")
        }
        if settings.doorMaskEntities {
            parts.append("Redaction ON")
        } else if settings.doorBlockSecrets {
            parts.append("Secret Guard ON")
        } else {
            parts.append("Privacy Shield off")
        }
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
        LabeledContent("Default route") {
            let allowedRails = DoorPayment.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
            Picker("Default route", selection: $settings.doorPayment) {
                ForEach(allowedRails) { rail in
                    Text(rail.title).tag(rail)
                }
            }
            .labelsHidden()
            .frame(maxWidth: 260)
        }
        if settings.securityProfile != .privateCloud {
            Label(
                "Allowed connections (\(settings.securityProfile.shortTitle)) restricts apps to \(DoorPayment.allCases.filter { $0.isAllowed(in: settings.securityProfile) }.map(\.shortTitle).joined(separator: " & ")).",
                systemImage: settings.securityProfile.symbol
            )
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
        DisclosureGroup("Default model & auto-failover", isExpanded: $showDefaultRouteOptions) {
            LabeledContent {
                TextField("Default model override", text: $settings.doorModel, prompt: Text("Auto"))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .font(.callout.monospaced())
                    .frame(maxWidth: 220)
            } label: {
                HStack(spacing: 2) {
                    Text("Default model")
                    InfoButton(
                        "About Default Model",
                        note: "Optional fallback provider model ID for apps that do not set their own model override. Leave blank for Auto."
                    )
                }
            }
            if settings.securityProfile == .privateCloud {
                LabeledContent {
                    Toggle("Auto-failover across Private Cloud rails", isOn: $settings.smartAutoFailover)
                        .toggleStyle(.switch)
                        .labelsHidden()
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Smart Private Cloud failover")
                        Text("If the primary cloud provider is rate-limited, offline, or depleted, try the next healthy Private Cloud rail. Never leaves Local ($0) or bypasses spend caps.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
    }

    // MARK: - Card 2: Cloak Firewall (Level Preset, Private Words, Daily Cap & Customize)

    @ViewBuilder
    private func cloakFirewallSection(snapshot: SpendSnapshot) -> some View {
        let firewall = settings.firewallLevel
        let customNotes = firewall == .custom ? FirewallLevel.customHighlights(from: settings.firewallSnapshot) : []
        let neural = NeuralPIIManager.shared
        let dailyLimit = ArcUSDC.parseUSD(settings.spendDailyLimitUSD)?.microUnits ?? SpendPolicy.defaultDailyLimitMicroUSD
        let monthlyTrimmed = settings.spendMonthlyLimitUSD.trimmingCharacters(in: .whitespacesAndNewlines)
        let monthlyLimit: UInt64? = monthlyTrimmed.isEmpty ? nil : ArcUSDC.parseUSD(monthlyTrimmed)?.microUnits
        let monthlyValid = monthlyTrimmed.isEmpty || monthlyLimit != nil
        let perCallValid = ArcUSDC.parseUSD(settings.spendPerCallLimitUSD) != nil
        let dailyValid = ArcUSDC.parseUSD(settings.spendDailyLimitUSD) != nil

        Section {
            if let corruption = snapshot.corruption {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                        VStack(alignment: .leading, spacing: 3) {
                            Text("Spending Ledger Quarantined")
                                .font(.callout.weight(.semibold))
                            Text(
                                "Cloak could not verify your local spending history (\(corruption.reason)). "
                                    + (corruption.quarantinedFile.map { "The unreadable file was preserved at \($0.lastPathComponent). " } ?? "")
                                    + "Paid cloud requests stay blocked until you reset the ledger."
                            )
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    HStack(spacing: 8) {
                        if let backup = corruption.quarantinedFile {
                            Button("Reveal Backup") {
                                NSWorkspace.shared.activateFileViewerSelecting([backup])
                            }
                            .controlSize(.small)
                        }
                        Button("Reset Ledger & Resume") {
                            Task { await door.recoverCorruptSpendLedger() }
                        }
                        .controlSize(.small)
                        .buttonStyle(.borderedProminent)
                    }
                }
                .padding(10)
                .background(.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
            }

            // 1. Firewall Level (Standard / Strict / Paranoid / Custom)
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Picker(
                        "Firewall level",
                        selection: Binding<FirewallPreset?>(
                            get: { firewall.preset },
                            set: { picked in
                                if let picked {
                                    settings.applyFirewallPreset(picked)
                                }
                            }
                        )
                    ) {
                        ForEach(FirewallPreset.allCases) { preset in
                            Text(preset.title).tag(Optional(preset))
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    if firewall == .custom {
                        Text("Custom")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.orange)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.orange.opacity(0.14), in: Capsule())
                        Button("Reset") {
                            settings.applyFirewallPreset(.standard)
                        }
                        .controlSize(.small)
                    }
                }
                Text(firewall.summary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if !customNotes.isEmpty {
                    Label(customNotes.joined(separator: " · "), systemImage: "slider.horizontal.3")
                        .font(.caption)
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if (firewall == .strict || firewall == .paranoid) && !settings.doorNeuralPII && !neural.isInstalledOnDisk {
                    HStack(spacing: 8) {
                        Label("Optional: add on-device Neural PII (\(neural.formattedSize)) to catch unfamiliar person/org names.", systemImage: "cpu")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Download") {
                            settings.doorNeuralPII = true
                            neural.downloadAndLoad()
                        }
                        .controlSize(.mini)
                    }
                }
            }
            .padding(.vertical, 2)

            // 2. Private Words (always 1 click away)
            LabeledContent {
                TextField(
                    "Private words",
                    text: $settings.doorPrivateTerms,
                    prompt: Text("e.g. Acme Labs, cedar-relay, alice.eth"))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .font(.callout)
                    .frame(maxWidth: 280)
            } label: {
                HStack(spacing: 2) {
                    Text("Private words")
                    InfoButton(
                        "About Private Words",
                        note: "Comma-separated names, companies, or private repo slugs automatically replaced with placeholders before anything leaves your Mac."
                    )
                }
            }
            if let project = settings.activeProjectProfile, !project.parsedPrivateTerms.isEmpty {
                let count = project.parsedPrivateTerms.count
                Label(
                    "Active project “\(project.name)” adds \(count) private \(count == 1 ? "word" : "words") automatically.",
                    systemImage: "folder.badge.gearshape"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }

            // 3. Single Daily Spend Cap (Monthly, per-call, networks & receipts collapsed underneath)
            LabeledContent {
                HStack(spacing: 8) {
                    if settings.spendGuardEnabled {
                        HStack(spacing: 4) {
                            Text("$")
                                .foregroundStyle(.secondary)
                            TextField("Daily cap", text: $settings.spendDailyLimitUSD, prompt: Text("5.00"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 82)
                            Text("/ day")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            if !dailyValid {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.orange)
                                    .tip("Enter a valid USD amount like 5.00")
                            }
                        }
                    }
                    Toggle("Daily spend cap", isOn: $settings.spendGuardEnabled)
                        .toggleStyle(.switch)
                        .labelsHidden()
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Daily spend cap")
                    Text(
                        snapshot.corruption != nil
                            ? "Blocked · ledger quarantined"
                            : "Today: " + SpendSnapshot.formatTodayLine(
                                spentMicroUSD: snapshot.spentTodayMicroUSD,
                                limitMicroUSD: settings.spendGuardEnabled ? dailyLimit : nil,
                                pendingMicroUSD: snapshot.reservedMicroUSD)
                    )
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(snapshot.corruption != nil ? Color.orange : Color.secondary)
                }
            }

            DisclosureGroup(
                "More limits & receipts",
                isExpanded: Binding(
                    get: { showMoreSpendLimits || !monthlyValid || !perCallValid },
                    set: { showMoreSpendLimits = $0 }
                )
            ) {
                LabeledContent("This month") {
                    if snapshot.corruption != nil {
                        Text("Blocked · ledger quarantined")
                            .font(.callout.weight(.medium))
                            .foregroundStyle(.orange)
                    } else {
                        Text(
                            SpendSnapshot.formatMonthLine(
                                spentMicroUSD: snapshot.spentThisMonthMicroUSD,
                                limitMicroUSD: settings.spendGuardEnabled ? monthlyLimit : nil,
                                pendingMicroUSD: snapshot.reservedThisMonthMicroUSD)
                        )
                        .font(.callout.monospacedDigit())
                        .foregroundStyle(.secondary)
                    }
                }
                if settings.spendGuardEnabled {
                    LabeledContent("Monthly cap (USD)") {
                        HStack(spacing: 6) {
                            Text("$")
                                .foregroundStyle(.secondary)
                            TextField("Monthly cap", text: $settings.spendMonthlyLimitUSD, prompt: Text("50.00"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 96)
                            if !monthlyValid {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.orange)
                                    .tip("Enter a valid USD amount like 50.00, or leave blank for no monthly cap")
                            }
                        }
                    }
                    LabeledContent("Max per request (USD)") {
                        HStack(spacing: 6) {
                            Text("$")
                                .foregroundStyle(.secondary)
                            TextField("Max per request", text: $settings.spendPerCallLimitUSD, prompt: Text("0.50"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 96)
                            if !perCallValid {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.orange)
                                    .tip("Enter a valid USD amount like 0.50")
                            }
                        }
                    }
                    LabeledContent {
                        HStack(spacing: 6) {
                            ForEach(PaymentNetwork.all) { net in
                                let allowed = settings.spendAllowedNetworks.contains(net.id)
                                Button {
                                    var next = settings.spendAllowedNetworks
                                    if allowed { next.remove(net.id) } else { next.insert(net.id) }
                                    settings.spendAllowedNetworks = next
                                } label: {
                                    Text(net.name)
                                        .font(.caption.weight(.medium))
                                        .padding(.horizontal, 9)
                                        .padding(.vertical, 4)
                                        .background(
                                            Capsule().fill(allowed ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05))
                                        )
                                        .overlay(
                                            Capsule().strokeBorder(
                                                allowed ? Color.accentColor.opacity(0.6) : Color.primary.opacity(0.12),
                                                lineWidth: 0.75)
                                        )
                                        .foregroundStyle(allowed ? Color.primary : Color.secondary)
                                }
                                .buttonStyle(.plain)
                                .tip("\(net.name) (chain \(net.chainID)\(net.circleDomain.map { ", Circle domain \($0)" } ?? "")): \(net.roleSummary)")
                            }
                        }
                    } label: {
                        HStack(spacing: 2) {
                            Text("Allowed networks")
                            InfoButton(
                                "About Payment Networks",
                                note: "Ethereum (1), Base (8453), Tempo (4217), and Arc (5042). Arc uses USDC gas with public settlement (not anonymous)."
                            )
                        }
                    }
                }
                if settings.securityProfile.allowsAnyCloud {
                    LabeledContent("Funds") {
                        Button("Manage Funds…", action: showFunds)
                    }
                }
                if !snapshot.recentReceipts.isEmpty {
                    ForEach(snapshot.recentReceipts.prefix(5)) { receipt in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(receipt.service)
                                    .fontWeight(.medium)
                                Text("\(PaymentNetwork.network(for: receipt.network).name) · \(receipt.asset) · \(receipt.leavesThisMac)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            VStack(alignment: .trailing, spacing: 2) {
                                let micro = receipt.actualChargeMicroUSD ?? receipt.authorizedMaxMicroUSD
                                Text(ArcUSDC(microUnits: micro).formattedUSD)
                                    .font(.callout.monospacedDigit())
                                Text(receipt.status == .reserved ? "Pending" : receipt.status.rawValue.capitalized)
                                    .font(.caption)
                                    .foregroundStyle(
                                        receipt.status == .settled
                                            ? Color.green
                                            : (receipt.status == .ambiguous || receipt.status == .reserved ? Color.orange : Color.secondary))
                            }
                        }
                    }
                    HStack {
                        Spacer()
                        Button("Clear Receipts") {
                            Task { await door.clearSpendReceipts() }
                        }
                        .buttonStyle(.borderless)
                        .font(.caption)
                    }
                }
            }

            // 4. All granular privacy/transport toggles consolidated in ONE Customize disclosure
            DisclosureGroup("Customize firewall rules", isExpanded: $showCustomFirewallRules) {
                customizeFirewallRulesRows
            }
        } header: {
            Text("Cloak Firewall")
        } footer: {
            Text("Cloak Firewall protects your chats, coding agents, MCP tools, and Git commits — blocking secrets and scrubbing private details before anything leaves your Mac. Your local files and notes never leave this Mac.")
        }
    }

    // MARK: - 4. Activity & "What Cloak sent"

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
                InfoButton("About Activity", note: "Kept in memory only, and gone when Cloak quits. Click any cloud request to inspect What Cloak sent.")
            }
        }
    }

    // MARK: - Customize Firewall Rules (collapsed inside Card 2)

    @ViewBuilder
    private var customizeFirewallRulesRows: some View {
        LabeledContent {
            Toggle("Block secrets", isOn: $settings.doorBlockSecrets)
                .toggleStyle(.switch)
                .labelsHidden()
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 2) {
                    Text("Block secrets")
                    InfoButton(
                        "About Block secrets",
                        hint: "Stops a request when Cloak detects a credential or recovery phrase."
                    ) {
                        BulletNote(
                            "Block secrets",
                            bullets: [
                                "Checks messages, system prompts, tool definitions, and tool results locally before sending or paying.",
                                "Blocks PEM private keys, AWS/OpenAI/Anthropic/GitHub/Stripe/Slack tokens, JWTs, wallet private keys, and .env secrets before dispatch.",
                                "Secrets are never logged, persisted, or restored in replies.",
                            ])
                    }
                }
                Text("Stops a request when Cloak detects a credential or recovery phrase.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        if settings.doorBlockSecrets {
            LabeledContent {
                HStack(spacing: 8) {
                    Button("Preview Alert") {
                        PrivacyTripwireHUDController.shared.preview()
                    }
                    .controlSize(.small)
                    Toggle("Interactive alert banner", isOn: $settings.doorTripwireHUD)
                        .toggleStyle(.switch)
                        .labelsHidden()
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Interactive alert banner")
                    Text("Shows a brief floating banner (Block, Scrub & Send, or Reroute Local) when a secret is caught. Automatically blocks on timeout.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        LabeledContent {
            Toggle("Replace personal details", isOn: $settings.doorMaskEntities)
                .toggleStyle(.switch)
                .labelsHidden()
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 2) {
                    Text("Replace personal details")
                    InfoButton(
                        "About Replace personal details",
                        hint: "Replaces detected details and your private words with placeholders."
                    ) {
                        BulletNote(
                            "Replace personal details",
                            bullets: [
                                "Replaces emails, Ethereum addresses, ENS names, /Users/... paths, non-loopback IPs, optional neural PII detections, and your Private words with placeholders ([PERSON_1], [ORG_1], [PATH_1]).",
                                "Alias maps stay strictly in memory and are wiped when a conversation ends or Cloak stops.",
                                "Restores recognized placeholders in replies you see; secret values and tool-call arguments are never restored.",
                            ])
                    }
                }
                Text("Replaces detected emails, addresses, paths, and your private words with placeholders.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        if settings.doorMaskEntities {
            neuralPIIRow
        }
        LabeledContent {
            Picker("Rewrite wording", selection: $settings.promptRewriting) {
                ForEach(PromptRewriting.allCases.filter { !settings.securityProfile.enforcesPromptRewriting || $0 != .off }) {
                    Text($0.title).tag($0)
                }
            }
            .labelsHidden()
            .frame(maxWidth: 200)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Rewrite wording")
                Text(
                    settings.securityProfile.enforcesPromptRewriting
                        ? "Locked ON under zkAPI only. Rephrases prompts locally to reduce stylometric fingerprints."
                        : "Rephrases prompts locally while preserving code, paths, URLs, and meaning."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        }
        if settings.securityProfile.allowsAnyCloud {
            LabeledContent {
                Toggle("Route Boundless & Venice through Tor", isOn: $settings.tokenTor)
                    .toggleStyle(.switch)
                    .labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Tor for Boundless & Venice")
                    Text("Hides your IP from Boundless and Venice (off uses faster direct HTTPS).")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                Toggle("Route NEAR through Tor", isOn: $settings.nearTor)
                    .toggleStyle(.switch)
                    .labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Tor for NEAR AI")
                    Text("Hides your IP from NEAR and Intel attestation servers (~30s hardware check).")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                Toggle("Require NEAR response signature", isOn: $settings.nearRequireSignature)
                    .toggleStyle(.switch)
                    .labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Require NEAR response signature")
                    Text("Fail closed if NEAR omits an Ed25519 signature (tampered signatures are always rejected).")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                Toggle("Cover traffic", isOn: $settings.cover)
                    .toggleStyle(.switch)
                    .labelsHidden()
                    .disabled(settings.securityProfile.enforcesTorAndCover)
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Cover traffic")
                    Text(
                        settings.securityProfile.enforcesTorAndCover
                            ? "Locked ON under zkAPI only. Fetches random public pages over Tor to blur prompt timing."
                            : "Periodically fetches random public pages over Tor while Cloak runs."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
            }
        }
        LabeledContent {
            Toggle("Clipboard Secret Guard", isOn: $settings.clipboardSecretGuard)
                .toggleStyle(.switch)
                .labelsHidden()
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Clipboard Secret Guard")
                Text("Watches locally for newly copied API keys or private keys (skipping password managers) and offers 1-click Scrub or Clear.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        LabeledContent {
            Text(settings.doorMaskEntities ? "Active for displayed replies" : "Off")
                .font(.callout)
                .foregroundStyle(settings.doorMaskEntities ? .green : .secondary)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Restore names in replies")
                Text("Restores recognized placeholders in replies you see. Secret values and tool-call arguments are never restored.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    // MARK: - 6. Advanced & Connection Details (URLs, headers, compatibility, port)

    @ViewBuilder
    private func advancedConnectionSection(line: DoorLine) -> some View {
        let claudeBullets = [
            "Serves /v1/messages (including ?beta=true) and local /v1/messages/count_tokens on localhost only.",
            "Translates Anthropic system, text, base64 images, tool_use, and tool_result blocks while rewriting only your prompts on-device.",
            "Unknown Claude model aliases automatically map to the app's configured destination default model (or model override).",
            "Run: ANTHROPIC_BASE_URL=\(door.baseURL) ANTHROPIC_API_KEY=<key> CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude",
        ]
        Section {
            DisclosureGroup("Connection URLs, compatibility & diagnostics", isExpanded: $showAdvancedDetails) {
                LabeledContent {
                    Copyable(text: door.address)
                } label: {
                    HStack(spacing: 2) {
                        Text("OpenAI Base URL")
                        InfoButton(
                            "About OpenAI Base URL",
                            hint: "OpenAI-compatible local endpoint on 127.0.0.1 only."
                        ) {
                            BulletNote(
                                "OpenAI-Compatible Endpoint",
                                bullets: [
                                    "Serves /v1/chat/completions and /v1/models on localhost only.",
                                    "Rewrites user messages only (system, assistant, and tool payloads pass unchanged); up to 4,096 messages / 8 MiB rewritten.",
                                    "Accepts stream: true, waits for the complete answer, and returns it as a single SSE chunk + [DONE].",
                                    "Accepts Authorization: Bearer <key> or x-api-key: <key>.",
                                ])
                        }
                    }
                }
                LabeledContent {
                    Copyable(text: door.baseURL)
                } label: {
                    HStack(spacing: 2) {
                        Text("Claude Code URL")
                        InfoButton(
                            "About Claude Code Compatibility",
                            hint: "Anthropic Messages API endpoint for Claude Code (ANTHROPIC_BASE_URL)."
                        ) {
                            BulletNote("Claude Code / Anthropic Messages API", bullets: claudeBullets)
                        }
                    }
                }
                LabeledContent("Local Gateway") {
                    HStack(spacing: 10) {
                        switch line {
                        case .open:
                            Label("Open on 127.0.0.1:\(String(door.port))", systemImage: "circle.fill")
                                .foregroundStyle(.green)
                            Button {
                                checkingConnection = true
                                connectionCheck = nil
                                Task {
                                    let result = await door.verifyConnection()
                                    connectionCheck = result
                                    checkingConnection = false
                                }
                            } label: {
                                if checkingConnection {
                                    HStack(spacing: 4) {
                                        ProgressView()
                                            .controlSize(.mini)
                                        Text("Testing…")
                                    }
                                } else {
                                    Text("Test Connection")
                                }
                            }
                            .disabled(checkingConnection)
                        case .stopped:
                            Text("Closed")
                                .foregroundStyle(.secondary)
                        case .opening:
                            HStack(spacing: 4) {
                                ProgressView()
                                    .controlSize(.mini)
                                Text("Opening")
                            }
                            .foregroundStyle(.secondary)
                        case .refused:
                            Label("Can't open", systemImage: "exclamationmark.triangle.fill")
                                .symbolRenderingMode(.multicolor)
                        }
                    }
                }
                if let check = connectionCheck {
                    HStack(spacing: 6) {
                        Image(systemName: check.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                            .foregroundStyle(check.ok ? .green : .orange)
                        Text(check.summary)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                }
                LabeledContent("Port") {
                    Button("Change Port in Advanced…", action: showDoorSettings)
                }
                LabeledContent {
                    Copyable(
                        text: settings.firewallLevel.mcpDefaultReadOnly
                            ? "cloak mcp-proxy --read-only -- <mcp-server-command>"
                            : "cloak mcp-proxy -- <mcp-server-command>"
                    )
                } label: {
                    HStack(spacing: 2) {
                        Text("MCP Privacy Firewall")
                        InfoButton(
                            "About MCP Privacy Firewall",
                            hint: "Wrap any stdio MCP server behind Cloak's local secret tripwire and read-only tool policy."
                        ) {
                            BulletNote(
                                "Local Stdio MCP Firewall (cloak mcp-proxy)",
                                bullets: [
                                    "Sits between Claude Code, Codex, Grok Build, Prime Agent, Goose, or Zed and any local stdio MCP server.",
                                    "Hard-blocks secrets/keys in outbound tools/call arguments (-32001) and scrubs secrets out of untrusted tool responses.",
                                    "Supports --read-only, --allow-tools, --deny-tools, --mask-entities, and owner-only redacted audit logs (mcp-audit.jsonl).",
                                    "Run `cloak mcp-proxy --print-config --read-only -- npx -y <server>` for a drop-in JSON snippet.",
                                ])
                        }
                    }
                }
                LabeledContent {
                    Copyable(text: "cloak scrub --install-hook")
                } label: {
                    HStack(spacing: 2) {
                        Text("Git Pre-Commit Check")
                        InfoButton(
                            "About cloak scrub",
                            hint: "Use Cloak's Privacy Shield directly on the terminal or as a Git pre-commit hook."
                        ) {
                            BulletNote(
                                "Terminal Secret Scanner (cloak scrub)",
                                bullets: [
                                    "Run `cloak scrub --install-hook` inside any Git repo to block accidental secret commits before they leave your Mac.",
                                    "Run `cloak scrub --check <files...>` or `cloak scrub --staged` (exits 2 on secret hit without echoing raw secrets).",
                                    "Pipe text through `cloak scrub --mask-entities` to scrub secrets and private terms offline.",
                                ])
                        }
                    }
                }
            }
        } header: {
            Text("Advanced & Connection Details")
        }
    }

    @ViewBuilder
    private var neuralPIIRow: some View {
        let neural = NeuralPIIManager.shared
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent {
                Toggle(
                    "Neural PII Detector",
                    isOn: Binding(
                        get: { settings.doorNeuralPII },
                        set: { enabled in
                            settings.doorNeuralPII = enabled
                            if enabled {
                                if neural.isInstalledOnDisk {
                                    neural.refreshInstallState(loadIfPresent: true)
                                } else {
                                    neural.downloadAndLoad()
                                }
                            } else {
                                neural.unloadModel()
                            }
                        })
                )
                .toggleStyle(.switch)
                .labelsHidden()
            } label: {
                HStack(spacing: 2) {
                    Text("On-device Neural PII Detector")
                    InfoButton(
                        "About On-device Neural PII Detector",
                        hint: "Runs an offline ~12 MB neural NER model on Apple Silicon CPU to redact & rehydrate people, organizations, phones, addresses, and IDs."
                    ) {
                        BulletNote(
                            "On-device Neural PII Detector (NewmeanPII)",
                            bullets: [
                                "Runs a pure-C quantized transformer (~12.1 MB, Apache-2.0) 100% locally on your Mac's CPU in ~10–15 ms — zero cloud calls, Python, or external daemons.",
                                "Automatically masks people, organizations, phone numbers, street addresses, IDs, financial accounts, and dates of birth into reversible aliases ([PERSON_1], [ORG_1], [PHONE_1], [ADDRESS_1]) before sending.",
                                "Rehydrates aliases back to original text in human-facing assistant replies while intentionally never rehydrating model-generated tool_calls arguments or blocked secrets.",
                                "Weights are downloaded explicitly on demand (SHA-256 verified) into Cloak's Application Support folder and never downloaded silently.",
                            ])
                    }
                }
            }
            HStack(spacing: 8) {
                switch neural.status {
                case .notDownloaded:
                    Text("Not downloaded (\(neural.formattedSize) · SHA-256 verified)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Download Model") {
                        settings.doorNeuralPII = true
                        neural.downloadAndLoad()
                    }
                    .controlSize(.small)
                case .installed:
                    Label(
                        "Installed on-device (\(neural.formattedSize)) — toggle on to enable",
                        systemImage: "shield"
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    Spacer()
                    Button("Remove", role: .destructive) {
                        settings.doorNeuralPII = false
                        neural.removeModel()
                    }
                    .controlSize(.small)
                case .downloading:
                    ProgressView()
                        .controlSize(.mini)
                    Text("Downloading & verifying \(neural.formattedSize) neural PII model…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                case .loading:
                    ProgressView()
                        .controlSize(.mini)
                    Text("Loading verified on-device model…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                case .ready:
                    Label(
                        settings.doorNeuralPII
                            ? "Active on-device (\(neural.formattedSize) · redacts & rehydrates prose)"
                            : "Installed on-device (\(neural.formattedSize)) — toggle on to enable",
                        systemImage: settings.doorNeuralPII ? "checkmark.shield.fill" : "shield"
                    )
                    .font(.caption)
                    .foregroundStyle(settings.doorNeuralPII ? .green : .secondary)
                    Spacer()
                    Button("Remove", role: .destructive) {
                        settings.doorNeuralPII = false
                        neural.removeModel()
                    }
                    .controlSize(.small)
                case .failed(let message):
                    Label(message, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                        .lineLimit(2)
                    Spacer()
                    Button("Retry Download") {
                        settings.doorNeuralPII = true
                        neural.downloadAndLoad()
                    }
                    .controlSize(.small)
                }
            }
            if settings.doorNeuralPII {
                DisclosureGroup(
                    "On inspection error: \(settings.doorNeuralPIIFailurePolicy == .block ? "Block (fail-closed)" : "Degraded (regex-only)")",
                    isExpanded: Binding(
                        get: { showNeuralPIIFailurePolicy || settings.doorNeuralPIIFailurePolicy != .block },
                        set: { showNeuralPIIFailurePolicy = $0 }
                    )
                ) {
                    Picker("On inspection error", selection: $settings.doorNeuralPIIFailurePolicy) {
                        Text("Block cloud sends").tag(NeuralPIIFailurePolicy.block)
                        Text("Degraded (regex-only)").tag(NeuralPIIFailurePolicy.allowDegradedRegexOnly)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .frame(maxWidth: 310)
                    Text(
                        settings.doorNeuralPIIFailurePolicy == .block
                            ? "Fail-closed (default): cloud sends are blocked if Neural PII is unloaded or fails inference."
                            : "Degraded opt-in: cloud sends continue with deterministic regex + Private words masking and are visibly tagged degraded-regex-only."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
                .padding(.top, 2)
            }
        }
        .onAppear {
            neural.refreshInstallState(loadIfPresent: settings.doorNeuralPII)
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

// MARK: - Per-App Row & Rules Sheet

private struct PinAppButton: View {
    let app: AgentApp
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Label(app.policy.pinnedToMenuBar ? "Pinned" : "Pin", systemImage: app.policy.pinnedToMenuBar ? "pin.fill" : "pin")
        }
        .controlSize(.small)
        .accessibilityLabel(app.policy.pinnedToMenuBar ? "Unpin \(app.name) from the Cloak menu" : "Pin \(app.name) to the Cloak menu")
        .tip(app.policy.pinnedToMenuBar ? "Remove this shortcut from the Cloak menu." : "Pin to the Cloak menu to switch private cloud on or off.")
        .fixedSize()
    }
}

private struct AppRow: View {
    let app: AgentApp
    let effectiveRoute: Door.MacRoute
    let usesDefaultRoute: Bool
    let spendSummary: AppSpendSummary
    let effectiveDailyLimit: UInt64?
    let projectName: String?
    let onConfigure: () -> Void
    let onTogglePin: () -> Void
    let onTogglePause: () -> Void
    let onRemove: () -> Void

    private var destinationLabel: String {
        if app.policy.localOnly { return "On this Mac only" }
        let base = effectiveRoute.shortTitle
        let modelPart = app.policy.modelOverride.map { " · \($0.split(separator: "/").last.map(String.init) ?? $0)" } ?? ""
        return usesDefaultRoute ? "\(base)\(modelPart) (default)" : "\(base)\(modelPart)"
    }

    private var spendLine: String {
        if app.policy.localOnly || (effectiveRoute == .local && app.policy.allowedAlternatives.isEmpty) {
            return "Free ($0)"
        }
        if effectiveRoute == .near && spendSummary.spentTodayMicroUSD == 0 && spendSummary.reservedMicroUSD == 0 {
            return "NEAR API key · \(Near.encryptionLabel)"
        }
        return SpendSnapshot.formatTodayLine(
            spentMicroUSD: spendSummary.spentTodayMicroUSD,
            limitMicroUSD: effectiveDailyLimit,
            pendingMicroUSD: spendSummary.reservedMicroUSD)
    }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(app.name)
                        .fontWeight(.semibold)
                    if app.policy.isPaused {
                        Text("Paused")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.orange)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(.orange.opacity(0.15), in: Capsule())
                    } else {
                        Text(destinationLabel)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(effectiveRoute.isCloud ? Color.accentColor : Color.green)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(
                                (effectiveRoute.isCloud ? Color.accentColor : Color.green).opacity(0.12),
                                in: Capsule()
                            )
                    }
                    if let projectName {
                        Text(projectName)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(Color.primary.opacity(0.06), in: Capsule())
                    }
                }
                HStack(spacing: 6) {
                    Text(spendLine)
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                    if !app.policy.localOnly && !app.policy.allowedAlternatives.isEmpty {
                        let count = app.policy.allowedAlternatives.count
                        Text("·")
                            .foregroundStyle(.tertiary)
                        Text("+\(count) fallback \(count == 1 ? "route" : "routes")")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                TimelineView(.everyMinute) { _ in
                    Text(useSummary)
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }
            }
            Spacer(minLength: 8)
            HStack(spacing: 4) {
                PinAppButton(app: app, action: onTogglePin)
                Button(app.policy.isPaused ? "Resume" : "Pause", action: onTogglePause)
                    .controlSize(.small)
                Button("Rules…", action: onConfigure)
                    .controlSize(.small)
                Button(action: onRemove) {
                    Label("Remove", systemImage: "trash")
                        .labelStyle(.iconOnly)
                        .frame(width: 24, height: 24)
                        .contentShape(.rect)
                }
                .buttonStyle(.borderless)
                .hover(Circle())
                .tip("Remove")
            }
        }
        .padding(.vertical, 2)
    }

    private var useSummary: String {
        let requests = app.requests == 1 ? "1 request" : "\(app.requests.formatted()) requests"
        let last = app.lastUsed.map { "last used \($0.formatted(.relative(presentation: .named)))" } ?? "not used yet"
        return "\(requests) · \(last)"
    }
}

/// Per-app policy editor: Run with, Model override, Allowed alternatives,
/// Daily & per-request spending limits, Project private terms, and Pause.
private struct AppPolicySheet: View {
    let app: AgentApp
    let door: Door
    let settings: AppSettings
    let spendSummary: AppSpendSummary
    let onClose: () -> Void

    @State private var localOnlyEdit: Bool?
    @State private var selectedRoute: Door.MacRoute?
    @State private var modelOverride: String
    @State private var allowedAlternatives: Set<Door.MacRoute>
    @State private var dailyLimitUSD: String
    @State private var monthlyLimitUSD: String
    @State private var perRequestLimitUSD: String
    @State private var projectID: UUID?
    @State private var isPaused: Bool

    init(
        app: AgentApp,
        door: Door,
        settings: AppSettings,
        spendSummary: AppSpendSummary,
        onClose: @escaping () -> Void
    ) {
        self.app = app
        self.door = door
        self.settings = settings
        self.spendSummary = spendSummary
        self.onClose = onClose
        _selectedRoute = State(initialValue: app.policy.route)
        _modelOverride = State(initialValue: app.policy.modelOverride ?? "")
        _allowedAlternatives = State(initialValue: Set(app.policy.allowedAlternatives))
        _dailyLimitUSD = State(
            initialValue: app.policy.dailyLimitMicroUSD.map { Self.plainUSDString($0) } ?? "")
        _monthlyLimitUSD = State(
            initialValue: app.policy.monthlyLimitMicroUSD.map { Self.plainUSDString($0) } ?? "")
        _perRequestLimitUSD = State(
            initialValue: app.policy.perRequestLimitMicroUSD.map { Self.plainUSDString($0) } ?? "")
        _projectID = State(initialValue: app.policy.projectID)
        _isPaused = State(initialValue: app.policy.isPaused)
    }

    private static func plainUSDString(_ microUSD: UInt64) -> String {
        String(format: "%.2f", Double(microUSD) / 1_000_000.0)
    }

    private var allowedRoutes: [Door.MacRoute] {
        Door.MacRoute.allCases.filter { AppSettings.doorRouteRefusal(for: $0, in: .standard) == nil }
    }

    private var effectiveRoute: Door.MacRoute {
        selectedRoute ?? settings.doorPayment.macRoute
    }

    private var parsedDaily: UInt64? {
        let trimmed = dailyLimitUSD.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return nil }
        return ArcUSDC.parseUSD(trimmed)?.microUnits
    }

    private var parsedMonthly: UInt64? {
        let trimmed = monthlyLimitUSD.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return nil }
        return ArcUSDC.parseUSD(trimmed)?.microUnits
    }

    private var parsedPerRequest: UInt64? {
        let trimmed = perRequestLimitUSD.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return nil }
        return ArcUSDC.parseUSD(trimmed)?.microUnits
    }

    private var limitsValid: Bool {
        let dailyOK = dailyLimitUSD.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || parsedDaily != nil
        let monthlyOK = monthlyLimitUSD.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || parsedMonthly != nil
        let perCallOK = perRequestLimitUSD.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || parsedPerRequest != nil
        return dailyOK && monthlyOK && perCallOK
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(app.name)
                        .font(.headline)
                    Text("Rules for requests this app sends through Cloak.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 14)

            Divider()

            Form {
                Section("Destination") {
                    Toggle("Use only the local model", isOn: Binding(
                        get: { localOnlyEdit ?? app.policy.localOnly },
                        set: { localOnlyEdit = $0 }))
                    Picker("Run with", selection: $selectedRoute) {
                        Text("Default for all apps (\(settings.doorPayment.shortTitle))").tag(Door.MacRoute?.none)
                        Divider()
                        ForEach(allowedRoutes) { route in
                            Text(route.title).tag(Door.MacRoute?.some(route))
                        }
                    }

                    LabeledContent("Model override") {
                        TextField("Model override", text: $modelOverride, prompt: Text("Auto (app's choice or default)"))
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .font(.callout.monospaced())
                            .frame(maxWidth: 240)
                    }

                    let candidateAlts = allowedRoutes.filter { $0 != effectiveRoute }
                    if !candidateAlts.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Allowed alternatives (optional)")
                                .font(.callout)
                            Text("Only used if the primary destination is unavailable before dispatch. Never overrides secret blocks or spending limits.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            HStack(spacing: 6) {
                                ForEach(candidateAlts) { alt in
                                    let on = allowedAlternatives.contains(alt)
                                    Button {
                                        if on { allowedAlternatives.remove(alt) } else { allowedAlternatives.insert(alt) }
                                    } label: {
                                        Text(alt.shortTitle)
                                            .font(.caption.weight(.medium))
                                            .padding(.horizontal, 9)
                                            .padding(.vertical, 4)
                                            .background(
                                                Capsule().fill(on ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05))
                                            )
                                            .overlay(
                                                Capsule().strokeBorder(
                                                    on ? Color.accentColor.opacity(0.6) : Color.primary.opacity(0.12),
                                                    lineWidth: 0.75)
                                            )
                                            .foregroundStyle(on ? Color.primary : Color.secondary)
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                        }
                    }
                }

                Section("Spending Limits") {
                    LabeledContent("Today") {
                        Text(
                            SpendSnapshot.formatTodayLine(
                                spentMicroUSD: spendSummary.spentTodayMicroUSD,
                                limitMicroUSD: parsedDaily,
                                pendingMicroUSD: spendSummary.reservedMicroUSD)
                        )
                        .font(.callout.monospacedDigit())
                        .foregroundStyle(.secondary)
                    }
                    LabeledContent("This month") {
                        Text(
                            SpendSnapshot.formatMonthLine(
                                spentMicroUSD: spendSummary.spentThisMonthMicroUSD,
                                limitMicroUSD: parsedMonthly,
                                pendingMicroUSD: spendSummary.reservedThisMonthMicroUSD)
                        )
                        .font(.callout.monospacedDigit())
                        .foregroundStyle(.secondary)
                    }
                    LabeledContent("Daily limit (USD)") {
                        HStack(spacing: 4) {
                            Text("$").foregroundStyle(.secondary)
                            TextField("Daily limit", text: $dailyLimitUSD, prompt: Text("Inherit global"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 120)
                        }
                    }
                    LabeledContent("Monthly limit (USD)") {
                        HStack(spacing: 4) {
                            Text("$").foregroundStyle(.secondary)
                            TextField("Monthly limit", text: $monthlyLimitUSD, prompt: Text("Inherit global"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 120)
                        }
                    }
                    LabeledContent("Per-request limit (USD)") {
                        HStack(spacing: 4) {
                            Text("$").foregroundStyle(.secondary)
                            TextField("Per-request limit", text: $perRequestLimitUSD, prompt: Text("Inherit global"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 120)
                        }
                    }
                    Text("Applies deterministically to wallet-billed cloud routes (Venice Base USDC, Boundless Tempo, zkAPI). Local runs are $0; NEAR bills your NEAR API key.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                Section("Project & Pause") {
                    Picker("Project (private terms)", selection: $projectID) {
                        Text("Use active project (global)").tag(UUID?.none)
                        ForEach(settings.projectProfiles) { profile in
                            Text(profile.name).tag(UUID?.some(profile.id))
                        }
                    }
                    Toggle(isOn: $isPaused) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Pause this app")
                            Text("Blocks new requests and cancels queued requests from \(app.name) through Cloak without pausing other apps or Local Chat.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            }
            .formStyle(.grouped)

            Divider()

            HStack {
                Button("Cancel", role: .cancel, action: onClose)
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Button("Save Rules") {
                    let orderedAlts = Door.MacRoute.allCases.filter {
                        allowedAlternatives.contains($0) && $0 != effectiveRoute
                    }
                    door.updateAppPolicy(app.id) { policy in
                        if let localOnlyEdit { policy.localOnly = localOnlyEdit }
                        policy.route = selectedRoute
                        policy.modelOverride = modelOverride.trimmingCharacters(in: .whitespacesAndNewlines)
                        policy.allowedAlternatives = orderedAlts
                        policy.dailyLimitMicroUSD = parsedDaily
                        policy.monthlyLimitMicroUSD = parsedMonthly
                        policy.perRequestLimitMicroUSD = parsedPerRequest
                        policy.projectID = projectID
                        policy.isPaused = isPaused
                    }
                    onClose()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(!limitsValid)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(width: 520, height: 560)
    }
}

// MARK: - Door State & Request Rows

private enum DoorLine: Equatable {
    case open
    case stopped
    case opening
    case refused(Door.Refusal)

    init(_ state: Door.State, running: Bool) {
        switch state {
        case .open: self = .open
        case .closed: self = running ? .opening : .stopped
        case .refused(let refusal): self = .refused(refusal)
        }
    }
}

private extension Door.Refusal {
    var words: String {
        switch self {
        case .appsUnread: "Cloak couldn't read your apps, so they can't connect."
        case .portTaken(let port): "Another app is using port \(String(port)). Choose another, or quit that app."
        case .address: "The address couldn't be opened."
        }
    }
}

extension Door {
    func sender(of request: AgentRequest) -> String {
        switch request.sender {
        case .app(let id): apps.first { $0.id == id }?.name ?? "Removed app"
        case .agent: "Cloak agent"
        }
    }
}

/// One chat request in Activity: App, Destination, Replacements, Charge/Status,
/// and click-through to "What Cloak sent" (for cloud requests) or texts (local).
private struct RequestRow: View {
    let request: AgentRequest
    let sender: String
    let hasCloudReceipt: Bool
    let open: (() -> Void)?

    var body: some View {
        TimelineView(.everyMinute) { _ in
            let when = request.started.formatted(.relative(presentation: .named))
            let words = ([stageWords] + details + [when]).joined(separator: ", ")
            if let open {
                Button(action: open) {
                    row(when: when)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 6), outset: 4)
                .accessibilityLabel(sender)
                .accessibilityValue(words)
                .accessibilityHint(hasCloudReceipt ? "Opens What Cloak sent for this request." : "Shows what the app wrote and what Cloak sent.")
            } else {
                row(when: when)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(sender)
                    .accessibilityValue(words)
            }
        }
    }

    private func row(when: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(sender)
                        .fontWeight(.medium)
                    if let destination = request.destination {
                        Text(destination)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    if hasCloudReceipt {
                        Text("What Cloak sent")
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(Color.accentColor)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(Color.accentColor.opacity(0.10), in: Capsule())
                    }
                }
                if !details.isEmpty {
                    Text(details.joined(separator: " · "))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer()
            VStack(alignment: .trailing, spacing: 2) {
                stage
                Text(when)
            }
            .font(.callout)
            .foregroundStyle(.secondary)
            if open != nil {
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.tertiary)
            }
        }
    }

    @ViewBuilder
    private var stage: some View {
        switch request.stage {
        case .rewording, .sending:
            HStack(spacing: 4) {
                ProgressView()
                    .controlSize(.mini)
                Text(stageWords)
            }
        case .answered:
            if let charge = chargeLabel {
                Text(charge)
                    .monospacedDigit()
            } else {
                Text(stageWords)
            }
        case .stopped(let words):
            Label {
                Text("Stopped")
            } icon: {
                Image(systemName: "exclamationmark.circle.fill")
                    .foregroundStyle(.orange)
            }
            .tip(words)
        case .left(let paid):
            Label {
                Text("Disconnected")
            } icon: {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(paid ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
            }
            .tip(Self.left(paid: paid))
        }
    }

    private var chargeLabel: String? {
        if let charged = request.chargedMicroUSD {
            let formatted = ArcUSDC(microUnits: charged).formattedUSD
            return request.spendStatus == .ambiguous ? "\(formatted)?" : formatted
        }
        if request.spendStatus == .reserved, let reserved = request.reservedMicroUSD {
            return "\(ArcUSDC(microUnits: reserved).formattedUSD) pending"
        }
        if request.route == .local {
            return "$0"
        }
        return nil
    }

    private var stageWords: String {
        switch request.stage {
        case .rewording: "Preparing"
        case .sending: "Sending"
        case .answered: "Answered"
        case .stopped(let words): "Stopped: \(words)"
        case .left(let paid): "Disconnected: \(Self.left(paid: paid))"
        }
    }

    private static func left(paid: Bool) -> String {
        paid
            ? "The app disconnected after this was sent. It was paid for, and the answer went unread."
            : "The app disconnected before this was sent. Nothing was paid."
    }

    private var details: [String] {
        var items = [String]()
        if request.destination == nil, let model = request.model { items.append(model) }
        if let shielded = request.shielded, shielded > 0 {
            items.append(CloudRequestInspector.replacementSummary(count: shielded))
        }
        if request.restoredPlaceholderCount > 0 {
            items.append("Names restored")
        }
        if let reworded = request.reworded, reworded > 0 {
            items.append(reworded == 1 ? "1 message rewritten" : "\(reworded.formatted()) messages rewritten")
        }
        if let blocked = request.blockedSecret, !blocked.isEmpty {
            items.append("Secret blocked")
        }
        if let degraded = request.privacyDegraded, !degraded.isEmpty {
            if case .stopped = request.stage {
                items.append("Neural PII blocked")
            } else {
                items.append("Degraded (regex-only)")
            }
        }
        if let project = request.projectName {
            items.append(project)
        }
        if let took = request.took {
            items.append(took.formatted(.units(allowed: [.minutes, .seconds], width: .wide, fractionalPart: .show(length: 1))))
        }
        return items
    }
}

/// Local / non-receipt request texts viewer.
private struct RequestTexts: View {
    let request: AgentRequest
    let sender: String
    @Environment(\.dismiss) private var dismiss

    private var went: Bool {
        switch request.stage {
        case .stopped, .left(paid: false): false
        case .rewording, .sending, .answered, .left(paid: true): true
        }
    }

    var body: some View {
        let when = request.started.formatted(date: .abbreviated, time: .shortened)
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text(sender)
                    .font(.headline)
                Text((request.destination ?? request.model).map { "\($0) · \(when)" } ?? when)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            .padding(20)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if request.messages.isEmpty {
                        Text("Cloak keeps the texts of the latest \(Door.latest) requests only.")
                            .foregroundStyle(.secondary)
                    }
                    ForEach(Array(request.messages.enumerated().reversed()), id: \.offset) { _, message in
                        MessageTexts(message: message, went: went)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(20)
            }
            Divider()
            HStack {
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 16)
        }
        .frame(width: 500)
        .frame(maxHeight: 540)
        .onExitCommand { dismiss() }
    }
}

private struct MessageTexts: View {
    let message: AgentRequest.Message
    let went: Bool

    var body: some View {
        let sent = went ? "Sent" : "Reworded"
        Card {
            if message.written == message.sent {
                Pane(title: "Written", count: nil, mark: .removed) {
                    TextBox(text: .constant(message.written), label: "Written", editable: false)
                }
                Text(went ? "Sent as written" : "Not reworded")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                let diff = WordDiff(original: message.written, reworded: message.sent)
                Pane(title: "Written", count: diff.removed.count, mark: .removed) {
                    TextBox(text: .constant(message.written), label: "Written", editable: false, marks: diff.removed, mark: .removed)
                }
                Pane(title: sent, count: diff.added.count, mark: .added) {
                    TextBox(text: .constant(message.sent), label: sent, editable: false, marks: diff.added, mark: .added)
                }
            }
        }
        .accessibilityElement(children: .contain)
    }
}

// MARK: - Connect an app sheet (holds endpoint URLs & shell snippets)

private enum ClientPreset: String, CaseIterable, Identifiable {
    case claudeCode = "Claude Code"
    case openCode = "OpenCode"
    case goose = "Goose"
    case openAI = "OpenAI / Other"

    var id: Self { self }

    static func inferred(from appName: String) -> ClientPreset {
        let lower = appName.lowercased()
        if lower.contains("opencode") || lower.contains("open code") { return .openCode }
        if lower.contains("goose") { return .goose }
        if lower.contains("claude") { return .claudeCode }
        return .openAI
    }

    @MainActor
    func snippet(door: Door, pass: String) -> (title: String, text: String, note: String) {
        switch self {
        case .claudeCode:
            return (
                "Claude Code Quickstart",
                "ANTHROPIC_BASE_URL=\(door.baseURL) ANTHROPIC_API_KEY=\(pass) CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude",
                "Runs Claude Code against Cloak's local Anthropic /v1/messages adapter with telemetry disabled."
            )
        case .openCode:
            return (
                "opencode.json Provider Block",
                #"""
                {
                  "provider": {
                    "cloak": {
                      "npm": "@ai-sdk/openai-compatible",
                      "name": "Cloak",
                      "options": {
                        "baseURL": "\#(door.address)",
                        "apiKey": "\#(pass)"
                      }
                    }
                  }
                }
                """#,
                "Add to opencode.json (or ~/.config/opencode/opencode.json), then select the Cloak provider in OpenCode."
            )
        case .goose:
            return (
                "Goose Session Command",
                "GOOSE_PROVIDER=openai OPENAI_HOST=\(door.baseURL) OPENAI_BASE_PATH=v1/chat/completions OPENAI_API_KEY=\(pass) goose session",
                "Launches Goose using Cloak's localhost OpenAI endpoint (or configure these values via `goose configure`)."
            )
        case .openAI:
            return (
                "OpenAI-Compatible Environment",
                "OPENAI_BASE_URL=\(door.address) OPENAI_API_KEY=\(pass)",
                "Works with Grok Build, Codex, Hermes, Cline, Continue, Aider, Zed ACP agents, and OpenAI SDKs."
            )
        }
    }
}

private struct AddApp: View {
    private enum Step {
        case naming(stop: String?)
        case keeping
        case kept(name: String, pass: String)
    }

    let door: Door
    @Environment(\.dismiss) private var dismiss
    @State private var step: Step = .naming(stop: nil)
    @State private var creation: Task<Void, Never>?
    @State private var name = ""
    @State private var preset: ClientPreset = .claudeCode

    private static let quickNames = ["Claude Code", "Codex", "Grok Build", "OpenCode", "Goose"]

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            switch step {
            case .kept(let name, let pass):
                let guide = preset.snippet(door: door, pass: pass)
                Text(name)
                    .font(.headline)
                VStack(alignment: .leading, spacing: 4) {
                    Text("API Key")
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: pass)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("OpenAI Base URL")
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: door.address)
                }
                VStack(alignment: .leading, spacing: 8) {
                    Picker("Setup", selection: $preset) {
                        ForEach(ClientPreset.allCases) { item in
                            Text(item.rawValue).tag(item)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    Text(guide.title)
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: guide.text)
                    Text(guide.note)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Text("Copy the API key now: Cloak shows it only once. After closing, click Rules… next to \(name) to customize its destination or spending limit.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack {
                    Spacer()
                    Button("Done") { dismiss() }
                        .keyboardShortcut(.defaultAction)
                }
            case .naming(let stop):
                Text("Connect an App")
                    .font(.headline)
                field
                HStack(spacing: 6) {
                    ForEach(Self.quickNames, id: \.self) { label in
                        Button(label) {
                            name = label
                            preset = ClientPreset.inferred(from: label)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
                if let stop {
                    Text(stop)
                        .foregroundStyle(.secondary)
                }
                HStack {
                    Spacer()
                    Button("Cancel") { dismiss() }
                        .keyboardShortcut(.cancelAction)
                    Button("Create Key", action: add)
                        .keyboardShortcut(.defaultAction)
                        .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            case .keeping:
                Text("Connect an App")
                    .font(.headline)
                field
                    .disabled(true)
                HStack {
                    ProgressView("Creating API key…")
                        .controlSize(.small)
                    Spacer()
                    Button("Cancel") {
                        creation?.cancel()
                        dismiss()
                    }
                    .keyboardShortcut(.cancelAction)
                }
                Text("If macOS asks for Keychain access, choose Allow to continue.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(20)
        .frame(width: 520)
        .fixedSize(horizontal: false, vertical: true)
        .onDisappear { creation?.cancel() }
    }

    private var field: some View {
        TextField("Name", text: $name)
            .textFieldStyle(.roundedBorder)
            .accessibilityLabel("App name")
            .onSubmit(add)
    }

    private func add() {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard case .naming = step, !trimmed.isEmpty else { return }
        preset = ClientPreset.inferred(from: trimmed)
        step = .keeping
        creation = Task {
            let pass = await door.add(trimmed)
            guard !Task.isCancelled else { return }
            if let pass {
                step = .kept(name: trimmed, pass: pass)
            } else {
                step = .naming(stop: door.problem ?? "Cloak couldn’t create the API key.")
            }
        }
    }
}

/// Text to paste elsewhere, in full, with Copy.
struct Copyable: View {
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(text)
                .font(.body.monospaced())
                .textSelection(.enabled)
            CopyButton(text: text)
        }
    }
}
