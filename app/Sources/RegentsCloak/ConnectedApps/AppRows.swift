import CloakChat
import CloakDoor
import SwiftUI

struct PinAppButton: View {
    let app: AgentApp
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Label(app.policy.pinnedToMenuBar ? "Pinned" : "Pin", systemImage: app.policy.pinnedToMenuBar ? "pin.fill" : "pin")
        }
        .controlSize(.small)
        .accessibilityLabel(app.policy.pinnedToMenuBar ? "Unpin \(app.name) from the Cloak menu" : "Pin \(app.name) to the Cloak menu")
        .tip(app.policy.pinnedToMenuBar ? "Remove this shortcut from the Cloak menu." : "Pin to the Cloak menu to turn the cloud on or off for this app.")
        .fixedSize()
    }
}

struct AppRow: View {
    let app: AgentApp
    let state: (text: String, tone: Tone)
    let effectiveRoute: Door.MacRoute
    let usesDefaultRoute: Bool
    let spendSummary: AppSpendSummary
    let effectiveDailyLimit: UInt64?
    let projectName: String?
    let onConfigure: () -> Void
    let onTogglePin: () -> Void
    let onTogglePause: () -> Void
    let onRemove: () -> Void
    @ScaledMetric(relativeTo: .body) private var removeSide: CGFloat = 24

    private var destinationLabel: String {
        if app.policy.localOnly { return "Local only" }
        let base = effectiveRoute.providerName
        let modelPart = app.policy.modelOverride.map { " · \($0.split(separator: "/").last.map(String.init) ?? $0)" } ?? ""
        return usesDefaultRoute ? "\(base)\(modelPart) (default)" : "\(base)\(modelPart)"
    }

    private var spendLine: String {
        if app.policy.localOnly || (effectiveRoute == .local && app.policy.allowedAlternatives.isEmpty) { return "Free" }
        if effectiveRoute == .near && spendSummary.spentTodayMicroUSD == 0 && spendSummary.reservedMicroUSD == 0 { return "NEAR AI key" }
        return SpendSnapshot.formatTodayLine(
            spentMicroUSD: spendSummary.spentTodayMicroUSD, limitMicroUSD: effectiveDailyLimit, pendingMicroUSD: spendSummary.reservedMicroUSD)
    }

    @ViewBuilder private var appMeta: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .top, spacing: 6) {
                Text(app.name).fontWeight(.semibold).lineLimit(2).tip(app.name).layoutPriority(1)
                StatusPill(state.text, state.tone).fixedSize()
            }
            Text(projectName.map { "\(destinationLabel) · \($0)" } ?? destinationLabel).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            HStack(spacing: 6) {
                Text(spendLine).font(.caption.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
                if !app.policy.localOnly && !app.policy.allowedAlternatives.isEmpty {
                    let count = app.policy.allowedAlternatives.count
                    Text("·").foregroundStyle(.tertiary)
                    Text("+\(count) backup \(count == 1 ? "route" : "routes")").font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            TimelineView(.everyMinute) { _ in Text(useSummary).font(.caption2).foregroundStyle(.tertiary).lineLimit(1) }
        }
    }

    @ViewBuilder private var appActions: some View {
        PinAppButton(app: app, action: onTogglePin).fixedSize()
        Button(app.policy.isPaused ? "Resume" : "Pause", action: onTogglePause).controlSize(.small).fixedSize()
        Button("Rules…", action: onConfigure).controlSize(.small).fixedSize()
        Button(action: onRemove) {
            Label("Remove", systemImage: "trash").labelStyle(.iconOnly).frame(width: removeSide, height: removeSide).contentShape(.rect)
        }.buttonStyle(.borderless).hover(Circle()).tip("Remove").fixedSize()
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .top, spacing: 10) { appMeta; Spacer(minLength: 8); HStack(spacing: 4) { appActions } }
            VStack(alignment: .leading, spacing: 8) { appMeta; TMFlowLayout(spacing: 6) { appActions } }
        }.padding(.vertical, 2)
    }

    private var useSummary: String {
        let requests = app.requests == 1 ? "1 request" : "\(app.requests.formatted()) requests"
        let last = app.lastUsed.map { "last used \($0.formatted(.relative(presentation: .named)))" } ?? "not used yet"
        return "\(requests) · \(last)"
    }
}

struct AppPolicySheet: View {
    let app: AgentApp
    let door: Door
    let settings: AppSettings
    let spendSummary: AppSpendSummary
    let onClose: () -> Void

