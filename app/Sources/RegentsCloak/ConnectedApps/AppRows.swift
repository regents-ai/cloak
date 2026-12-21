import CloakChat
import CloakDoor
import SwiftUI

struct SelectableToggleChip: View {
    let title: String; let isSelected: Bool; let action: () -> Void
    var body: some View {
        Button(action: action) {
            Text(title).font(.caption.weight(.medium)).lineLimit(1).padding(.horizontal, 9).padding(.vertical, 4)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(isSelected ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.05)))
                .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(isSelected ? Color.accentColor.opacity(0.55) : Color.primary.opacity(0.12), lineWidth: 0.75))
                .foregroundStyle(isSelected ? Color.primary : Color.secondary)
        }
        .buttonStyle(.plain).fixedSize().accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

struct PinAppButton: View {
    let app: AgentApp; let action: () -> Void
    var body: some View {
        Button(action: action) { Label(app.policy.pinnedToMenuBar ? "Pinned" : "Pin", systemImage: app.policy.pinnedToMenuBar ? "pin.fill" : "pin") }
            .controlSize(.small).accessibilityLabel(app.policy.pinnedToMenuBar ? "Unpin \(app.name) from the Cloak menu" : "Pin \(app.name) to the Cloak menu")
            .tip(app.policy.pinnedToMenuBar ? "Remove this shortcut from the Cloak menu." : "Pin to the Cloak menu to turn the cloud on or off for this app.").fixedSize()
    }
}

struct AppRow: View {
    let app: AgentApp; let state: (text: String, tone: Tone); let effectiveRoute: Door.MacRoute; let usesDefaultRoute: Bool
    var defaultRouteLabel: String? = nil
    let spendSummary: AppSpendSummary; let effectiveDailyLimit: UInt64?; let projectName: String?
    var detectedTool: DetectedCodingTool? = nil; var healthCheck: Door.ConnectionCheck? = nil; var isCheckingHealth: Bool = false
    var firewallEnabled: Bool = true; var isGloballyPaused: Bool = false; var isMCPWired: Bool = false; var isMCPBusy: Bool = false
    var isDisconnecting: Bool = false; var activeGrantCount: Int = 0; var pausedGrantCount: Int = 0
    var globalGatewayPolicy: DoorGatewayPolicy = .auto
    let onConfigure, onTogglePin, onTogglePause, onRemove: () -> Void
    var onSetGatewayPermission: ((DoorGatewayPolicy?) -> Void)? = nil
    var onToggleMCP: (() -> Void)? = nil; var onRetest: (() -> Void)? = nil; var onDisconnect: (() -> Void)? = nil; var onOpenPermissions: (() -> Void)? = nil
    @ScaledMetric(relativeTo: .body) private var removeSide: CGFloat = 24
    @ScaledMetric(relativeTo: .body) private var iconBoxSide: CGFloat = 28

    private var isEffectivelyPaused: Bool { isGloballyPaused || app.policy.isPaused }
    private var destinationLabel: String {
        if app.policy.localOnly { return "Local only" }
        let modelPart = app.policy.modelOverride.map { " · \($0.split(separator: "/").last.map(String.init) ?? $0)" } ?? ""
        if usesDefaultRoute {
            let base = defaultRouteLabel ?? (effectiveRoute == .local ? "Local" : "Cloud Waterfall")
            return "\(base)\(modelPart) (default)"
        }
        let base = effectiveRoute == .tempo ? "Boundless · Tempo" : effectiveRoute.providerName
        return "\(base)\(modelPart)"
    }
    private var spendLine: String {
        if effectiveRoute == .tempo, !app.policy.localOnly, let allowance = app.policy.tempoAllowance {
            return allowance.remainingLabel
        }
        if app.policy.localOnly || (effectiveRoute == .local && app.policy.allowedAlternatives.isEmpty) { return "Free" }
        if effectiveRoute == .near && spendSummary.spentTodayMicroUSD == 0 && spendSummary.reservedMicroUSD == 0 { return "NEAR AI key" }
        return SpendSnapshot.formatTodayLine(spentMicroUSD: spendSummary.spentTodayMicroUSD, limitMicroUSD: effectiveDailyLimit, pendingMicroUSD: spendSummary.reservedMicroUSD)
    }
    static func healthLine(_ check: Door.ConnectionCheck, firewallOn: Bool) -> String {
        guard check.ok else { return check.summary }
        var parts = ["Working"]
        if let ms = check.latencyMs { parts.append("\(ms)ms") }
        if check.modelCount > 0 { parts.append("\(check.modelCount) \(check.modelCount == 1 ? "model" : "models")") }
        parts.append(firewallOn ? "Firewall on" : "Firewall off")
        return parts.joined(separator: " · ")
    }

