import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

/// Single-source, provider-extensible cloud routing controller for coding agents.
/// Works across every cloud `Door.MacRoute` (Boundless Tempo/Base/Key, NEAR AI, Venice,
/// Surplus, Anon Inference, Phala, OpenRouter, Prime, Malibu, Pearl, Orbio, OpenGradient, etc.).
@MainActor
enum CloudAgentRoutingController {
    struct PriorityAgent: Identifiable, Sendable {
        let id: String
        let displayName: String
        let subtitle: String
        let supportsBaseX402: Bool
    }

    enum TransportKind: Equatable, Sendable {
        case tokenTor, nearTor, orbioTor, primeTor, pearlTor, grayTor, blackthornTor, alwaysTor, directOnly
    }

    enum AllowanceKind: Equatable, Sendable {
        case tempoBudget, baseX402, perAppDailyCap
    }

    struct RouteDescriptor: Sendable {
        let route: Door.MacRoute
        let shortLabel: String
        let brandAsset: BrandLogoAsset?
        let fallbackSymbol: String
        let cloudTab: SettingsView.CloudProviderTab
        let transport: TransportKind
        let allowance: AllowanceKind
    }

    static let priorityAgents: [PriorityAgent] = [
        .init(
            id: "claude-code",
            displayName: "Claude Code CLI",
            subtitle: "~/.claude/settings.json",
            supportsBaseX402: false
        ),
        .init(
            id: "claude-desktop",
            displayName: "Claude Desktop",
            subtitle: "Code tab + Cloak MCP",
            supportsBaseX402: false
        ),
        .init(
            id: "pi",
            displayName: "Pi",
            subtitle: "~/.pi/agent/models.json",
            supportsBaseX402: true
        ),
        .init(
            id: "omp",
            displayName: "Oh My Pi (omp)",
            subtitle: "~/.omp/agent/models.yml",
            supportsBaseX402: true
        ),
        .init(
            id: "t3-desktop",
            displayName: "T3 Desktop",
            subtitle: "Claude/Codex drivers + env",
            supportsBaseX402: false
        ),
        .init(
            id: "codex",
            displayName: "ChatGPT / Codex",
            subtitle: "~/.codex/config.toml",
            supportsBaseX402: false
        ),
        .init(
            id: "antigravity",
            displayName: "Antigravity",
            subtitle: "MCP + env profile",
            supportsBaseX402: true
        ),
    ]

    static let presetCapsMicroUSD: [UInt64] = [1_000_000, 5_000_000, 10_000_000, 25_000_000]

    /// Priority ordering of cloud providers; any new `Door.MacRoute` case added later is appended automatically.
    static var allCloudRoutes: [Door.MacRoute] {
        let preferred: [Door.MacRoute] = [
            .tempo, .boundlessX402, .boundlessKey,
            .near, .venice, .surplus, .zkapi,
            .phala, .openRouter, .primeInference, .malibu, .pearl,
            .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified,
            .engy, .deepInfra, .akashMl, .gray, .chutes, .blackthorn, .antseed,
        ]
        var seen = Set<Door.MacRoute>()
        var ordered = preferred.filter { $0.isCloud && seen.insert($0).inserted }
        for route in Door.MacRoute.allCases where route.isCloud && seen.insert(route).inserted {
            ordered.append(route)
        }
        return ordered
    }