    @State private var localOnlyEdit: Bool?
    @State private var leanLocalMode: Bool
    @State private var thinkingBudget: Int
    @State private var repetitionGuard: Bool
    @State private var selectedRoute: Door.MacRoute?
    @State private var modelOverride: String
    @State private var allowedAlternatives: Set<Door.MacRoute>
    @State private var dailyLimitUSD: String
    @State private var monthlyLimitUSD: String
    @State private var perRequestLimitUSD: String
    @State private var projectID: UUID?
    @State private var isPaused: Bool

    init(app: AgentApp, door: Door, settings: AppSettings, spendSummary: AppSpendSummary, onClose: @escaping () -> Void) {
        self.app = app; self.door = door; self.settings = settings; self.spendSummary = spendSummary; self.onClose = onClose
        _selectedRoute = State(initialValue: app.policy.route)
        _leanLocalMode = State(initialValue: app.policy.leanLocalMode)
        _thinkingBudget = State(initialValue: app.policy.thinkingBudgetTokens ?? -1)
        _repetitionGuard = State(initialValue: app.policy.repetitionGuardEnabled)
        _modelOverride = State(initialValue: app.policy.modelOverride ?? "")
        _allowedAlternatives = State(initialValue: Set(app.policy.allowedAlternatives))
        _dailyLimitUSD = State(initialValue: app.policy.dailyLimitMicroUSD.map(Self.plainUSDString) ?? "")
        _monthlyLimitUSD = State(initialValue: app.policy.monthlyLimitMicroUSD.map(Self.plainUSDString) ?? "")
        _perRequestLimitUSD = State(initialValue: app.policy.perRequestLimitMicroUSD.map(Self.plainUSDString) ?? "")
        _projectID = State(initialValue: app.policy.projectID)
        _isPaused = State(initialValue: app.policy.isPaused)
    }