    @ViewBuilder private var headerTitle: some View {
        HStack(alignment: .center, spacing: 8) {
            Image(systemName: detectedTool != nil ? "terminal" : "cable.connector").font(.system(size: 13, weight: .medium))
                .foregroundStyle(isEffectivelyPaused ? .secondary : .primary).frame(width: iconBoxSide, height: iconBoxSide)
                .background(Color.primary.opacity(isEffectivelyPaused ? 0.04 : 0.07), in: RoundedRectangle(cornerRadius: 7, style: .continuous)).accessibilityHidden(true)
            HStack(spacing: 6) {
                Text(app.name).font(.callout.weight(.semibold)).lineLimit(1).truncationMode(.tail).tip(app.name).layoutPriority(1)
                if let tool = detectedTool { InfoButton("About \(tool.name)", note: tool.path) }
                CalmStatusLabel(isDisconnecting ? "Disconnecting" : state.text, isDisconnecting ? .working : state.tone, truncatable: false, sep: true)
            }
        }
    }

    private static func permissionSymbol(_ mode: DoorGatewayPolicy) -> String {
        switch mode {
        case .requestReview: "lock"
        case .auto: "shield"
        case .turbo: "exclamationmark.shield"
        }
    }

    @ViewBuilder private var gatewayPermissionMenu: some View {
        if let onSetGatewayPermission {
            let override = app.policy.gatewayPermissionOverride
            let effective = override ?? globalGatewayPolicy
            let inherited = override == nil
            Menu {
                Text("Gateway Permissions")
                ForEach(DoorGatewayPolicy.allCases) { mode in
                    Button {
                        onSetGatewayPermission(mode == globalGatewayPolicy && inherited ? nil : mode)
                    } label: {
                        let suffix = mode == globalGatewayPolicy && inherited ? " · From settings" : ""
                        let check = mode == effective ? " ✓" : ""
                        Label("\(mode.title)\(suffix)\(check)", systemImage: Self.permissionSymbol(mode))
                    }
                }
                if !inherited {
                    Divider()
                    Button("Use setting (\(globalGatewayPolicy.title))") {
                        onSetGatewayPermission(nil)
                    }
                }
            } label: {
                Label(effective.title, systemImage: Self.permissionSymbol(effective))
            }
            .controlSize(.small)
            .disabled(isDisconnecting)
            .fixedSize()
            .tip(
                inherited
                    ? "\(effective.title) (From settings) — \(effective.subtitle)"
                    : "\(effective.title) (Override for \(app.name)) — \(effective.subtitle)"
            )
        }
    }

    @ViewBuilder private var appActions: some View {
        gatewayPermissionMenu
        PinAppButton(app: app, action: onTogglePin).fixedSize()
        Button(app.policy.isPaused ? "Resume" : "Pause", action: onTogglePause)
            .controlSize(.small)
            .disabled(isDisconnecting || (isGloballyPaused && !app.policy.isPaused))
            .tip(isGloballyPaused && !app.policy.isPaused ? "Resume Connected Apps above to manage per-app pause." : "")
            .fixedSize()
        Button("Rules…", action: onConfigure).controlSize(.small).disabled(isDisconnecting).fixedSize()
        if let onDisconnect {
            Button(isDisconnecting ? "Disconnecting…" : "Disconnect", action: onDisconnect).controlSize(.small).disabled(isDisconnecting || isMCPBusy).fixedSize().tip("Disconnects \(app.name) and restores its backed-up config.")
        } else {
            Button(action: onRemove) { Label("Remove", systemImage: "trash").labelStyle(.iconOnly).frame(width: removeSide, height: removeSide).contentShape(.rect) }.buttonStyle(.borderless).hover(Circle()).tip("Remove").fixedSize()
        }
    }