    static func descriptor(for route: Door.MacRoute) -> RouteDescriptor {
        switch route {
        case .tempo:
            return .init(
                route: route, shortLabel: "Boundless · Tempo", brandAsset: .boundless,
                fallbackSymbol: "arrow.triangle.branch", cloudTab: .boundless,
                transport: .tokenTor, allowance: .tempoBudget
            )
        case .boundlessX402:
            return .init(
                route: route, shortLabel: "Boundless · Base", brandAsset: .boundless,
                fallbackSymbol: "arrow.triangle.branch", cloudTab: .boundless,
                transport: .tokenTor, allowance: .baseX402
            )
        case .boundlessKey:
            return .init(
                route: route, shortLabel: "Boundless · API key", brandAsset: .boundless,
                fallbackSymbol: "key.fill", cloudTab: .boundless,
                transport: .tokenTor, allowance: .perAppDailyCap
            )
        case .near:
            return .init(
                route: route, shortLabel: "NEAR AI", brandAsset: .near,
                fallbackSymbol: "cpu", cloudTab: .near,
                transport: .nearTor, allowance: .perAppDailyCap
            )
        case .venice:
            return .init(
                route: route, shortLabel: "Venice", brandAsset: .venice,
                fallbackSymbol: "bolt.shield", cloudTab: .venice,
                transport: .tokenTor, allowance: .perAppDailyCap
            )
        case .surplus:
            return .init(
                route: route, shortLabel: "Surplus", brandAsset: .surplus,
                fallbackSymbol: "chart.line.downtrend.xyaxis", cloudTab: .surplus,
                transport: .tokenTor, allowance: .perAppDailyCap
            )
        case .zkapi:
            return .init(
                route: route, shortLabel: "Anon Inference", brandAsset: nil,
                fallbackSymbol: "theatermasks", cloudTab: .zkapi,
                transport: .alwaysTor, allowance: .perAppDailyCap
            )
        case .phala:
            return .init(
                route: route, shortLabel: "Phala", brandAsset: .phala,
                fallbackSymbol: "memorychip", cloudTab: .phala,
                transport: .tokenTor, allowance: .perAppDailyCap
            )
        case .openRouter:
            return .init(
                route: route, shortLabel: "OpenRouter", brandAsset: .openRouter,
                fallbackSymbol: "point.3.connected.trianglepath.dotted", cloudTab: .openRouter,
                transport: .directOnly, allowance: .perAppDailyCap
            )
        case .primeInference:
            return .init(
                route: route, shortLabel: "Prime Intellect", brandAsset: .prime,
                fallbackSymbol: "sparkles", cloudTab: .primeInference,
                transport: .primeTor, allowance: .perAppDailyCap
            )
        case .malibu:
            return .init(
                route: route, shortLabel: "Malibu", brandAsset: .malibu,
                fallbackSymbol: "water.waves", cloudTab: .malibu,
                transport: .directOnly, allowance: .perAppDailyCap
            )
        case .pearl:
            return .init(
                route: route, shortLabel: "Pearl", brandAsset: .pearl,
                fallbackSymbol: "sparkles.rectangle.stack", cloudTab: .pearl,
                transport: .pearlTor, allowance: .perAppDailyCap
            )
        case .orbioIncognito, .orbioGateway:
            return .init(
                route: route, shortLabel: route.providerName, brandAsset: .orbio,
                fallbackSymbol: "circle.dashed.inset.filled", cloudTab: .orbio,
                transport: .orbioTor, allowance: .perAppDailyCap
            )
        case .openGradientPrivate, .openGradientVerified:
            return .init(
                route: route, shortLabel: route.providerName, brandAsset: .openGradient,
                fallbackSymbol: "checkmark.shield", cloudTab: .openGradient,
                transport: .tokenTor, allowance: .perAppDailyCap
            )
        case .engy:
            return .init(
                route: route, shortLabel: "Engy", brandAsset: .engy,
                fallbackSymbol: "bolt.horizontal.circle", cloudTab: .engy,
                transport: .directOnly, allowance: .perAppDailyCap
            )
        case .deepInfra:
            return .init(
                route: route, shortLabel: "DeepInfra", brandAsset: .deepInfra,
                fallbackSymbol: "server.rack", cloudTab: .deepInfra,
                transport: .directOnly, allowance: .perAppDailyCap
            )
        case .akashMl:
            return .init(
                route: route, shortLabel: "AkashML", brandAsset: .akashMl,
                fallbackSymbol: "cloud", cloudTab: .akashMl,
                transport: .directOnly, allowance: .perAppDailyCap
            )
        case .gray:
            return .init(
                route: route, shortLabel: "Gray.ai", brandAsset: .gray,
                fallbackSymbol: "shield.lefthalf.filled", cloudTab: .gray,
                transport: .grayTor, allowance: .perAppDailyCap
            )
        case .chutes:
            return .init(
                route: route, shortLabel: "Chutes", brandAsset: .chutes,
                fallbackSymbol: "lock.shield", cloudTab: .chutes,
                transport: .directOnly, allowance: .perAppDailyCap
            )
        case .blackthorn:
            return .init(
                route: route, shortLabel: "Blackthorn", brandAsset: .blackthorn,
                fallbackSymbol: "lock.shield", cloudTab: .blackthorn,
                transport: .blackthornTor, allowance: .perAppDailyCap
            )
        case .antseed:
            return .init(
                route: route, shortLabel: "Antseed", brandAsset: .antseed,
                fallbackSymbol: "leaf.fill", cloudTab: .wallets,
                transport: .directOnly, allowance: .perAppDailyCap
            )
        case .local:
            return .init(
                route: route, shortLabel: "Local", brandAsset: nil,
                fallbackSymbol: "laptopcomputer", cloudTab: .wallets,
                transport: .directOnly, allowance: .perAppDailyCap
            )
        }
    }

    static func selectedRoute(settings: AppSettings) -> Door.MacRoute {
        let route = settings.cloudAgentRoute
        return route.isCloud ? route : .tempo
    }

    static func isActive(settings: AppSettings, door: Door) -> Bool {
        guard !settings.offlineSessionEnforced, !settings.doorPaused else { return false }
        let selected = selectedRoute(settings: settings)
        guard AppSettings.doorRouteRefusal(for: selected, in: .standard) == nil else {
            return false
        }
        if settings.cloudAgentRoutingEnabled { return true }
        return door.apps.contains {
            !$0.policy.isPaused && !$0.policy.localOnly && door.effectiveRoute(for: $0).isCloud
        }
    }

    static func routedAppCount(door: Door) -> Int {
        door.apps.filter {
            !$0.policy.isPaused && !$0.policy.localOnly && door.effectiveRoute(for: $0).isCloud
        }.count
    }

    static func supportsBaseX402(toolID: String) -> Bool {
        priorityAgents.first { $0.id == toolID }?.supportsBaseX402 ?? true
    }

    static func effectiveRouteForTool(toolID: String, route: Door.MacRoute) -> Door.MacRoute {
        if route == .boundlessX402 && !supportsBaseX402(toolID: toolID) {
            return .tempo
        }
        return route
    }

    static func isTorEnabled(for route: Door.MacRoute, settings: AppSettings) -> Bool {
        switch descriptor(for: route).transport {
        case .tokenTor: settings.tokenTor
        case .nearTor: settings.nearTor
        case .orbioTor: settings.orbioTor
        case .primeTor: settings.primeTor
        case .pearlTor: settings.pearlTor
        case .grayTor: settings.grayViaTor
        case .blackthornTor: settings.blackthornTor
        case .alwaysTor: true
        case .directOnly: false
        }
    }

    static func canToggleTor(for route: Door.MacRoute, settings: AppSettings) -> Bool {
        if settings.offlineSessionEnforced { return false }
        if settings.paranoidModeEnabled || settings.securityProfile.enforcesTorAndCover {
            return false
        }
        switch descriptor(for: route).transport {
        case .alwaysTor, .directOnly: return false
        default: return true
        }
    }

    static func setTorEnabled(
        _ enabled: Bool,
        for route: Door.MacRoute,
        settings: AppSettings,
        supervisor: Supervisor,
        boundless: BoundlessMode?
    ) {
        guard canToggleTor(for: route, settings: settings) else { return }
        switch descriptor(for: route).transport {
        case .tokenTor:
            settings.tokenTor = enabled
            boundless?.tokenTorChanged()
        case .nearTor: settings.nearTor = enabled
        case .orbioTor: settings.orbioTor = enabled
        case .primeTor: settings.primeTor = enabled
        case .pearlTor: settings.pearlTor = enabled
        case .grayTor: settings.grayViaTor = enabled
        case .blackthornTor: settings.blackthornTor = enabled
        case .alwaysTor, .directOnly: return
        }
        if enabled && settings.effectiveSecurityProfile.allowsAnyCloud
            && supervisor.phase != .running && supervisor.phase.state != .preparing {
            supervisor.send(.start)
        }
    }