    private static func plainUSDString(_ microUSD: UInt64) -> String { String(format: "%.2f", Double(microUSD) / 1_000_000.0) }
    private static func parseLimit(_ raw: String) -> UInt64? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : ArcUSDC.parseUSD(trimmed)?.microUnits
    }
    private static func isValidLimit(_ raw: String) -> Bool {
        raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || parseLimit(raw) != nil
    }

    private var allowedRoutes: [Door.MacRoute] { Door.MacRoute.allCases.filter { AppSettings.doorRouteRefusal(for: $0, in: .standard) == nil } }
    private var effectiveRoute: Door.MacRoute { selectedRoute ?? settings.doorPayment.macRoute }
    private var parsedDaily: UInt64? { Self.parseLimit(dailyLimitUSD) }
    private var parsedMonthly: UInt64? { Self.parseLimit(monthlyLimitUSD) }
    private var parsedPerRequest: UInt64? { Self.parseLimit(perRequestLimitUSD) }
    private var limitsValid: Bool { Self.isValidLimit(dailyLimitUSD) && Self.isValidLimit(monthlyLimitUSD) && Self.isValidLimit(perRequestLimitUSD) }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(app.name).font(.headline)
                    Text("Rules for requests this app sends through Cloak.").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
            }
            .padding(.horizontal, 18).padding(.vertical, 14)

            Divider()

            Form {
                Section("Destination") {
                    Toggle("Only use Local", isOn: Binding(get: { localOnlyEdit ?? app.policy.localOnly }, set: { localOnlyEdit = $0 }))
                        .tip("Forces this app to stay strictly on local models and never touch cloud routes.")
                    Toggle("Lean local tools", isOn: $leanLocalMode)
                        .tip("Trims bloated tool catalogs to core coding tools (Bash, Read, Edit, Write, Glob/Grep & Context MCP) on local routes.")
                    Picker("Thinking budget", selection: $thinkingBudget) {
                        Text("Auto").tag(-1); Text("Off").tag(0); Text("512 tok").tag(512); Text("2K tok").tag(2048); Text("8K tok").tag(8192)
                    }.tip("Caps reasoning tokens on local routes (or override per request with X-Cloak-Thinking-Budget).")
                    Toggle("Repetition guard", isOn: $repetitionGuard)
                        .tip("Detects and cuts degenerate repetition loops on local completions before returning to the app.")
                    Picker("Run with", selection: $selectedRoute) {
                        Text("Default for all apps (\(settings.doorPayment.shortTitle))").tag(Door.MacRoute?.none)
                        Divider()
                        ForEach(allowedRoutes) { Text($0.title).tag(Door.MacRoute?.some($0)) }
                    }
                    LabeledContent("Model override") {
                        TextField("Model override", text: $modelOverride, prompt: Text("Auto (app's choice or default)"))
                            .labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospaced()).frame(maxWidth: 240)
                    }
                    let candidateAlts = allowedRoutes.filter { $0 != effectiveRoute }
                    if !candidateAlts.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Backup routes").font(.callout)
                            Text("Used only if the main route is down before sending. Never gets past secret blocks or spending limits.")
                                .font(.caption).foregroundStyle(.secondary)
                            TMFlowLayout(spacing: 6) {
                                ForEach(candidateAlts) { alt in
                                    let on = allowedAlternatives.contains(alt)
                                    Button {
                                        if on { allowedAlternatives.remove(alt) } else { allowedAlternatives.insert(alt) }
                                    } label: {
                                        Text(alt.providerName).font(.caption.weight(.medium)).lineLimit(1)
                                            .padding(.horizontal, 9).padding(.vertical, 4)
                                            .background(Capsule().fill(on ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05)))
                                            .overlay(Capsule().strokeBorder(on ? Color.accentColor.opacity(0.6) : Color.primary.opacity(0.12), lineWidth: 0.75))
                                            .foregroundStyle(on ? Color.primary : Color.secondary)
                                    }
                                    .buttonStyle(.plain).fixedSize().accessibilityAddTraits(on ? .isSelected : [])
                                }
                            }
                        }
                    }
                }

                Section("Spending Limits") {
                    LabeledContent("Today") {
                        Text(SpendSnapshot.formatTodayLine(spentMicroUSD: spendSummary.spentTodayMicroUSD, limitMicroUSD: parsedDaily, pendingMicroUSD: spendSummary.reservedMicroUSD))
                            .font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    LabeledContent("This month") {
                        Text(SpendSnapshot.formatMonthLine(spentMicroUSD: spendSummary.spentThisMonthMicroUSD, limitMicroUSD: parsedMonthly, pendingMicroUSD: spendSummary.reservedThisMonthMicroUSD))
                            .font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    limitField("Daily limit", label: "Daily limit", text: $dailyLimitUSD)
                    limitField("Monthly limit", label: "Monthly limit", text: $monthlyLimitUSD)
                    limitField("Per request", label: "Per-request limit", text: $perRequestLimitUSD)
                    Text("Always applies to cloud routes paid from a wallet (Venice on Base, Boundless on Tempo, Anon Inference). Local is free; NEAR AI bills your NEAR AI key.")
                        .font(.caption).foregroundStyle(.secondary)
                }

                Section("Options") {
                    Picker("Project", selection: $projectID) {
                        Text("Active project").tag(UUID?.none)
                        ForEach(settings.projectProfiles) { Text($0.name).tag(UUID?.some($0.id)) }
                    }
                    Toggle(isOn: $isPaused) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Pause app")
                            Text("Blocks new requests from \(app.name) and cancels queued ones. Other apps and Local chat keep working.")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            .formStyle(.grouped)

            Divider()

            HStack {
                Button("Cancel", role: .cancel, action: onClose).keyboardShortcut(.cancelAction)
                Spacer()
                Button("Save") {
                    let orderedAlts = Door.MacRoute.allCases.filter { allowedAlternatives.contains($0) && $0 != effectiveRoute }
                    door.updateAppPolicy(app.id) { policy in
                        if let localOnlyEdit { policy.localOnly = localOnlyEdit }
                        policy.leanLocalMode = leanLocalMode
                        policy.thinkingBudgetTokens = thinkingBudget < 0 ? nil : thinkingBudget
                        policy.repetitionGuardEnabled = repetitionGuard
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
                .buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(!limitsValid)
                .tip(!limitsValid ? "Enter valid USD dollar amounts (e.g. 5.00) or leave blank for global limits." : "Save per-app route and spending policy.")
            }
            .padding(.horizontal, 18).padding(.vertical, 12)
        }
        .frame(minWidth: 480, idealWidth: 520, minHeight: 500, idealHeight: 580)
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        .environment(\.layoutDirection, BreakUIStore.shared.layoutDirection)
        #endif
    }

    private func limitField(_ title: String, label: String, text: Binding<String>) -> some View {
        LabeledContent(title) {
            HStack(spacing: 4) {
                Text("$").foregroundStyle(.secondary)
                TextField(label, text: text, prompt: Text("Same as global"))
                    .labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospaced()).frame(width: 120)
            }
        }
    }
}
