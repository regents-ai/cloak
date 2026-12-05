import CloakChat
import CloakDoor
import SwiftUI

// MARK: - Per-App Row & Rules Sheet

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
    /// Remove's square, which grows with its symbol.
    @ScaledMetric(relativeTo: .body) private var removeSide: CGFloat = 24

    private var destinationLabel: String {
        if app.policy.localOnly { return "Local only" }
        let base = effectiveRoute.providerName
        let modelPart = app.policy.modelOverride.map { " · \($0.split(separator: "/").last.map(String.init) ?? $0)" } ?? ""
        return usesDefaultRoute ? "\(base)\(modelPart) (default)" : "\(base)\(modelPart)"
    }

    private var spendLine: String {
        if app.policy.localOnly || (effectiveRoute == .local && app.policy.allowedAlternatives.isEmpty) {
            return "Free"
        }
        if effectiveRoute == .near && spendSummary.spentTodayMicroUSD == 0 && spendSummary.reservedMicroUSD == 0 {
            return "NEAR AI key"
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
                    StatusPill(state.text, state.tone)
                }
                Text(projectName.map { "\(destinationLabel) · \($0)" } ?? destinationLabel)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 6) {
                    Text(spendLine)
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                    if !app.policy.localOnly && !app.policy.allowedAlternatives.isEmpty {
                        let count = app.policy.allowedAlternatives.count
                        Text("·")
                            .foregroundStyle(.tertiary)
                        Text("+\(count) backup \(count == 1 ? "route" : "routes")")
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
                        .frame(width: removeSide, height: removeSide)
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

/// Per-app policy editor: Run with, Model override, Backup routes,
/// Daily & per-request spending limits, Project private words, and Pause.
struct AppPolicySheet: View {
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
                    Toggle("Only use Local", isOn: Binding(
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
                            Text("Backup routes")
                                .font(.callout)
                            Text("Used only if the main route is down before sending. Never gets past secret blocks or spending limits.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            HStack(spacing: 6) {
                                ForEach(candidateAlts) { alt in
                                    let on = allowedAlternatives.contains(alt)
                                    Button {
                                        if on { allowedAlternatives.remove(alt) } else { allowedAlternatives.insert(alt) }
                                    } label: {
                                        Text(alt.providerName)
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
                                    .accessibilityAddTraits(on ? .isSelected : [])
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
                    LabeledContent("Daily limit") {
                        HStack(spacing: 4) {
                            Text("$").foregroundStyle(.secondary)
                            TextField("Daily limit", text: $dailyLimitUSD, prompt: Text("Same as global"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 120)
                        }
                    }
                    LabeledContent("Monthly limit") {
                        HStack(spacing: 4) {
                            Text("$").foregroundStyle(.secondary)
                            TextField("Monthly limit", text: $monthlyLimitUSD, prompt: Text("Same as global"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 120)
                        }
                    }
                    LabeledContent("Per request") {
                        HStack(spacing: 4) {
                            Text("$").foregroundStyle(.secondary)
                            TextField("Per-request limit", text: $perRequestLimitUSD, prompt: Text("Same as global"))
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(width: 120)
                        }
                    }
                    Text("Always applies to cloud routes paid from a wallet (Venice on Base, Boundless on Tempo, Anon Inference). Local is free; NEAR AI bills your NEAR AI key.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                Section("Options") {
                    Picker("Project", selection: $projectID) {
                        Text("Active project").tag(UUID?.none)
                        ForEach(settings.projectProfiles) { profile in
                            Text(profile.name).tag(UUID?.some(profile.id))
                        }
                    }
                    Toggle(isOn: $isPaused) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Pause app")
                            Text("Blocks new requests from \(app.name) and cancels queued ones. Other apps and Local chat keep working.")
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
                Button("Save") {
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