    @ViewBuilder private var healthStatusRow: some View {
        HStack(spacing: 6) {
            if isEffectivelyPaused {
                Image(systemName: "pause.circle.fill").font(.caption).foregroundStyle(.orange).accessibilityHidden(true)
                Text(isGloballyPaused && !app.policy.isPaused ? "All Connected Apps paused · requests blocked" : "Paused · requests blocked").font(.caption).foregroundStyle(.secondary).lineLimit(1)
            } else if let check = healthCheck {
                Image(systemName: check.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill").font(.caption).foregroundStyle(check.ok ? .green : .orange).accessibilityHidden(true)
                Text(Self.healthLine(check, firewallOn: firewallEnabled)).font(.caption.monospacedDigit()).foregroundStyle(check.ok ? Color.secondary : .orange).lineLimit(2)
            } else if isCheckingHealth { ProgressView().controlSize(.mini); Text("Checking connection…").font(.caption).foregroundStyle(.secondary) }
            else {
                Image(systemName: "circle.dotted").font(.caption).foregroundStyle(.tertiary).accessibilityHidden(true)
                Text("Connection hasn’t been checked.").font(.caption).foregroundStyle(.secondary)
            }
            if !isEffectivelyPaused, let onRetest {
                if isCheckingHealth && healthCheck != nil { ProgressView().controlSize(.mini).padding(.leading, 2) }
                else if !isCheckingHealth {
                    Button(action: onRetest) { Image(systemName: "arrow.clockwise").font(.system(size: 10, weight: .medium)).foregroundStyle(.tertiary) }
                        .buttonStyle(.plain).accessibilityLabel("Re-test \(app.name)").tip("Re-check \(app.name) connection and Firewall without spending anything.")
                }
            }
        }
    }

    private var summaryLine: String {
        var parts = [projectName.map { "\(destinationLabel) · \($0)" } ?? destinationLabel, spendLine]
        if !app.policy.localOnly && !app.policy.allowedAlternatives.isEmpty { let count = app.policy.allowedAlternatives.count; parts.append("+\(count) backup \(count == 1 ? "route" : "routes")") }
        parts.append(useSummary); return parts.joined(separator: " · ")
    }
    private var showsCapabilityBar: Bool { onToggleMCP != nil || activeGrantCount > 0 || pausedGrantCount > 0 }

    @ViewBuilder private var capabilityFooter: some View {
        Divider().opacity(0.35)
        AdaptiveSplitRow { capabilityBadges } trailing: { mcpToggleButton }
    }

    @ViewBuilder private var capabilityBadges: some View {
        HStack(spacing: 8) {
            if onToggleMCP != nil {
                HStack(spacing: 5) {
                    Circle().fill(isMCPWired ? Color.green : Color.secondary.opacity(0.4)).frame(width: 6, height: 6).accessibilityHidden(true)
                    Text(isMCPWired ? "Context MCP on" : "Context MCP off").font(.caption.weight(isMCPWired ? .medium : .regular)).foregroundStyle(isMCPWired ? .primary : .secondary)
                }
            }
            if activeGrantCount > 0 {
                Button { onOpenPermissions?() } label: { CalmStatusLabel("\(activeGrantCount) \(activeGrantCount == 1 ? "grant" : "grants")", .ready, truncatable: false) }.buttonStyle(.plain).tip("Active Context API grants for \(app.name). Click to manage in Permissions.")
            } else if pausedGrantCount > 0 {
                Button { onOpenPermissions?() } label: { CalmStatusLabel("\(pausedGrantCount) \(pausedGrantCount == 1 ? "grant" : "grants") (paused)", .attention, truncatable: false) }.buttonStyle(.plain).tip("Grants are inactive while this app or Connected Apps are paused.")
            }
        }
    }

    @ViewBuilder private var mcpToggleButton: some View {
        if let onToggleMCP {
            Button(isMCPBusy ? "Updating…" : (isMCPWired ? "Remove MCP" : "Wire Context MCP"), action: onToggleMCP).controlSize(.small).disabled(isDisconnecting || isMCPBusy).fixedSize()
                .tip(isMCPWired ? "Removes Cloak’s Context API MCP entry and restores the prior config." : "Wires Cloak’s localhost Context API MCP server into \(app.name) with a reversible backup.")
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            AdaptiveSplitRow(spacing: 10, verticalSpacing: 8, trailingWrap: .flow) {
                headerTitle
            } trailing: {
                HStack(spacing: 5) { appActions }
            }
            VStack(alignment: .leading, spacing: 3) {
                healthStatusRow
                TimelineView(.everyMinute) { _ in Text(summaryLine).font(.caption2.monospacedDigit()).foregroundStyle(.secondary).lineLimit(2) }
            }.padding(.leading, iconBoxSide + 8)
            if showsCapabilityBar { capabilityFooter }
        }
        .padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(isEffectivelyPaused ? 0.02 : 0.04), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(isEffectivelyPaused ? 0.06 : 0.11), lineWidth: 0.75))
    }

    private var useSummary: String {
        let requests = app.requests == 1 ? "1 request" : "\(app.requests.formatted()) requests"
        let last = app.lastUsed.map { "last used \($0.formatted(.relative(presentation: .named)))" } ?? "not used yet"
        return "\(requests) · \(last)"
    }
}