    static func statusSummary(settings: AppSettings, door: Door, supervisor: Supervisor) -> String {
        if settings.offlineSessionEnforced { return "Offline Session" }
        let route = selectedRoute(settings: settings)
        let desc = descriptor(for: route)
        if settings.paranoidModeEnabled && AppSettings.doorRouteRefusal(for: route, in: .standard) != nil {
            return "Blocked by Paranoid Mode"
        }
        if !isActive(settings: settings, door: door) {
            return "Off · Local"
        }
        let torOn = isTorEnabled(for: route, settings: settings)
        let transport: String
        if torOn {
            transport = supervisor.phase == .running ? "Tor" : "Tor (starting)"
        } else {
            transport = "Cloud Direct"
        }
        return "On · \(desc.shortLabel) · \(transport)"
    }

    static func allowanceSummary(for route: Door.MacRoute, door: Door, settings: AppSettings) -> (label: String, depletedCount: Int) {
        if route == .tempo {
            let tempoApps = door.apps.filter {
                !$0.policy.isPaused && !$0.policy.localOnly && door.effectiveRoute(for: $0) == .tempo
            }
            let allowances = tempoApps.compactMap(\.policy.tempoAllowance)
            let depleted = allowances.filter { $0.remaining == 0 }.count
            if allowances.isEmpty { return ("Standard Spend Guard", 0) }
            if depleted > 0 {
                return (depleted == 1 ? "1 app budget used" : "\(depleted) budgets used", depleted)
            }
            if let lowest = allowances.min(by: { $0.remaining < $1.remaining }) {
                let left = ArcUSDC(microUnits: lowest.remaining).formattedUSD
                let cap = ArcUSDC(microUnits: lowest.limit).formattedUSD
                return (allowances.count == 1 ? "\(left) of \(cap) left" : "\(left) min left (\(cap)/app)", 0)
            }
            return ("Standard Spend Guard", 0)
        }
        let cloudApps = door.apps.filter {
            !$0.policy.isPaused && !$0.policy.localOnly && door.effectiveRoute(for: $0).isCloud
        }
        let dailyCaps = cloudApps.compactMap(\.policy.dailyLimitMicroUSD)
        if let cap = dailyCaps.min() {
            return ("\(ArcUSDC(microUnits: cap).formattedUSD)/day per app", 0)
        }
        let policy = AppSettings.spendPolicy(in: .standard)
        if policy.enabled && policy.dailyLimitMicroUSD > 0 {
            return ("Spend Guard: \(ArcUSDC(microUnits: policy.dailyLimitMicroUSD).formattedUSD)/day", 0)
        }
        return ("Standard limits", 0)
    }

    private static func syncDoorPayment(for route: Door.MacRoute, settings: AppSettings) {
        if let matching = DoorPayment.allCases.first(where: { $0.macRoute == route }) {
            settings.doorPayment = matching
        }
        switch route {
        case .tempo: settings.boundlessRail = .tempo
        case .boundlessX402:
            if !settings.boundlessRail.isBase { settings.boundlessRail = .base }
        case .boundlessKey: settings.boundlessRail = .key
        default: break
        }
    }

    @discardableResult
    static func setEnabled(
        _ enable: Bool,
        route: Door.MacRoute? = nil,
        settings: AppSettings,
        door: Door,
        supervisor: Supervisor,
        boundless: BoundlessMode?
    ) -> String? {
        if enable {
            if settings.offlineSessionEnforced {
                return "End Offline Session before enabling cloud routing."
            }
            let target = (route?.isCloud == true ? route! : selectedRoute(settings: settings))
            if settings.paranoidModeEnabled
                && AppSettings.doorRouteRefusal(for: target, in: .standard) != nil {
                return "\(descriptor(for: target).shortLabel) requires turning off Paranoid Mode "
                    + "(or switch to Anon Inference / NEAR AI)."
            }
            if !settings.paranoidModeEnabled
                && AppSettings.doorRouteRefusal(for: target, in: .standard) != nil {
                settings.securityProfile = .privateCloud
            }
            if !settings.doorPayment.macRoute.isCloud {
                settings.cloudSavedDoorPayment = settings.doorPayment
            }
            settings.cloudAgentRoute = target
            settings.cloudAgentRoutingEnabled = true
            syncDoorPayment(for: target, settings: settings)
            settings.doorPaused = false

            let suspended = Set(settings.cloudSuspendedAppIDs)
            for app in door.apps {
                let wasSuspended = suspended.contains(app.id)
                let configuredCloud = app.policy.route?.isCloud == true
                if (wasSuspended || configuredCloud) && app.policy.localOnly {
                    _ = door.updateAppPolicy(app.id) { $0.localOnly = false }
                }
            }
            settings.cloudSuspendedAppIDs = []
            if isTorEnabled(for: target, settings: settings)
                && supervisor.phase != .running && supervisor.phase.state != .preparing {
                supervisor.send(.start)
            }
            return nil
        } else {
            boundless?.endVerification()
            settings.cloudAgentRoutingEnabled = false
            let saved = settings.cloudSavedDoorPayment
            let fallback: DoorPayment = (saved != nil && !saved!.macRoute.isCloud
                && saved!.isAllowed(in: settings.effectiveSecurityProfile))
                ? saved!
                : .local
            settings.doorPayment = fallback

            var suspendedIDs: [UUID] = []
            for app in door.apps where !app.policy.localOnly && door.effectiveRoute(for: app).isCloud {
                if door.updateAppPolicy(app.id, { $0.localOnly = true }) {
                    suspendedIDs.append(app.id)
                }
            }
            if !suspendedIDs.isEmpty {
                let merged = Array(Set(settings.cloudSuspendedAppIDs + suspendedIDs))
                settings.cloudSuspendedAppIDs = merged
            }
            return nil
        }
    }