struct AppPolicySheet: View {
    private static let presetThinkingBudgets = [-1, 0, 512, 2048, 8192]
    let app: AgentApp; let door: Door; let settings: AppSettings; let spendSummary: AppSpendSummary; let onClose: () -> Void
    private let initialProjectID: UUID?
    @State private var replacement: AgentAppPolicy.TempoAllowance?
    @State private var editedAllowance = false
    @State private var tempoBudgetValid = true
    @State private var localOnlyEdit: Bool?; @State private var leanLocalMode: Bool; @State private var thinkingBudget: Int; @State private var repetitionGuard: Bool
    @State private var selectedRoute: Door.MacRoute?; @State private var modelOverride: String; @State private var allowedAlternatives: Set<Door.MacRoute>
    @State private var dailyLimitUSD: String; @State private var monthlyLimitUSD: String; @State private var perRequestLimitUSD: String
    @State private var projectID: UUID?; @State private var isPaused: Bool; @State private var saveError: String?
    @State private var gatewayPermissionOverride: DoorGatewayPolicy?

    init(app: AgentApp, door: Door, settings: AppSettings, spendSummary: AppSpendSummary, onClose: @escaping () -> Void) {
        self.app = app; self.door = door; self.settings = settings; self.spendSummary = spendSummary; self.onClose = onClose
        let validProjectID = app.policy.projectID.flatMap { id in settings.projectProfiles.contains(where: { $0.id == id }) ? id : nil }
        self.initialProjectID = validProjectID
        _selectedRoute = State(initialValue: app.policy.route); _leanLocalMode = State(initialValue: app.policy.leanLocalMode)
        _thinkingBudget = State(initialValue: app.policy.thinkingBudgetTokens ?? -1); _repetitionGuard = State(initialValue: app.policy.repetitionGuardEnabled)
        _modelOverride = State(initialValue: app.policy.modelOverride ?? ""); _allowedAlternatives = State(initialValue: Set(app.policy.allowedAlternatives))
        _dailyLimitUSD = State(initialValue: Self.formatLimit(app.policy.dailyLimitMicroUSD))
        _monthlyLimitUSD = State(initialValue: Self.formatLimit(app.policy.monthlyLimitMicroUSD))
        _perRequestLimitUSD = State(initialValue: Self.formatLimit(app.policy.perRequestLimitMicroUSD))
        _projectID = State(initialValue: validProjectID); _isPaused = State(initialValue: app.policy.isPaused)
        _gatewayPermissionOverride = State(initialValue: app.policy.gatewayPermissionOverride)
    }