    @discardableResult
    static func selectRoute(
        _ route: Door.MacRoute,
        settings: AppSettings,
        door: Door,
        supervisor: Supervisor,
        boundless: BoundlessMode?
    ) -> String? {
        guard route.isCloud else { return nil }
        settings.cloudAgentRoute = route
        if route != .boundlessX402 {
            boundless?.endTask()
        }
        syncDoorPayment(for: route, settings: settings)
        guard isActive(settings: settings, door: door) else { return nil }
        if settings.paranoidModeEnabled && AppSettings.doorRouteRefusal(for: route, in: .standard) != nil {
            return "\(descriptor(for: route).shortLabel) requires turning off Paranoid Mode."
        }
        var keptOnTempo = 0
        for app in door.apps where app.policy.route?.isCloud == true {
            let needsMessagesOrResponses = route == .boundlessX402
                && ["Claude Code", "Claude Desktop", "ChatGPT", "T3 Desktop"].contains(app.name)
            if needsMessagesOrResponses {
                keptOnTempo += 1
                if app.policy.route != .tempo {
                    _ = door.updateAppPolicy(app.id) { $0.route = .tempo }
                }
            } else if app.policy.route != route {
                _ = door.updateAppPolicy(app.id) { $0.route = route }
            }
        }
        if isTorEnabled(for: route, settings: settings)
            && supervisor.phase != .running && supervisor.phase.state != .preparing {
            supervisor.send(.start)
        }
        if keptOnTempo > 0 {
            return "Base x402 is text Chat Completions only; Claude/Codex/T3 stayed on Boundless Tempo."
        }
        return nil
    }

    @discardableResult
    static func applyAllowance(
        microUSD: UInt64?,
        for route: Door.MacRoute,
        to door: Door,
        settings: AppSettings
    ) -> Int {
        var count = 0
        for app in door.apps {
            let appRoute = app.policy.route ?? selectedRoute(settings: settings)
            guard appRoute.isCloud else { continue }
            if route == .tempo {
                guard appRoute == .tempo else { continue }
                let next = microUSD.map { AgentAppPolicy.TempoAllowance(microUSD: $0) }
                if door.updateAppPolicy(app.id, { $0.tempoAllowance = next }) { count += 1 }
            } else {
                if door.updateAppPolicy(app.id, { $0.dailyLimitMicroUSD = microUSD }) { count += 1 }
            }
        }
        return count
    }

    @discardableResult
    static func resetDepletedTempoAllowances(in door: Door) -> Int {
        var count = 0
        for app in door.apps {
            guard let existing = app.policy.tempoAllowance, existing.remaining < existing.limit else {
                continue
            }
            if door.updateAppPolicy(app.id, { $0.tempoAllowance = .init(microUSD: existing.limit) }) {
                count += 1
            }
        }
        return count
    }

    static func connectPolicy(
        toolID: String,
        route: Door.MacRoute,
        tempoAllowance: AgentAppPolicy.TempoAllowance?,
        dailyCapMicroUSD: UInt64?
    ) -> AgentAppPolicy {
        var policy = AgentAppPolicy.default
        let resolved = effectiveRouteForTool(toolID: toolID, route: route)
        policy.route = resolved
        policy.localOnly = false
        policy.pinnedToMenuBar = true
        if resolved == .tempo {
            policy.tempoAllowance = tempoAllowance
        } else if let dailyCapMicroUSD {
            policy.dailyLimitMicroUSD = dailyCapMicroUSD
        }
        return policy
    }
}

/// Extensible Cloud Routing master toggle, provider selector, Tor/Cloud switch, and
/// payment allowance controls embedded in the macOS top menu bar popover (`MenuPanelView`).
struct CloudRoutingMenuCard: View {
    let supervisor: Supervisor
    @Bindable var settings: AppSettings
    let door: Door
    let state: MenuPanelController.PanelState
    let onOpenConnectedApps: () -> Void
    let onOpenCloudProvider: (SettingsView.CloudProviderTab) -> Void
    let dismiss: () -> Void

    @State private var feedback: String?
    @State private var customBudgetText = ""
    @State private var customBudgetError: String?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var activeRoute: Door.MacRoute {
        CloudAgentRoutingController.selectedRoute(settings: settings)
    }
    private var desc: CloudAgentRoutingController.RouteDescriptor {
        CloudAgentRoutingController.descriptor(for: activeRoute)
    }
    private var isActive: Bool {
        CloudAgentRoutingController.isActive(settings: settings, door: door)
    }
    private var toggleBlocked: Bool {
        settings.offlineSessionEnforced
            || (settings.paranoidModeEnabled
                && AppSettings.doorRouteRefusal(for: activeRoute, in: .standard) != nil)
    }

    var body: some View {
        let status = CloudAgentRoutingController.statusSummary(
            settings: settings, door: door, supervisor: supervisor
        )
        let appCount = CloudAgentRoutingController.routedAppCount(door: door)
        let boundless = AppDelegate.current?.boundless
        let torOn = CloudAgentRoutingController.isTorEnabled(for: activeRoute, settings: settings)
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Button {
                    withAnimation(reduceMotion ? nil : Motion.quick) {
                        state.showCloudRoutingDetails.toggle()
                    }
                } label: {
                    HStack(spacing: 8) {
                        providerIcon(size: 16)
                            .frame(width: 24, height: 24)
                            .background(
                                (isActive ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.06)),
                                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                            )
                        VStack(alignment: .leading, spacing: 1) {
                            Text(desc.shortLabel)
                                .font(.callout.weight(.semibold))
                                .foregroundStyle(.primary)
                                .lineLimit(1)
                            Text(status)
                                .font(.caption2)
                                .foregroundStyle(isActive ? Color.green : Color.secondary)
                                .lineLimit(1)
                                .minimumScaleFactor(0.85)
                        }
                        Spacer(minLength: 4)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .tip("Switch cloud provider, toggle Tor/Cloud Direct, and manage spending allowances.")
                Toggle("Cloud Routing", isOn: Binding(
                    get: { isActive },
                    set: { on in
                        feedback = CloudAgentRoutingController.setEnabled(
                            on,
                            route: activeRoute,
                            settings: settings,
                            door: door,
                            supervisor: supervisor,
                            boundless: boundless
                        )
                        if on { state.showCloudRoutingDetails = true }
                    }
                ))
                .labelsHidden()
                .toggleStyle(.switch)
                .controlSize(.small)
                .disabled(toggleBlocked)
                .accessibilityLabel("Route coding agents through \(desc.shortLabel)")
            }

            if isActive || state.showCloudRoutingDetails {
                Divider().opacity(0.35)
                // Provider menu + Tor/Cloud Direct toggle
                HStack(spacing: 6) {
                    Menu {
                        ForEach(CloudAgentRoutingController.allCloudRoutes) { route in
                            let itemDesc = CloudAgentRoutingController.descriptor(for: route)
                            Button {
                                feedback = CloudAgentRoutingController.selectRoute(
                                    route,
                                    settings: settings,
                                    door: door,
                                    supervisor: supervisor,
                                    boundless: boundless
                                )
                            } label: {
                                if route == activeRoute {
                                    Label(itemDesc.shortLabel, systemImage: "checkmark")
                                } else {
                                    Text(itemDesc.shortLabel)
                                }
                            }
                        }
                    } label: {
                        HStack(spacing: 4) {
                            Text(desc.shortLabel)
                                .font(.caption2.weight(.semibold))
                                .lineLimit(1)
                            Image(systemName: "chevron.up.chevron.down")
                                .font(.system(size: 8, weight: .semibold))
                        }
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(Color.primary.opacity(0.07), in: Capsule())
                    }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    .disabled(settings.offlineSessionEnforced)

                    Spacer(minLength: 4)
                    transportTogglePill(torOn: torOn)
                }

                // Quick Boundless rail pills when any Boundless rail is active
                if activeRoute.isBoundless {
                    HStack(spacing: 4) {
                        ForEach(
                            [Door.MacRoute.tempo, .boundlessX402, .boundlessKey],
                            id: \.self
                        ) { railRoute in
                            let selected = activeRoute == railRoute
                            let label = railRoute == .tempo ? "Tempo"
                                : (railRoute == .boundlessX402 ? "Base x402" : "API key")
                            Button {
                                feedback = CloudAgentRoutingController.selectRoute(
                                    railRoute,
                                    settings: settings,
                                    door: door,
                                    supervisor: supervisor,
                                    boundless: boundless
                                )
                            } label: {
                                Text(label)
                                    .font(.caption2.weight(selected ? .semibold : .medium))
                                    .foregroundStyle(selected ? Color.white : Color.primary)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 3)
                                    .background(
                                        selected ? Color.accentColor : Color.primary.opacity(0.07),
                                        in: Capsule()
                                    )
                            }
                            .buttonStyle(.plain)
                            .disabled(settings.offlineSessionEnforced)
                        }
                        Spacer(minLength: 0)
                    }
                }

                if torOn && isActive && supervisor.phase != .running {
                    HStack(spacing: 6) {
                        Text(supervisor.phase.state == .preparing ? "Starting Tor…" : "Tor is off")
                            .font(.caption2)
                            .foregroundStyle(.orange)
                        Spacer(minLength: 4)
                        if supervisor.phase.state != .preparing {
                            Button("Start Tor") { supervisor.send(.start) }
                                .controlSize(.mini)
                        }
                    }
                }

                allowanceSection(boundless: boundless)

                if let feedback {
                    Text(feedback)
                        .font(.caption2)
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }

                Divider().opacity(0.35)
                HStack(spacing: 6) {
                    let countText = appCount == 0
                        ? "No coding agents wired yet"
                        : "\(appCount) \(appCount == 1 ? "agent" : "agents") on cloud"
                    Text(countText)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    Button("Connect Agents…") {
                        dismiss()
                        onOpenConnectedApps()
                    }
                    .controlSize(.mini)
                    Button("Settings…") {
                        dismiss()
                        onOpenCloudProvider(desc.cloudTab)
                    }
                    .controlSize(.mini)
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(
            (isActive ? Color.accentColor.opacity(0.09) : Color.primary.opacity(0.05)),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(
                    isActive ? Color.accentColor.opacity(0.28) : Color.primary.opacity(0.08),
                    lineWidth: 0.75
                )
        )
    }

    @ViewBuilder
    private func providerIcon(size: CGFloat) -> some View {
        if let asset = desc.brandAsset {
            BrandLogoView(asset: asset, size: size)
        } else {
            Image(systemName: desc.fallbackSymbol)
                .font(.system(size: size * 0.85, weight: .semibold))
                .foregroundStyle(.secondary)
        }
    }

    private func transportTogglePill(torOn: Bool) -> some View {
        let canToggle = CloudAgentRoutingController.canToggleTor(for: activeRoute, settings: settings)
        let purple = Color(red: 0.62, green: 0.36, blue: 0.88)
        let text: String = switch desc.transport {
        case .alwaysTor: "Tor"
        case .directOnly: "Cloud"
        default: torOn ? "Tor" : "Cloud"
        }
        return Button {
            CloudAgentRoutingController.setTorEnabled(
                !torOn,
                for: activeRoute,
                settings: settings,
                supervisor: supervisor,
                boundless: AppDelegate.current?.boundless
            )
        } label: {
            HStack(spacing: 3) {
                Image(systemName: torOn ? "network.badge.shield.half.filled" : "bolt.horizontal.fill")
                    .font(.system(size: 9, weight: .semibold))
                Text(text)
                    .font(.caption2.weight(.semibold))
            }
            .foregroundStyle(torOn ? purple : Color.secondary)
            .padding(.horizontal, 7)
            .padding(.vertical, 3)
            .background(
                torOn ? purple.opacity(0.16) : Color.primary.opacity(0.07),
                in: Capsule()
            )
        }
        .buttonStyle(.plain)
        .disabled(!canToggle)
        .tip(canToggle
            ? (torOn
                ? "Routing \(desc.shortLabel) over Tor. Click to switch to Cloud Direct HTTPS."
                : "Routing \(desc.shortLabel) via Cloud Direct HTTPS. Click to switch to Tor.")
            : (torOn ? "\(desc.shortLabel) always routes over Tor." : "\(desc.shortLabel) uses Cloud Direct HTTPS."))
    }

    @ViewBuilder
    private func allowanceSection(boundless: BoundlessMode?) -> some View {
        switch desc.allowance {
        case .baseX402:
            if let session = boundless?.taskSession, session.live {
                TimelineView(.periodic(from: .now, by: 1)) { _ in
                    HStack(spacing: 6) {
                        VStack(alignment: .leading, spacing: 1) {
                            Text("1h Session · \(session.name)")
                                .font(.caption2.weight(.semibold))
                                .lineLimit(1)
                            HStack(spacing: 4) {
                                Text("\(BoundlessRail.base.money(session.remaining)) left")
                                Text("·")
                                Text(session.ends, style: .timer)
                            }
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(.secondary)
                        }
                        Spacer(minLength: 4)
                        Button("Stop") { boundless?.endTask() }
                            .controlSize(.mini)
                    }
                }
            } else {
                let policy = AppSettings.spendPolicy(in: .standard)
                let perCall = ArcUSDC(
                    microUnits: policy.enabled ? policy.perCallLimitMicroUSD : BoundlessPayment.maxPerRequest
                ).formattedUSD
                Text("Per-request cap: \(perCall) · 1h custom caps on approval")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
        case .tempoBudget, .perAppDailyCap:
            let summary = CloudAgentRoutingController.allowanceSummary(
                for: activeRoute, door: door, settings: settings
            )
            let capTitle = desc.allowance == .tempoBudget ? "Allowance" : "Daily cap"
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 6) {
                    Text(capTitle)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Text(summary.label)
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(summary.depletedCount > 0 ? Color.orange : Color.primary)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    if summary.depletedCount > 0 {
                        Button("Reset") {
                            let n = CloudAgentRoutingController.resetDepletedTempoAllowances(in: door)
                            feedback = n > 0 ? "Reset \(n) Tempo budget(s)." : nil
                        }
                        .controlSize(.mini)
                    } else if activeRoute == .boundlessKey {
                        Button("20% Off") {
                            dismiss()
                            onOpenCloudProvider(.boundless)
                        }
                        .controlSize(.mini)
                    }
                }
                HStack(spacing: 4) {
                    budgetChip("Std", micros: nil)
                    budgetChip("$1", micros: 1_000_000)
                    budgetChip("$5", micros: 5_000_000)
                    budgetChip("$10", micros: 10_000_000)
                    budgetChip("$25", micros: 25_000_000)
                    Button("Custom") {
                        withAnimation(reduceMotion ? nil : Motion.quick) {
                            state.showCloudCustomCap.toggle()
                        }
                    }
                    .font(.caption2.weight(.medium))
                    .buttonStyle(.borderless)
                    .padding(.horizontal, 5)
                    .padding(.vertical, 2)
                    .background(
                        state.showCloudCustomCap
                            ? Color.accentColor.opacity(0.18)
                            : Color.primary.opacity(0.06),
                        in: RoundedRectangle(cornerRadius: 5, style: .continuous)
                    )
                }
                if state.showCloudCustomCap {
                    HStack(spacing: 5) {
                        Text("$").font(.caption).foregroundStyle(.secondary)
                        TextField("USD", text: $customBudgetText, prompt: Text("e.g. 50"))
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .font(.caption.monospacedDigit())
                            .frame(width: 76)
                        Button("Apply") { applyCustomBudget() }
                            .controlSize(.mini)
                            .buttonStyle(.cloakProminent)
                    }
                    if let customBudgetError {
                        Text(customBudgetError)
                            .font(.caption2)
                            .foregroundStyle(.red)
                    }
                }
            }
        }
    }