    private static func formatLimit(_ microUSD: UInt64?) -> String { microUSD.map { ArcUSDC(microUnits: $0).plainUSDString } ?? "" }

    private static func parseLimit(_ raw: String) -> UInt64? { let t = raw.trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? nil : ArcUSDC.parseUSD(t)?.microUnits }
    private static func isValidLimit(_ raw: String) -> Bool { raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || parseLimit(raw) != nil }
    private static func periodAmountLine(spent: UInt64, limit: UInt64?, pending: UInt64) -> String {
        let base = ArcUSDC(microUnits: spent).formattedUSD + (limit.map { " of \(ArcUSDC(microUnits: $0).formattedUSD)" } ?? "")
        return pending > 0 ? "\(base) · \(ArcUSDC(microUnits: pending).formattedUSD) pending" : base
    }
    private var isLocalOnly: Bool { localOnlyEdit ?? app.policy.localOnly }
    private var allowedRoutes: [Door.MacRoute] { Door.MacRoute.allCases.filter { AppSettings.doorRouteRefusal(for: $0, in: .standard) == nil } }
    private var effectiveRoute: Door.MacRoute { selectedRoute ?? settings.doorPayment.macRoute }
    private var orderedAlternatives: [Door.MacRoute] {
        Door.MacRoute.allCases.filter { allowedAlternatives.contains($0) && effectiveRoute.allowsBackup($0) }
    }
    private var parsedDaily: UInt64? { Self.parseLimit(dailyLimitUSD) }; private var parsedMonthly: UInt64? { Self.parseLimit(monthlyLimitUSD) }
    private var parsedPerRequest: UInt64? { Self.parseLimit(perRequestLimitUSD) }
    private var limitsValid: Bool {
        Self.isValidLimit(dailyLimitUSD)
            && Self.isValidLimit(monthlyLimitUSD)
            && Self.isValidLimit(perRequestLimitUSD)
            && (effectiveRoute != .tempo || isLocalOnly || tempoBudgetValid)
    }
    private var hasUnsavedChanges: Bool {
        let origAlts = Door.MacRoute.allCases.filter { app.policy.allowedAlternatives.contains($0) && effectiveRoute.allowsBackup($0) }
        return (editedAllowance && effectiveRoute == .tempo)
            || isLocalOnly != app.policy.localOnly
            || leanLocalMode != app.policy.leanLocalMode
            || thinkingBudget != (app.policy.thinkingBudgetTokens ?? -1)
            || repetitionGuard != app.policy.repetitionGuardEnabled
            || selectedRoute != app.policy.route
            || modelOverride.trimmingCharacters(in: .whitespacesAndNewlines) != (app.policy.modelOverride ?? "")
            || orderedAlternatives != origAlts
            || dailyLimitUSD != Self.formatLimit(app.policy.dailyLimitMicroUSD)
            || monthlyLimitUSD != Self.formatLimit(app.policy.monthlyLimitMicroUSD)
            || perRequestLimitUSD != Self.formatLimit(app.policy.perRequestLimitMicroUSD)
            || projectID != initialProjectID || isPaused != app.policy.isPaused
            || gatewayPermissionOverride != app.policy.gatewayPermissionOverride
    }