    private func budgetChip(_ title: String, micros: UInt64?) -> some View {
        Button(title) {
            let n = CloudAgentRoutingController.applyAllowance(
                microUSD: micros, for: activeRoute, to: door, settings: settings
            )
            let capText = micros.map { ArcUSDC(microUnits: $0).formattedUSD } ?? "Standard limits"
            let kind = desc.allowance == .tempoBudget ? "budget" : "daily cap"
            feedback = n > 0
                ? "Set \(capText) \(kind) on \(n) connected \(n == 1 ? "app" : "apps")."
                : "Connect a coding agent to apply \(capText)."
        }
        .font(.caption2.weight(.medium).monospacedDigit())
        .buttonStyle(.borderless)
        .padding(.horizontal, 5)
        .padding(.vertical, 2)
        .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
    }

    private func applyCustomBudget() {
        let trimmed = customBudgetText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let parsed = ArcUSDC.parseUSD(trimmed), parsed.microUnits > 0 else {
            customBudgetError = "Enter a USD amount greater than $0."
            return
        }
        customBudgetError = nil
        let n = CloudAgentRoutingController.applyAllowance(
            microUSD: parsed.microUnits, for: activeRoute, to: door, settings: settings
        )
        let label = ArcUSDC(microUnits: parsed.microUnits).formattedUSD
        feedback = n > 0
            ? "Applied \(label)/app to \(n) connected \(n == 1 ? "app" : "apps")."
            : "Connect a coding agent to apply \(label)."
        state.showCloudCustomCap = false
    }
}

/// Extensible 1-click "Connect Coding Agents" section in Connected Apps (`AgentsView`).
/// Supports Boundless (Tempo / Base x402 / API key) AND every other cloud provider in Cloak.
struct CloudAgentQuickConnectSection: View {
    @Bindable var settings: AppSettings
    let door: Door
    let supervisor: Supervisor
    let detectedTools: [DetectedCodingTool]
    let wiredToolIDs: Set<String>
    let busyToolIDs: Set<String>
    let onConnect: (DetectedCodingTool, AgentAppPolicy) -> Void
    let onConnectAll: ([DetectedCodingTool], Door.MacRoute, AgentAppPolicy.TempoAllowance?, UInt64?) -> Void
    let onSwitchExisting: (AgentApp, Door.MacRoute, AgentAppPolicy.TempoAllowance?, UInt64?) -> Void
    let onOpenCloudProvider: (SettingsView.CloudProviderTab) -> Void