    var body: some View {
        ActionSheetChrome(
            title: app.name,
            subtitle: "Rules for requests this app sends through Cloak.",
            width: 520,
            minWidth: 340,
            minHeight: 440,
            height: 580,
            onDismissRequest: onClose
        ) {
            VStack(spacing: 0) {
                if let saveError {
                    InlineNoticeBanner(saveError, tone: .blocked) { self.saveError = nil }
                        .padding(.horizontal, 18).padding(.top, 12)
                }
                Form {
                Section("Destination") {
                    Toggle("Only use Local", isOn: Binding(get: { isLocalOnly }, set: { localOnlyEdit = $0 })).tip("Forces this app to stay strictly on local models and never touch cloud routes.")
                    Toggle("Lean local tools", isOn: $leanLocalMode).tip("Trims bloated tool catalogs to core coding tools (Bash, Read, Edit, Write, Glob/Grep & Context MCP) on local routes.")
                    Picker("Thinking budget", selection: $thinkingBudget) {
                        Text("Auto").tag(-1); Text("Off").tag(0); Text("512 tok").tag(512); Text("2K tok").tag(2048); Text("8K tok").tag(8192)
                        if !Self.presetThinkingBudgets.contains(thinkingBudget) { Text("Custom (\(thinkingBudget.formatted()) tok)").tag(thinkingBudget) }
                    }.tip("Caps reasoning tokens on local routes (or override per request with X-Cloak-Thinking-Budget).")
                    Toggle("Repetition guard", isOn: $repetitionGuard).tip("Detects and cuts degenerate repetition loops on local completions before returning to the app.")
                    Picker("Run with", selection: $selectedRoute) {
                        let defLabel = CloudAgentRoutingController.defaultAppsDestinationLabel(settings: settings)
                        Text("Cloak default (\(defLabel))").tag(Door.MacRoute?.none)
                        Divider()
                        ForEach(allowedRoutes) { Text($0.title).tag(Door.MacRoute?.some($0)) }
                        if let selectedRoute, !allowedRoutes.contains(selectedRoute) { Text("\(selectedRoute.title) (unavailable)").tag(Door.MacRoute?.some(selectedRoute)) }
                    }.disabled(isLocalOnly).opacity(isLocalOnly ? 0.55 : 1)
                    let base = effectiveRoute == .boundlessX402
                    let modelLabel = base ? "Allowed model" : "Model override"
                    LabeledContent(modelLabel) {
                        if base, !isLocalOnly, let payments = AppDelegate.current?.boundless, !payments.models.isEmpty {
                            BoundlessModelMenu(model: modelOverride, emptyLabel: "Let the app choose") { modelOverride = $0 }
                            if !modelOverride.isEmpty {
                                Button("Clear model", systemImage: "xmark.circle.fill") { modelOverride = "" }
                                    .labelStyle(.iconOnly).buttonStyle(.plain).help("Let the app request a model")
                            }
                        } else {
                            TextField(
                                modelLabel, text: $modelOverride,
                                prompt: Text(base ? "App’s requested model" : "Auto (app's choice or default)")
                            )
                            .labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospaced()).frame(maxWidth: 240)
                        }
                    }
                    if base && !isLocalOnly, let payments = AppDelegate.current?.boundless {
                        BoundlessAppAccess(payments: payments, model: modelOverride) {
                            onClose()
                            AppDelegate.current?.showPrivateCloudSettings(.boundless)
                        }
                    }
                    let candidateAlts = allowedRoutes.filter { effectiveRoute.allowsBackup($0) }
                    if !candidateAlts.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Backup routes").font(.callout)
                            Text("Used only if the main route is down before sending. Never gets past secret blocks or spending limits.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            TMFlowLayout(spacing: 6) {
                                ForEach(candidateAlts) { alt in
                                    let on = allowedAlternatives.contains(alt)
                                    SelectableToggleChip(title: alt.providerName, isSelected: on) {
                                        if on { allowedAlternatives.remove(alt) } else { allowedAlternatives.insert(alt) }
                                    }
                                }
                            }
                        }.disabled(isLocalOnly).opacity(isLocalOnly ? 0.55 : 1)
                    }
                    if isLocalOnly {
                        Text("Disabled while Only use Local is on.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                if effectiveRoute == .tempo && !isLocalOnly {
                    Section {
                        TempoBudgetPicker(
                            allowance: Binding(
                                get: { editedAllowance ? replacement : app.policy.tempoAllowance },
                                set: {
                                    replacement = $0
                                    editedAllowance = true
                                }
                            ),
                            isValid: $tempoBudgetValid
                        )
                    }
                }
                Section("Spending Limits") {
                    LabeledContent("Today") { Text(Self.periodAmountLine(spent: spendSummary.spentTodayMicroUSD, limit: parsedDaily, pending: spendSummary.reservedMicroUSD)).font(.callout.monospacedDigit()).foregroundStyle(.secondary) }
                    LabeledContent("This month") { Text(Self.periodAmountLine(spent: spendSummary.spentThisMonthMicroUSD, limit: parsedMonthly, pending: spendSummary.reservedThisMonthMicroUSD)).font(.callout.monospacedDigit()).foregroundStyle(.secondary) }
                    Group {
                        limitField("Daily limit", label: "Daily limit", text: $dailyLimitUSD)
                        limitField("Monthly limit", label: "Monthly limit", text: $monthlyLimitUSD)
                        limitField("Per request", label: "Per-request limit", text: $perRequestLimitUSD)
                    }.disabled(isLocalOnly).opacity(isLocalOnly ? 0.55 : 1)
                    Text(isLocalOnly
                         ? "Disabled while Only use Local is on."
                                : "Limits cover Venice, Boundless and Anon Inference. Local is free. NEAR AI bills your account."
                        )
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Section("Options") {
                    Picker("Gateway permissions", selection: $gatewayPermissionOverride) {
                        Text("\(settings.doorGatewayPolicy.title) (From settings)").tag(DoorGatewayPolicy?.none)
                        Divider()
                        ForEach(DoorGatewayPolicy.allCases) { mode in
                            Text(mode.title).tag(DoorGatewayPolicy?.some(mode))
                        }
                    }
                    .tip((gatewayPermissionOverride ?? settings.doorGatewayPolicy).subtitle)
                    Picker("Project", selection: $projectID) { Text("Active project").tag(UUID?.none); ForEach(settings.projectProfiles) { Text($0.name).tag(UUID?.some($0.id)) } }
                    SubtitledSwitchRow(
                        title: "Pause app",
                        subtitle: "Blocks new requests from \(app.name) and cancels queued ones. Other apps and Local chat keep working.",
                        isOn: $isPaused
                    )
                }
                }.formStyle(.grouped)
            }
        } footer: {
            Button("Cancel", role: .cancel, action: onClose).keyboardShortcut(.cancelAction).fixedSize()
            Spacer()
            Button("Save") {
                saveError = nil
                let orderedAlts = orderedAlternatives
                let saved = door.updateAppPolicy(app.id) { policy in
                    if editedAllowance, effectiveRoute == .tempo, !isLocalOnly {
                        policy.tempoAllowance = replacement
                    }
                    if let localOnlyEdit { policy.localOnly = localOnlyEdit }
                    policy.leanLocalMode = leanLocalMode; policy.thinkingBudgetTokens = thinkingBudget < 0 ? nil : thinkingBudget; policy.repetitionGuardEnabled = repetitionGuard
                    policy.route = selectedRoute; policy.modelOverride = modelOverride.trimmingCharacters(in: .whitespacesAndNewlines); policy.allowedAlternatives = orderedAlts
                    policy.dailyLimitMicroUSD = parsedDaily; policy.monthlyLimitMicroUSD = parsedMonthly; policy.perRequestLimitMicroUSD = parsedPerRequest
                    policy.projectID = projectID; policy.isPaused = isPaused
                    policy.gatewayPermissionOverride = gatewayPermissionOverride
                }
                guard saved else { saveError = door.problem ?? "Could not save rules."; return }
                onClose()
            }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(!limitsValid).fixedSize()
                .tip(!limitsValid ? "Enter valid USD dollar amounts (e.g. 5.00) or leave blank for global limits." : "Save per-app route and spending policy.")
        }
        .modalEditingGuard(hasUnsavedChanges)
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        .environment(\.layoutDirection, BreakUIStore.shared.layoutDirection)
        #endif
    }

    private func limitField(_ title: String, label: String, text: Binding<String>) -> some View {
        let valid = Self.isValidLimit(text.wrappedValue)
        return VStack(alignment: .leading, spacing: 3) {
            LabeledContent(title) {
                HStack(spacing: 4) {
                    Text("$").foregroundStyle(.secondary)
                    TextField(label, text: text, prompt: Text("Same as global")).labelsHidden().textFieldStyle(.roundedBorder)
                        .font(.callout.monospaced()).frame(minWidth: 120, maxWidth: 180)
                }
            }
            if !valid {
                Text("Enter a valid USD amount using a decimal point (e.g. 5.00), or leave blank.")
                    .font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}