    @State private var selectedRoute: Door.MacRoute = CloudAgentRoutingController.selectedRoute(
        settings: AppSettings.standard
    )
    @State private var tempoAllowance: AgentAppPolicy.TempoAllowance? = .init(microUSD: 10_000_000)
    @State private var tempoBudgetValid = true
    @State private var dailyCapPreset: UInt64 = 0
    @State private var customDailyText = ""
    @State private var statusMessage: String?

    private static let customTag: UInt64 = .max

    private var desc: CloudAgentRoutingController.RouteDescriptor {
        CloudAgentRoutingController.descriptor(for: selectedRoute)
    }
    private var isCloudOn: Bool {
        CloudAgentRoutingController.isActive(settings: settings, door: door)
    }
    private var resolvedDailyCap: (micros: UInt64?, valid: Bool) {
        if dailyCapPreset == 0 { return (nil, true) }
        if dailyCapPreset != Self.customTag { return (dailyCapPreset, true) }
        let trimmed = customDailyText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let parsed = ArcUSDC.parseUSD(trimmed), parsed.microUnits > 0 else {
            return (nil, false)
        }
        return (parsed.microUnits, true)
    }
    private var budgetReady: Bool {
        switch desc.allowance {
        case .tempoBudget: tempoBudgetValid
        case .baseX402: true
        case .perAppDailyCap: resolvedDailyCap.valid
        }
    }

    var body: some View {
        let byID = Dictionary(uniqueKeysWithValues: detectedTools.map { ($0.id, $0) })
        let detectedPriority = CloudAgentRoutingController.priorityAgents.compactMap { byID[$0.id] }
        let notYetWired = detectedPriority.filter { !wiredToolIDs.contains($0.id) }
        let torOn = CloudAgentRoutingController.isTorEnabled(for: selectedRoute, settings: settings)
        let canToggleTor = CloudAgentRoutingController.canToggleTor(for: selectedRoute, settings: settings)
        let blocked = settings.offlineSessionEnforced
            || (settings.paranoidModeEnabled
                && AppSettings.doorRouteRefusal(for: selectedRoute, in: .standard) != nil)

        Section {
            AdaptiveSplitRow(spacing: 10, verticalSpacing: 6, trailingWrap: .trailing) {
                HStack(spacing: 8) {
                    if let asset = desc.brandAsset {
                        BrandLogoView(asset: asset, size: 18)
                    } else {
                        Image(systemName: desc.fallbackSymbol).foregroundStyle(.secondary)
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Quick Connect · \(desc.shortLabel)")
                            .font(.callout.weight(.semibold))
                        Text(CloudAgentRoutingController.statusSummary(
                            settings: settings, door: door, supervisor: supervisor
                        ))
                        .font(.caption)
                        .foregroundStyle(isCloudOn ? Color.green : Color.secondary)
                    }
                }
            } trailing: {
                HStack(spacing: 8) {
                    if !settings.effectiveSecurityProfile.allowsTokenInference
                        && !settings.offlineSessionEnforced && !settings.paranoidModeEnabled {
                        Button("Switch to Cloud Mode") {
                            settings.securityProfile = .privateCloud
                        }
                        .controlSize(.small)
                    }
                    Toggle("Cloud Routing", isOn: Binding(
                        get: { isCloudOn },
                        set: { on in
                            statusMessage = CloudAgentRoutingController.setEnabled(
                                on,
                                route: selectedRoute,
                                settings: settings,
                                door: door,
                                supervisor: supervisor,
                                boundless: AppDelegate.current?.boundless
                            )
                        }
                    ))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .disabled(blocked)
                }
            }

            // Extensible Cloud Provider picker + Tor / Cloud Direct switch
            AdaptiveSplitRow(spacing: 10, verticalSpacing: 6, trailingWrap: .trailing) {
                Picker("Cloud provider", selection: $selectedRoute) {
                    ForEach(CloudAgentRoutingController.allCloudRoutes) { route in
                        Text(CloudAgentRoutingController.descriptor(for: route).shortLabel)
                            .tag(route)
                    }
                }
                .frame(maxWidth: 280)
            } trailing: {
                HStack(spacing: 8) {
                    if canToggleTor {
                        Toggle("Over Tor", isOn: Binding(
                            get: { torOn },
                            set: { on in
                                CloudAgentRoutingController.setTorEnabled(
                                    on,
                                    for: selectedRoute,
                                    settings: settings,
                                    supervisor: supervisor,
                                    boundless: AppDelegate.current?.boundless
                                )
                            }
                        ))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .tip("On: route \(desc.shortLabel) over Tor. Off: Cloud Direct HTTPS.")
                    } else {
                        Text(torOn ? "Tor (always)" : "Cloud Direct")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Button(selectedRoute == .boundlessKey ? "API Key & 20% Off…" : "Provider Settings…") {
                        onOpenCloudProvider(desc.cloudTab)
                    }
                    .controlSize(.small)
                }
            }
            .onChange(of: selectedRoute) { _, next in
                statusMessage = CloudAgentRoutingController.selectRoute(
                    next,
                    settings: settings,
                    door: door,
                    supervisor: supervisor,
                    boundless: AppDelegate.current?.boundless
                )
            }
            .onChange(of: settings.cloudAgentRoute) { _, next in
                if next.isCloud && selectedRoute != next {
                    selectedRoute = next
                }
            }

            // Provider-appropriate allowance picker
            if desc.allowance == .tempoBudget {
                TempoBudgetPicker(allowance: $tempoAllowance, isValid: $tempoBudgetValid)
            } else if desc.allowance == .baseX402 {
                Text("Base x402 pays per request with custom 1-hour caps ($0.25–$25 or custom). "
                    + "Claude Code, Claude Desktop, Codex, and T3 Desktop auto-route via Boundless Tempo.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                dailyCapPickerRow
            }

            if torOn && settings.effectiveSecurityProfile.allowsAnyCloud && supervisor.phase != .running {
                InlineStartTorBanner(
                    message: "Tor is off — start Tor or turn Over Tor off for Cloud Direct mode.",
                    supervisor: supervisor,
                    settings: settings
                )
            }

            // 7 flagship coding agents with 1-click connect
            VStack(alignment: .leading, spacing: 6) {
                ForEach(CloudAgentRoutingController.priorityAgents) { agent in
                    agentRow(agent: agent, detected: byID[agent.id], blocked: blocked)
                }
            }
            .padding(.vertical, 2)

            if !notYetWired.isEmpty {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
                    Text("Wires detected coding agents with reversible backups and pins them to the menu bar.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    Button("Connect All \(notYetWired.count) Detected to \(desc.shortLabel)") {
                        _ = CloudAgentRoutingController.setEnabled(
                            true,
                            route: selectedRoute,
                            settings: settings,
                            door: door,
                            supervisor: supervisor,
                            boundless: AppDelegate.current?.boundless
                        )
                        onConnectAll(
                            notYetWired,
                            selectedRoute,
                            tempoAllowance,
                            resolvedDailyCap.micros
                        )
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(blocked || !budgetReady || !busyToolIDs.isEmpty)
                }
            }

            if let statusMessage {
                Text(statusMessage)
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
        } header: {
            Text("Quick Connect · Coding Agents")
        } footer: {
            Text("Switch providers, toggle Tor vs Cloud Direct, or turn cloud routing off anytime from the Mac top menu bar.")
        }
    }

    @ViewBuilder
    private var dailyCapPickerRow: some View {
        VStack(alignment: .leading, spacing: 5) {
            Picker("Daily cap per app", selection: $dailyCapPreset) {
                Text("Standard Spend Guard").tag(UInt64(0))
                ForEach(CloudAgentRoutingController.presetCapsMicroUSD, id: \.self) { amount in
                    Text("$\(amount / 1_000_000) / day").tag(amount)
                }
                Text("Custom…").tag(Self.customTag)
            }
            if dailyCapPreset == Self.customTag {
                HStack(spacing: 5) {
                    Text("$").foregroundStyle(.secondary)
                    TextField("Custom daily cap (USD)", text: $customDailyText, prompt: Text("e.g. 50.00"))
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.callout.monospacedDigit())
                        .frame(maxWidth: 160)
                    Text("USD / day").font(.callout).foregroundStyle(.secondary)
                }
                if !resolvedDailyCap.valid {
                    Text("Enter a valid USD amount greater than $0 (up to 6 decimals).")
                        .font(.caption)
                        .foregroundStyle(.red)
                }
            }
        }
    }

    @ViewBuilder
    private func agentRow(
        agent: CloudAgentRoutingController.PriorityAgent,
        detected: DetectedCodingTool?,
        blocked: Bool
    ) -> some View {
        let isWired = wiredToolIDs.contains(agent.id)
        let isBusy = busyToolIDs.contains(agent.id)
        let existingApp = door.apps.first { app in
            if let detected {
                return app.name.caseInsensitiveCompare(detected.name) == .orderedSame
            }
            return app.name.caseInsensitiveCompare(agent.displayName) == .orderedSame
        }
        let targetRoute = CloudAgentRoutingController.effectiveRouteForTool(
            toolID: agent.id, route: selectedRoute
        )
        let routedToSelected = existingApp.map {
            !$0.policy.localOnly && !$0.policy.isPaused && door.effectiveRoute(for: $0) == targetRoute
        } ?? false

        AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .trailing) {
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    Text(agent.displayName)
                        .font(.callout.weight(.medium))
                    if isWired && routedToSelected {
                        CalmStatusLabel(CloudAgentRoutingController.descriptor(for: targetRoute).shortLabel, .ready, sep: true)
                    } else if isWired {
                        let current = existingApp.map { door.effectiveRoute(for: $0).providerName } ?? "Wired"
                        CalmStatusLabel(current, .working, sep: true)
                    } else if detected != nil {
                        CalmStatusLabel("Detected", .off, sep: true)
                    } else {
                        Text("Not installed")
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                    }
                }
                Text(detected?.path ?? agent.subtitle)
                    .font(.caption2.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        } trailing: {
            if let existingApp, isWired && !routedToSelected {
                Button("Use \(CloudAgentRoutingController.descriptor(for: targetRoute).shortLabel)") {
                    _ = CloudAgentRoutingController.setEnabled(
                        true,
                        route: selectedRoute,
                        settings: settings,
                        door: door,
                        supervisor: supervisor,
                        boundless: AppDelegate.current?.boundless
                    )
                    onSwitchExisting(
                        existingApp,
                        targetRoute,
                        tempoAllowance,
                        resolvedDailyCap.micros
                    )
                }
                .buttonStyle(.cloakProminent)
                .controlSize(.small)
                .disabled(blocked || !budgetReady)
            } else if isWired && routedToSelected {
                Text("Connected")
                    .font(.caption)
                    .foregroundStyle(.green)
            } else {
                let targetTool = detected ?? DetectedCodingTool(
                    id: agent.id,
                    name: LocalToolDetector.knownSpecs.first { $0.id == agent.id }?.name ?? agent.displayName,
                    path: agent.id
                )
                let connectButton = Button(
                    isBusy ? "Connecting…" : (detected != nil ? "Connect" : "Wire Config")
                ) {
                    _ = CloudAgentRoutingController.setEnabled(
                        true,
                        route: selectedRoute,
                        settings: settings,
                        door: door,
                        supervisor: supervisor,
                        boundless: AppDelegate.current?.boundless
                    )
                    let policy = CloudAgentRoutingController.connectPolicy(
                        toolID: agent.id,
                        route: selectedRoute,
                        tempoAllowance: tempoAllowance,
                        dailyCapMicroUSD: resolvedDailyCap.micros
                    )
                    onConnect(targetTool, policy)
                }
                .controlSize(.small)
                .disabled(isBusy || blocked || !budgetReady)
                if detected != nil {
                    connectButton.buttonStyle(.cloakProminent)
                } else {
                    connectButton.buttonStyle(.bordered)
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.75)
        )
    }
}
