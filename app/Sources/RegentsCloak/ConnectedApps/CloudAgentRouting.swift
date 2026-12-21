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
        let pillLabel: String
        let brandAsset: BrandLogoAsset?
        let fallbackSymbol: String
        let cloudTab: SettingsView.CloudProviderTab
        let transport: TransportKind
        let allowance: AllowanceKind
    }

    private static func desc(
        _ route: Door.MacRoute,
        _ shortLabel: String,
        pill: String? = nil,
        brand: BrandLogoAsset? = nil,
        symbol: String,
        tab: SettingsView.CloudProviderTab,
        transport: TransportKind = .directOnly,
        allowance: AllowanceKind = .perAppDailyCap
    ) -> RouteDescriptor {
        RouteDescriptor(
            route: route,
            shortLabel: shortLabel,
            pillLabel: pill ?? shortLabel,
            brandAsset: brand,
            fallbackSymbol: symbol,
            cloudTab: tab,
            transport: transport,
            allowance: allowance
        )
    }

    static let priorityAgents: [PriorityAgent] = [
        .init(id: "claude-code", displayName: "Claude Code CLI", subtitle: "~/.claude/settings.json"),
        .init(id: "claude-desktop", displayName: "Claude Desktop", subtitle: "Code tab + Cloak MCP"),
        .init(id: "pi", displayName: "Pi", subtitle: "~/.pi/agent/models.json"),
        .init(id: "omp", displayName: "Oh My Pi (omp)", subtitle: "~/.omp/agent/models.yml"),
        .init(id: "t3-desktop", displayName: "T3 Desktop", subtitle: "Claude/Codex drivers + env"),
        .init(id: "codex", displayName: "ChatGPT / Codex", subtitle: "~/.codex/config.toml"),
        .init(id: "antigravity", displayName: "Antigravity", subtitle: "MCP + env profile"),
    ]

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
            desc(route, "Boundless · Tempo", pill: "Tempo", brand: .boundless,
                 symbol: "arrow.triangle.branch", tab: .boundless, transport: .tokenTor, allowance: .tempoBudget)
        case .boundlessX402:
            desc(route, "Boundless · Base", pill: "Base", brand: .boundless,
                 symbol: "arrow.triangle.branch", tab: .boundless, transport: .tokenTor, allowance: .baseX402)
        case .boundlessKey:
            desc(route, "Boundless · API key", pill: "Boundless Key", brand: .boundless,
                 symbol: "key.fill", tab: .boundless, transport: .tokenTor)
        case .near:
            desc(route, "NEAR AI", pill: "NEAR", brand: .near, symbol: "cpu", tab: .near, transport: .nearTor)
        case .venice:
            desc(route, "Venice", brand: .venice, symbol: "bolt.shield", tab: .venice, transport: .tokenTor)
        case .surplus:
            desc(route, "Surplus", brand: .surplus, symbol: "chart.line.downtrend.xyaxis", tab: .surplus, transport: .tokenTor)
        case .zkapi:
            desc(route, "Anon Inference", pill: "Anon", symbol: "theatermasks", tab: .zkapi, transport: .alwaysTor)
        case .phala:
            desc(route, "Phala", brand: .phala, symbol: "memorychip", tab: .phala, transport: .tokenTor)
        case .openRouter:
            desc(route, "OpenRouter", brand: .openRouter, symbol: "point.3.connected.trianglepath.dotted", tab: .openRouter)
        case .primeInference:
            desc(route, "Prime Intellect", pill: "Prime", brand: .prime, symbol: "sparkles", tab: .primeInference, transport: .primeTor)
        case .malibu:
            desc(route, "Malibu", brand: .malibu, symbol: "water.waves", tab: .malibu)
        case .pearl:
            desc(route, "Pearl", brand: .pearl, symbol: "sparkles.rectangle.stack", tab: .pearl, transport: .pearlTor)
        case .orbioIncognito:
            desc(route, route.providerName, pill: "Orbio", brand: .orbio,
                 symbol: "circle.dashed.inset.filled", tab: .orbio, transport: .orbioTor)
        case .orbioGateway:
            desc(route, route.providerName, pill: "Orbio GW", brand: .orbio,
                 symbol: "circle.dashed.inset.filled", tab: .orbio, transport: .orbioTor)
        case .openGradientPrivate:
            desc(route, route.providerName, pill: "OpenGrad", brand: .openGradient,
                 symbol: "checkmark.shield", tab: .openGradient, transport: .tokenTor)
        case .openGradientVerified:
            desc(route, route.providerName, pill: "OG x402", brand: .openGradient,
                 symbol: "checkmark.shield", tab: .openGradient, transport: .tokenTor)
        case .engy:
            desc(route, "Engy", brand: .engy, symbol: "bolt.horizontal.circle", tab: .engy)
        case .deepInfra:
            desc(route, "DeepInfra", brand: .deepInfra, symbol: "server.rack", tab: .deepInfra)
        case .akashMl:
            desc(route, "AkashML", brand: .akashMl, symbol: "cloud", tab: .akashMl)
        case .gray:
            desc(route, "Gray.ai", pill: "Gray", brand: .gray, symbol: "shield.lefthalf.filled", tab: .gray, transport: .grayTor)
        case .chutes:
            desc(route, "Chutes", brand: .chutes, symbol: "lock.shield", tab: .chutes)
        case .blackthorn:
            desc(route, "Blackthorn", brand: .blackthorn, symbol: "lock.shield", tab: .blackthorn, transport: .blackthornTor)
        case .antseed:
            desc(route, "Antseed", brand: .antseed, symbol: "leaf.fill", tab: .wallets)
        case .local:
            desc(route, "Local", symbol: "laptopcomputer", tab: .wallets)
        }
    }

    static func waterfallTiers(settings: AppSettings) -> [[Door.MacRoute]] {
        settings.cloudWaterfallTiers
    }

    static func waterfallRoutes(settings: AppSettings) -> [Door.MacRoute] {
        settings.cloudWaterfallTiers.flatMap { $0 }
    }

    static func topWaterfallRoutes(settings: AppSettings, limit: Int = 3) -> [Door.MacRoute] {
        let disabled = settings.cloudWaterfallDisabledRoutes
        let enabled = waterfallRoutes(settings: settings).filter { !disabled.contains($0) }
        return Array((enabled.isEmpty ? waterfallRoutes(settings: settings) : enabled).prefix(limit))
    }

    static func pillLabel(for route: Door.MacRoute) -> String {
        descriptor(for: route).pillLabel
    }

    static func weight(for route: Door.MacRoute, settings: AppSettings) -> Int {
        min(max(settings.cloudWaterfallWeights[route] ?? 1, 1), 100)
    }

    static func setWeight(_ value: Int, for route: Door.MacRoute, settings: AppSettings) {
        guard route.isCloud else { return }
        var map = settings.cloudWaterfallWeights
        map[route] = min(max(value, 1), 100)
        settings.cloudWaterfallWeights = map
    }

    static func isDisabled(_ route: Door.MacRoute, settings: AppSettings) -> Bool {
        settings.cloudWaterfallDisabledRoutes.contains(route)
    }

    static func toggleDisabled(
        _ route: Door.MacRoute,
        settings: AppSettings,
        door: Door,
        supervisor: Supervisor,
        boundless: BoundlessMode?
    ) {
        var disabled = settings.cloudWaterfallDisabledRoutes
        if disabled.contains(route) {
            disabled.remove(route)
        } else {
            let activeCount = waterfallRoutes(settings: settings).filter { !disabled.contains($0) }.count
            guard activeCount > 1 else { return }
            disabled.insert(route)
        }
        settings.cloudWaterfallDisabledRoutes = disabled
        let primary = selectedRoute(settings: settings)
        settings.cloudAgentRoute = primary
        syncDoorPayment(for: primary, settings: settings)
        _ = (door, supervisor, boundless)
    }

    static func selectedRoute(settings: AppSettings) -> Door.MacRoute {
        let disabled = settings.cloudWaterfallDisabledRoutes
        let waterfall = waterfallRoutes(settings: settings)
        if let first = waterfall.first(where: { $0.isCloud && !disabled.contains($0) }) {
            return first
        }
        if let first = waterfall.first, first.isCloud {
            return first
        }
        let current = settings.cloudAgentRoute
        return current.isCloud ? current : .tempo
    }

    private static func commitTiers(
        _ rawTiers: [[Door.MacRoute]],
        syncPrimary: Bool,
        settings: AppSettings,
        door: Door,
        supervisor: Supervisor,
        boundless: BoundlessMode?
    ) {
        let tiers = rawTiers.filter { !$0.isEmpty }
        settings.cloudWaterfallTiers = tiers
        if syncPrimary {
            let primary = selectedRoute(settings: settings)
            settings.cloudAgentRoute = primary
            syncDoorPayment(for: primary, settings: settings)
            if primary != .boundlessX402 { boundless?.endTask() }
            if isActive(settings: settings, door: door)
                && isTorEnabled(for: primary, settings: settings)
                && supervisor.phase != .running && supervisor.phase.state != .preparing
            {
                supervisor.send(.start)
            }
        }
    }

    static func stepWaterfallRoute(
        _ route: Door.MacRoute,
        direction: Int,
        settings: AppSettings,
        door: Door,
        supervisor: Supervisor,
        boundless: BoundlessMode?
    ) {
        var tiers = waterfallTiers(settings: settings)
        guard let tIdx = tiers.firstIndex(where: { $0.contains(route) }),
              let rIdx = tiers[tIdx].firstIndex(of: route) else { return }
        if direction < 0 {
            if rIdx > 0 {
                tiers[tIdx].swapAt(rIdx, rIdx - 1)
            } else if tIdx > 0 {
                tiers[tIdx].remove(at: rIdx)
                tiers[tIdx - 1].append(route)
            } else {
                return
            }
        } else {
            if rIdx + 1 < tiers[tIdx].count {
                tiers[tIdx].swapAt(rIdx, rIdx + 1)
            } else if tIdx + 1 < tiers.count {
                tiers[tIdx].remove(at: rIdx)
                tiers[tIdx + 1].insert(route, at: 0)
            } else if tiers[tIdx].count > 1 {
                tiers[tIdx].remove(at: rIdx)
                tiers.append([route])
            } else {
                return
            }
        }
        commitTiers(tiers, syncPrimary: true, settings: settings, door: door, supervisor: supervisor, boundless: boundless)
    }

    static func moveRouteToTier(
        _ route: Door.MacRoute, tierIndex: Int,
        settings: AppSettings, door: Door, supervisor: Supervisor, boundless: BoundlessMode? = nil
    ) {
        var tiers = waterfallTiers(settings: settings)
        guard let srcTier = tiers.firstIndex(where: { $0.contains(route) }),
              let srcIdx = tiers[srcTier].firstIndex(of: route) else { return }
        tiers[srcTier].remove(at: srcIdx)
        if tierIndex >= tiers.count { tiers.append([route]) } else { tiers[max(0, tierIndex)].append(route) }
        commitTiers(tiers, syncPrimary: true, settings: settings, door: door, supervisor: supervisor, boundless: boundless)
    }

    static func moveDraggedRoute(
        _ dragged: Door.MacRoute, before target: Door.MacRoute,
        settings: AppSettings, door: Door, supervisor: Supervisor, boundless: BoundlessMode? = nil
    ) {
        guard dragged != target else { return }
        var tiers = waterfallTiers(settings: settings)
        guard let srcTier = tiers.firstIndex(where: { $0.contains(dragged) }),
              let srcIdx = tiers[srcTier].firstIndex(of: dragged),
              let dstTier = tiers.firstIndex(where: { $0.contains(target) }),
              let dstIdx = tiers[dstTier].firstIndex(of: target) else { return }
        tiers[srcTier].remove(at: srcIdx)
        tiers[dstTier].insert(dragged, at: min(dstIdx, tiers[dstTier].count))
        commitTiers(tiers, syncPrimary: true, settings: settings, door: door, supervisor: supervisor, boundless: boundless)
    }

    static func addWaterfallRoute(_ route: Door.MacRoute, toTier tierIndex: Int, settings: AppSettings) {
        guard route.isCloud else { return }
        var tiers = waterfallTiers(settings: settings)
        guard !tiers.flatMap({ $0 }).contains(route) else { return }
        if tierIndex >= tiers.count { tiers.append([route]) } else { tiers[max(0, tierIndex)].append(route) }
        settings.cloudWaterfallTiers = tiers
    }

    static func removeWaterfallRoute(
        _ route: Door.MacRoute,
        settings: AppSettings, door: Door, supervisor: Supervisor, boundless: BoundlessMode? = nil
    ) {
        var tiers = waterfallTiers(settings: settings)
        guard tiers.reduce(0, { $0 + $1.count }) > 1,
              let tIdx = tiers.firstIndex(where: { $0.contains(route) }),
              let rIdx = tiers[tIdx].firstIndex(of: route) else { return }
        tiers[tIdx].remove(at: rIdx)
        commitTiers(
            tiers, syncPrimary: tIdx == 0 && rIdx == 0,
            settings: settings, door: door, supervisor: supervisor, boundless: boundless
        )
    }

    static func defaultAppsDestinationLabel(settings: AppSettings) -> String {
        if !settings.cloudAgentRoutingEnabled || settings.offlineSessionEnforced {
            return settings.doorPayment.macRoute == .local ? "Local" : settings.doorPayment.shortTitle
        }
        let disabled = settings.cloudWaterfallDisabledRoutes
        let active = waterfallRoutes(settings: settings).filter { !disabled.contains($0) }
        if active.count > 1 {
            return switch settings.cloudWaterfallMode {
            case .waterfall: "Cloud Waterfall"
            case .roundRobin: "Cloud Round-robin"
            case .weightedRoundRobin: "Cloud Weighted"
            }
        }
        return active.first.map { descriptor(for: $0).shortLabel } ?? "Cloud"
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
        let disabled = settings.cloudWaterfallDisabledRoutes
        let activeCount = waterfallRoutes(settings: settings).filter { !disabled.contains($0) }.count
        let modeText = activeCount > 1 ? settings.cloudWaterfallMode.title : desc.shortLabel
        return "On · \(modeText) · \(transport)"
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
        if settings.paranoidModeEnabled && AppSettings.doorRouteRefusal(for: route, in: .standard) != nil {
            return "\(descriptor(for: route).shortLabel) requires turning off Paranoid Mode."
        }
        var disabled = settings.cloudWaterfallDisabledRoutes
        if disabled.remove(route) != nil {
            settings.cloudWaterfallDisabledRoutes = disabled
        }
        var tiers = waterfallTiers(settings: settings)
        if tiers.first?.first != route {
            tiers = tiers.map { $0.filter { $0 != route } }.filter { !$0.isEmpty }
            if tiers.isEmpty { tiers = [[route]] } else { tiers[0].insert(route, at: 0) }
            settings.cloudWaterfallTiers = tiers
        }
        settings.cloudAgentRoute = route
        if route != .boundlessX402 { boundless?.endTask() }
        syncDoorPayment(for: route, settings: settings)
        if isActive(settings: settings, door: door)
            && isTorEnabled(for: route, settings: settings)
            && supervisor.phase != .running && supervisor.phase.state != .preparing
        {
            supervisor.send(.start)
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

    static func connectToCloakPolicy(
        settings: AppSettings,
        door: Door,
        tempoAllowance: AgentAppPolicy.TempoAllowance? = nil,
        dailyCapMicroUSD: UInt64? = nil
    ) -> AgentAppPolicy {
        var policy = AgentAppPolicy.default
        policy.route = nil
        policy.localOnly = !isActive(settings: settings, door: door)
        policy.pinnedToMenuBar = true
        if let tempoAllowance {
            policy.tempoAllowance = tempoAllowance
        }
        if let dailyCapMicroUSD {
            policy.dailyLimitMicroUSD = dailyCapMicroUSD
        }
        return policy
    }
}

private extension View {
    func waterfallBox(
        radius: CGFloat,
        fill: Color,
        stroke: Color,
        lineWidth: CGFloat = 0.75
    ) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        return background(fill, in: shape)
            .overlay(shape.strokeBorder(stroke, lineWidth: lineWidth))
    }
}

/// Extensible Cloud Waterfall master toggle, top-3 provider pills, Tor/Cloud switch,
/// and gear-toggled spend controls embedded in the macOS top menu bar popover (`MenuPanelView`).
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

    private var topRoutes: [Door.MacRoute] { CloudAgentRoutingController.topWaterfallRoutes(settings: settings, limit: 3) }
    private var activeRoute: Door.MacRoute { CloudAgentRoutingController.selectedRoute(settings: settings) }
    private var desc: CloudAgentRoutingController.RouteDescriptor { CloudAgentRoutingController.descriptor(for: activeRoute) }
    private var isActive: Bool { CloudAgentRoutingController.isActive(settings: settings, door: door) }
    private var toggleBlocked: Bool {
        settings.offlineSessionEnforced
            || (settings.paranoidModeEnabled && AppSettings.doorRouteRefusal(for: activeRoute, in: .standard) != nil)
    }

    var body: some View {
        let status = CloudAgentRoutingController.statusSummary(settings: settings, door: door, supervisor: supervisor)
        let appCount = CloudAgentRoutingController.routedAppCount(door: door)
        let boundless = AppDelegate.current?.boundless
        let torOn = CloudAgentRoutingController.isTorEnabled(for: activeRoute, settings: settings)
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Button {
                    withAnimation(reduceMotion ? nil : Motion.quick) { state.showCloudRoutingDetails.toggle() }
                } label: {
                    HStack(spacing: 8) {
                        providerIcon(size: 16).frame(width: 24, height: 24)
                            .background(
                                isActive ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.06),
                                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                            )
                        VStack(alignment: .leading, spacing: 1) {
                            Text("Serving Apps").font(.callout.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                            Text(status).font(.caption2).foregroundStyle(isActive ? Color.green : Color.secondary)
                                .lineLimit(1).minimumScaleFactor(0.85)
                        }
                        Spacer(minLength: 4)
                    }.contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .tip("Switch among top cloud waterfall providers, toggle Tor/Cloud, and adjust spend limits.")
                Toggle("Cloud Routing", isOn: Binding(
                    get: { isActive },
                    set: { on in
                        feedback = CloudAgentRoutingController.setEnabled(
                            on, route: activeRoute, settings: settings, door: door,
                            supervisor: supervisor, boundless: boundless
                        )
                        if on { state.showCloudRoutingDetails = true }
                    }
                ))
                .labelsHidden().toggleStyle(.switch).controlSize(.small)
                .disabled(toggleBlocked).accessibilityLabel("Serve apps with Cloud")
            }

            if isActive || state.showCloudRoutingDetails {
                Divider().opacity(0.35)
                HStack(spacing: 4) {
                    ForEach(topRoutes, id: \.self) { route in
                        let selected = activeRoute == route
                        Button {
                            feedback = CloudAgentRoutingController.selectRoute(
                                route, settings: settings, door: door, supervisor: supervisor, boundless: boundless
                            )
                        } label: {
                            Text(CloudAgentRoutingController.pillLabel(for: route))
                                .font(.caption2.weight(selected ? .semibold : .medium))
                                .foregroundStyle(selected ? Color.white : Color.primary).lineLimit(1)
                                .padding(.horizontal, 7).padding(.vertical, 3)
                                .background(selected ? Color.accentColor : Color.primary.opacity(0.07), in: Capsule())
                        }
                        .buttonStyle(.plain).disabled(settings.offlineSessionEnforced)
                    }
                    Spacer(minLength: 2)
                    transportTogglePill(torOn: torOn)
                    Button {
                        withAnimation(reduceMotion ? nil : Motion.quick) {
                            state.showCloudSpendConfig.toggle()
                            if !state.showCloudSpendConfig { state.showCloudCustomCap = false }
                        }
                    } label: {
                        Image(systemName: "gearshape").font(.system(size: 11, weight: .medium))
                            .foregroundStyle(state.showCloudSpendConfig ? Color.accentColor : Color.secondary)
                            .frame(width: 22, height: 22)
                            .background(
                                state.showCloudSpendConfig ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.06),
                                in: Circle()
                            )
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Spend and waterfall settings")
                    .tip("Configure spend limits and cloud provider settings.")
                }

                if torOn && isActive && supervisor.phase != .running {
                    HStack(spacing: 6) {
                        Text(supervisor.phase.state == .preparing ? "Starting Tor…" : "Tor is off")
                            .font(.caption2).foregroundStyle(.orange)
                        Spacer(minLength: 4)
                        if supervisor.phase.state != .preparing {
                            Button("Start Tor") { supervisor.send(.start) }.controlSize(.mini)
                        }
                    }
                }
                if let session = boundless?.taskSession, session.live { liveBaseSessionRow(session: session, boundless: boundless) }
                if state.showCloudSpendConfig { spendConfigDrawer }
                if let feedback {
                    Text(feedback).font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
                Divider().opacity(0.35)
                HStack(spacing: 6) {
                    Text(appCount == 0 ? "No apps on cloud yet" : "\(appCount) \(appCount == 1 ? "app" : "apps") on cloud")
                        .font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    Spacer(minLength: 4)
                    Button("Waterfall & Apps…") {
                        dismiss()
                        onOpenConnectedApps()
                    }.controlSize(.mini)
                }
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 8)
        .waterfallBox(
            radius: 12,
            fill: isActive ? Color.accentColor.opacity(0.09) : Color.primary.opacity(0.05),
            stroke: isActive ? Color.accentColor.opacity(0.28) : Color.primary.opacity(0.08)
        )
    }

    @ViewBuilder
    private func providerIcon(size: CGFloat) -> some View {
        if let asset = desc.brandAsset {
            BrandLogoView(asset: asset, size: size)
        } else {
            Image(systemName: desc.fallbackSymbol).font(.system(size: size * 0.85, weight: .semibold)).foregroundStyle(.secondary)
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
                !torOn, for: activeRoute, settings: settings, supervisor: supervisor, boundless: AppDelegate.current?.boundless
            )
        } label: {
            HStack(spacing: 3) {
                Image(systemName: torOn ? "network.badge.shield.half.filled" : "bolt.horizontal.fill")
                    .font(.system(size: 9, weight: .semibold))
                Text(text).font(.caption2.weight(.semibold))
            }
            .foregroundStyle(torOn ? purple : Color.secondary)
            .padding(.horizontal, 6).padding(.vertical, 3)
            .background(torOn ? purple.opacity(0.16) : Color.primary.opacity(0.07), in: Capsule())
        }
        .buttonStyle(.plain).disabled(!canToggle)
        .tip(canToggle
            ? (torOn
                ? "Routing \(desc.shortLabel) over Tor. Click to switch to Cloud Direct HTTPS."
                : "Routing \(desc.shortLabel) via Cloud Direct HTTPS. Click to switch to Tor.")
            : (torOn ? "\(desc.shortLabel) always routes over Tor." : "\(desc.shortLabel) uses Cloud Direct HTTPS."))
    }

    private func liveBaseSessionRow(session: BoundlessMode.TaskSession, boundless: BoundlessMode?) -> some View {
        TimelineView(.periodic(from: .now, by: 1)) { _ in
            HStack(spacing: 6) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("1h Session · \(session.name)").font(.caption2.weight(.semibold)).lineLimit(1)
                    HStack(spacing: 4) {
                        Text("\(BoundlessRail.base.money(session.remaining)) left")
                        Text("·")
                        Text(session.ends, style: .timer)
                    }.font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
                Button("Stop") { boundless?.endTask() }.controlSize(.mini)
            }
        }
    }

    @ViewBuilder
    private var spendConfigDrawer: some View {
        let summary = CloudAgentRoutingController.allowanceSummary(for: activeRoute, door: door, settings: settings)
        let capTitle = desc.allowance == .tempoBudget ? "Allowance" : "Daily cap"
        VStack(alignment: .leading, spacing: 5) {
            if desc.allowance != .baseX402 {
                HStack(spacing: 6) {
                    Text(capTitle).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    Text(summary.label).font(.caption2.monospacedDigit())
                        .foregroundStyle(summary.depletedCount > 0 ? Color.orange : Color.primary).lineLimit(1)
                    Spacer(minLength: 4)
                    if summary.depletedCount > 0 {
                        Button("Reset") {
                            let n = CloudAgentRoutingController.resetDepletedTempoAllowances(in: door)
                            feedback = n > 0 ? "Reset \(n) budget(s)." : nil
                        }.controlSize(.mini)
                    }
                }
                HStack(spacing: 4) {
                    budgetChip("Std", micros: nil)
                    budgetChip("$1", micros: 1_000_000)
                    budgetChip("$5", micros: 5_000_000)
                    budgetChip("$10", micros: 10_000_000)
                    budgetChip("$25", micros: 25_000_000)
                    Button("Custom") {
                        withAnimation(reduceMotion ? nil : Motion.quick) { state.showCloudCustomCap.toggle() }
                    }
                    .font(.caption2.weight(.medium)).buttonStyle(.borderless)
                    .padding(.horizontal, 5).padding(.vertical, 2)
                    .background(
                        state.showCloudCustomCap ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.06),
                        in: RoundedRectangle(cornerRadius: 5, style: .continuous)
                    )
                }
                if state.showCloudCustomCap {
                    HStack(spacing: 5) {
                        Text("$").font(.caption).foregroundStyle(.secondary)
                        TextField("USD", text: $customBudgetText, prompt: Text("e.g. 50"))
                            .labelsHidden().textFieldStyle(.roundedBorder).font(.caption.monospacedDigit()).frame(width: 76)
                        Button("Apply") { applyCustomBudget() }.controlSize(.mini).buttonStyle(.cloakProminent)
                    }
                    if let customBudgetError { Text(customBudgetError).font(.caption2).foregroundStyle(.red) }
                }
            }
            HStack(spacing: 6) {
                Button("Provider Settings…") {
                    dismiss()
                    onOpenCloudProvider(desc.cloudTab)
                }.controlSize(.mini)
                Spacer(minLength: 4)
                Button("Spend Guard…") {
                    dismiss()
                    onOpenConnectedApps()
                }.controlSize(.mini)
            }
        }.padding(.top, 2)
    }

    private func budgetChip(_ title: String, micros: UInt64?) -> some View {
        Button(title) {
            let n = CloudAgentRoutingController.applyAllowance(microUSD: micros, for: activeRoute, to: door, settings: settings)
            let capText = micros.map { ArcUSDC(microUnits: $0).formattedUSD } ?? "Standard limits"
            let kind = desc.allowance == .tempoBudget ? "budget" : "daily cap"
            feedback = n > 0
                ? "Set \(capText) \(kind) on \(n) connected \(n == 1 ? "app" : "apps")."
                : "Connect an app to apply \(capText)."
        }
        .font(.caption2.weight(.medium).monospacedDigit()).buttonStyle(.borderless)
        .padding(.horizontal, 5).padding(.vertical, 2)
        .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
    }

    private func applyCustomBudget() {
        let trimmed = customBudgetText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let parsed = ArcUSDC.parseUSD(trimmed), parsed.microUnits > 0 else {
            customBudgetError = "Enter a USD amount greater than $0."
            return
        }
        customBudgetError = nil
        let n = CloudAgentRoutingController.applyAllowance(microUSD: parsed.microUnits, for: activeRoute, to: door, settings: settings)
        let label = ArcUSDC(microUnits: parsed.microUnits).formattedUSD
        feedback = n > 0
            ? "Applied \(label)/app to \(n) connected \(n == 1 ? "app" : "apps")."
            : "Connect an app to apply \(label)."
        state.showCloudCustomCap = false
    }
}

/// Visual Routing Orchestration & Gateway Policy section in Connected Apps (`AgentsView`).
struct CloudWaterfallSection: View {
    private enum EndpointFormat: String, CaseIterable, Identifiable {
        case openAI = "OpenAI", claude = "Claude", worker = "Worker Prompt"
        var id: Self { self }
    }

    @Bindable var settings: AppSettings
    let door: Door
    let supervisor: Supervisor
    let onOpenCloudProvider: (SettingsView.CloudProviderTab) -> Void
    var onConfigureSubagents: (() -> Void)? = nil

    @State private var statusMessage: String?
    @State private var endpointFormat: EndpointFormat = .openAI
    @State private var dropTargetRoute: Door.MacRoute?
    @State private var dropTargetTier: Int?
    @State private var dropNewTierTargeted = false
    @State private var hideDisabled = false
    @State private var showCooldownDetails = false

    private static let affinityPresets: [(label: String, minutes: Int)] = [
        ("15m", 15), ("1h", 60), ("4h", 240), ("12h", 720),
    ]

    private var tiers: [[Door.MacRoute]] { CloudAgentRoutingController.waterfallTiers(settings: settings) }
    private var waterfall: [Door.MacRoute] { tiers.flatMap { $0 } }
    private var primaryRoute: Door.MacRoute { CloudAgentRoutingController.selectedRoute(settings: settings) }
    private var isCloudOn: Bool { CloudAgentRoutingController.isActive(settings: settings, door: door) }
    private var availableToAdd: [Door.MacRoute] {
        let existing = Set(waterfall)
        return CloudAgentRoutingController.allCloudRoutes.filter { !existing.contains($0) }
    }

    var body: some View {
        let torOn = CloudAgentRoutingController.isTorEnabled(for: primaryRoute, settings: settings)
        let canToggleTor = CloudAgentRoutingController.canToggleTor(for: primaryRoute, settings: settings)
        let blocked = settings.offlineSessionEnforced
            || (settings.paranoidModeEnabled && AppSettings.doorRouteRefusal(for: primaryRoute, in: .standard) != nil)
        let cooldowns = door.activeRouteCooldowns()

        Section {
            AdaptiveSplitRow(spacing: 10, verticalSpacing: 6, trailingWrap: .trailing) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Serve Apps with Cloud").font(.callout.weight(.semibold))
                    Text(CloudAgentRoutingController.statusSummary(settings: settings, door: door, supervisor: supervisor))
                        .font(.caption).foregroundStyle(isCloudOn ? Color.green : Color.secondary)
                }
            } trailing: {
                HStack(spacing: 8) {
                    if !settings.effectiveSecurityProfile.allowsTokenInference
                        && !settings.offlineSessionEnforced && !settings.paranoidModeEnabled
                    {
                        Button("Switch to Cloud Mode") { settings.securityProfile = .privateCloud }.controlSize(.small)
                    }
                    Toggle("Serve Apps with Cloud", isOn: Binding(
                        get: { isCloudOn },
                        set: { on in
                            statusMessage = CloudAgentRoutingController.setEnabled(
                                on, route: primaryRoute, settings: settings, door: door,
                                supervisor: supervisor, boundless: AppDelegate.current?.boundless
                            )
                        }
                    ))
                    .labelsHidden().toggleStyle(.switch).controlSize(.small).disabled(blocked)
                }
            }

            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 14) {
                    flowRailColumn(cooldowns: cooldowns).frame(maxWidth: .infinity, alignment: .leading)
                    gatewayPolicyCard(torOn: torOn, canToggleTor: canToggleTor, cooldowns: cooldowns)
                        .frame(width: 240, alignment: .leading)
                }
                VStack(alignment: .leading, spacing: 12) {
                    flowRailColumn(cooldowns: cooldowns)
                    gatewayPolicyCard(torOn: torOn, canToggleTor: canToggleTor, cooldowns: cooldowns)
                }
            }
            .padding(.vertical, 4)

            connectEndpointCard

            if torOn && isCloudOn && settings.effectiveSecurityProfile.allowsAnyCloud && supervisor.phase != .running {
                InlineStartTorBanner(
                    message: "Tor is off — start Tor or turn Over Tor off for Cloud Direct mode.",
                    supervisor: supervisor, settings: settings
                )
            }
            if let statusMessage {
                Text(statusMessage).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
        } header: {
            Text("Routing Orchestration · Cloud Waterfall")
        } footer: {
            Text("Drag providers to reorder or drop onto another tier. Top tiers serve first, or providers in the same tier "
                + "share traffic in round-robin or weighted round-robin. Top 3 enabled providers appear in the Mac menu bar.")
        }
    }

    @ViewBuilder
    private func flowRailColumn(cooldowns: [Door.MacRoute: Date]) -> some View {
        let currentTiers = tiers
        let totalProviders = waterfall.count
        let disabledSet = settings.cloudWaterfallDisabledRoutes
        let activeCount = waterfall.filter {
            !disabledSet.contains($0) && AppSettings.doorRouteRefusal(for: $0, in: .standard) == nil
        }.count
        let tierNoun = currentTiers.count == 1 ? "tier" : "tiers"
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Circle().fill(isCloudOn ? Color.primary : Color.secondary.opacity(0.45)).frame(width: 8, height: 8)
                Text("Request entry").font(.caption.weight(.semibold))
                Text("\(activeCount) active \(activeCount == 1 ? "provider" : "providers") · \(currentTiers.count) \(tierNoun)")
                    .font(.caption).foregroundStyle(.secondary)
                Spacer(minLength: 4)
                if !disabledSet.isEmpty {
                    Button(hideDisabled ? "Show disabled" : "Hide disabled") { hideDisabled.toggle() }
                        .buttonStyle(.borderless).font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                }
                if !availableToAdd.isEmpty {
                    Menu {
                        ForEach(availableToAdd) { route in
                            Button(CloudAgentRoutingController.descriptor(for: route).shortLabel) {
                                CloudAgentRoutingController.addWaterfallRoute(
                                    route, toTier: currentTiers.count, settings: settings
                                )
                            }
                        }
                    } label: {
                        Label("New Tier", systemImage: "plus.rectangle.on.rectangle").font(.caption2.weight(.medium))
                    }
                    .menuStyle(.borderlessButton).fixedSize()
                }
            }
            flowConnector(label: nil)
            ForEach(Array(currentTiers.enumerated()), id: \.offset) { tierIndex, tierRoutes in
                tierCard(
                    tierIndex: tierIndex,
                    tierCount: currentTiers.count,
                    routes: tierRoutes,
                    totalProviders: totalProviders,
                    cooldowns: cooldowns
                )
                if tierIndex + 1 < currentTiers.count {
                    flowConnector(label: "Fall through when all of Tier \(tierIndex + 1) is unavailable, cooling, or capped")
                }
            }
            if totalProviders > 1 { newTierDropZone(nextTierNumber: currentTiers.count + 1).padding(.top, 6) }
            flowConnector(
                label: settings.cloudWaterfallLocalFallback
                    ? "Fall through to Local AI ($0) when all cloud tiers are unavailable or capped"
                    : (settings.smartAutoFailover
                        ? "Fall through to Smart Cloud Backup when all tiers are unavailable"
                        : "Fall through when all tiers are unavailable")
            )
            HStack(spacing: 8) {
                if settings.cloudWaterfallLocalFallback {
                    Circle().fill(Color.green).frame(width: 8, height: 8)
                    Text("Local AI ($0) fallback").font(.caption.weight(.semibold))
                    Text("Uses installed local model on this Mac").font(.caption).foregroundStyle(.secondary)
                } else {
                    Circle().strokeBorder(Color.secondary.opacity(0.55), lineWidth: 1.5).frame(width: 8, height: 8)
                    Text("All unavailable").font(.caption.weight(.medium))
                    Text(settings.smartAutoFailover ? "Try healthy backup provider" : "Return provider error")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }

    @ViewBuilder
    private func newTierDropZone(nextTierNumber: Int) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "arrow.down.to.line").font(.caption2.weight(.semibold))
            Text("Drop a provider here to create backup Tier \(nextTierNumber)").font(.caption2.weight(.medium))
            Spacer(minLength: 4)
        }
        .foregroundStyle(dropNewTierTargeted ? Color.accentColor : Color.secondary)
        .padding(.horizontal, 10).padding(.vertical, 7)
        .background(
            dropNewTierTargeted ? Color.accentColor.opacity(0.11) : Color.primary.opacity(0.015),
            in: RoundedRectangle(cornerRadius: 9, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(
                dropNewTierTargeted ? Color.accentColor : Color.primary.opacity(0.14),
                style: StrokeStyle(lineWidth: dropNewTierTargeted ? 1.25 : 0.75, dash: [4, 3])
            )
        )
        .dropDestination(for: String.self) { items, _ in
            guard let raw = items.first, let dragged = Door.MacRoute(rawValue: raw) else { return false }
            CloudAgentRoutingController.moveRouteToTier(
                dragged, tierIndex: tiers.count, settings: settings, door: door,
                supervisor: supervisor, boundless: AppDelegate.current?.boundless
            )
            return true
        } isTargeted: { dropNewTierTargeted = $0 }
    }

    @ViewBuilder
    private func tierCard(
        tierIndex: Int,
        tierCount: Int,
        routes: [Door.MacRoute],
        totalProviders: Int,
        cooldowns: [Door.MacRoute: Date]
    ) -> some View {
        let isFirstTier = tierIndex == 0
        let isTargeted = dropTargetTier == tierIndex
        let disabledSet = settings.cloudWaterfallDisabledRoutes
        let visibleRoutes = hideDisabled ? routes.filter { !disabledSet.contains($0) } : routes
        let eligibleInTier = routes.filter {
            !disabledSet.contains($0) && cooldowns[$0] == nil && AppSettings.doorRouteRefusal(for: $0, in: .standard) == nil
        }
        let totalWeight = eligibleInTier.reduce(0) { sum, r in
            sum + (settings.cloudWaterfallMode == .weightedRoundRobin
                ? CloudAgentRoutingController.weight(for: r, settings: settings)
                : 1)
        }
        let tierSubtitle = isFirstTier
            ? (isCloudOn ? "Serves first" : "Paused (Local active)")
            : "Backup if Tier \(tierIndex) is unavailable"
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text("\(tierIndex + 1)").font(.caption2.weight(.bold).monospacedDigit()).foregroundStyle(Color.white)
                    .frame(width: 18, height: 18)
                    .background(isFirstTier ? Color.primary.opacity(0.85) : Color.secondary.opacity(0.75), in: Circle())
                Text("Tier \(tierIndex + 1)").font(.callout.weight(.semibold))
                Text(tierSubtitle).font(.caption).foregroundStyle(isFirstTier && !isCloudOn ? Color.orange : Color.secondary)
                if eligibleInTier.count > 1 && settings.cloudWaterfallMode != .waterfall {
                    Text(settings.cloudWaterfallMode == .weightedRoundRobin ? "Weighted" : "Round-robin")
                        .font(.caption2.weight(.medium)).foregroundStyle(Color.accentColor)
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .background(Color.accentColor.opacity(0.12), in: Capsule())
                }
                Spacer(minLength: 4)
                if !availableToAdd.isEmpty {
                    Menu {
                        ForEach(availableToAdd) { route in
                            Button(CloudAgentRoutingController.descriptor(for: route).shortLabel) {
                                CloudAgentRoutingController.addWaterfallRoute(route, toTier: tierIndex, settings: settings)
                            }
                        }
                    } label: { Label("Add", systemImage: "plus").font(.caption.weight(.medium)) }
                        .menuStyle(.borderlessButton).fixedSize()
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                ForEach(Array(visibleRoutes.enumerated()), id: \.element) { _, route in
                    let idx = routes.firstIndex(of: route) ?? 0
                    waterfallRow(
                        route: route,
                        tierIndex: tierIndex,
                        tierCount: tierCount,
                        indexInTier: idx,
                        tierSize: routes.count,
                        eligibleCount: eligibleInTier.count,
                        totalTierWeight: totalWeight,
                        totalProviders: totalProviders,
                        cooldownUntil: cooldowns[route]
                    )
                }
            }
        }
        .padding(10)
        .waterfallBox(
            radius: 11,
            fill: isTargeted ? Color.accentColor.opacity(0.06) : Color.primary.opacity(0.025),
            stroke: isTargeted
                ? Color.accentColor.opacity(0.65)
                : (isFirstTier ? Color.primary.opacity(0.14) : Color.primary.opacity(0.09)),
            lineWidth: isTargeted ? 1.25 : 0.75
        )
        .dropDestination(for: String.self) { items, _ in
            guard let raw = items.first, let dragged = Door.MacRoute(rawValue: raw), !routes.contains(dragged) else {
                return false
            }
            CloudAgentRoutingController.moveRouteToTier(
                dragged, tierIndex: tierIndex, settings: settings, door: door,
                supervisor: supervisor, boundless: AppDelegate.current?.boundless
            )
            return true
        } isTargeted: { targeted in
            dropTargetTier = targeted ? tierIndex : (dropTargetTier == tierIndex ? nil : dropTargetTier)
        }
    }

    private func flowConnector(label: String?) -> some View {
        HStack(spacing: 8) {
            Rectangle().fill(Color.primary.opacity(0.14))
                .frame(width: 1.5, height: label == nil ? 12 : 20).padding(.leading, 3.25)
            if let label {
                Text(label).font(.caption2).foregroundStyle(.secondary).lineLimit(2)
            }
        }
    }

    @ViewBuilder
    private func gatewayPolicyCard(torOn: Bool, canToggleTor: Bool, cooldowns: [Door.MacRoute: Date]) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Gateway policy").font(.callout.weight(.semibold))
                Text("Routing, cooldown, and session rules for every tier.").font(.caption2).foregroundStyle(.secondary)
            }
            VStack(alignment: .leading, spacing: 5) {
                Text("Selection strategy").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                strategyOption(
                    mode: .waterfall, title: "Fill first", symbol: "list.number",
                    detail: "Top providers in each tier serve first."
                )
                strategyOption(
                    mode: .roundRobin, title: "Round robin", symbol: "arrow.triangle.2.circlepath",
                    detail: "Healthy providers take equal turns within each tier."
                )
                strategyOption(
                    mode: .weightedRoundRobin, title: "Weighted round robin", symbol: "slider.horizontal.3",
                    detail: "Share requests smoothly by provider weight (1x–10x)."
                )
            }
            Divider().opacity(0.35)
            Toggle(isOn: $settings.cloudSessionAffinity) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Session affinity").font(.caption.weight(.medium))
                    Text("Pin each conversation thread to one provider for prompt caching.")
                        .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .toggleStyle(.switch).controlSize(.mini)
            if settings.cloudSessionAffinity {
                HStack(spacing: 6) {
                    Text("Session lifetime").font(.caption2).foregroundStyle(.secondary)
                    Spacer(minLength: 4)
                    Picker("Session lifetime", selection: $settings.cloudSessionAffinityMinutes) {
                        ForEach(Self.affinityPresets, id: \.minutes) { Text($0.label).tag($0.minutes) }
                    }
                    .labelsHidden().controlSize(.mini).frame(width: 68)
                }
            }
            Divider().opacity(0.35)
            Toggle(isOn: $settings.cloudWaterfallLocalFallback) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Local AI ($0) fallback").font(.caption.weight(.medium))
                    Text("Use an installed local model when all cloud tiers are unavailable or capped.")
                        .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .toggleStyle(.switch).controlSize(.mini)
            Divider().opacity(0.35)
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 6) {
                    Text("Gateway permissions").font(.caption.weight(.medium))
                    Spacer(minLength: 4)
                    Picker("Gateway permissions", selection: $settings.doorGatewayPolicy) {
                        ForEach(DoorGatewayPolicy.allCases) { Text($0.title).tag($0) }
                    }
                    .labelsHidden().controlSize(.mini).frame(width: 112)
                }
                Text(settings.doorGatewayPolicy.subtitle)
                    .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 6) {
                Text("Routing priority").font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                Spacer(minLength: 4)
                Picker("Routing priority", selection: $settings.routingBudgetAlphaPct) {
                    Text("Save Money").tag(0)
                    Text("Balanced").tag(25)
                    Text("Fastest").tag(75)
                    if ![0, 25, 75].contains(settings.routingBudgetAlphaPct) {
                        Text("Custom (\(settings.routingBudgetAlphaPct)%)").tag(settings.routingBudgetAlphaPct)
                    }
                }
                .labelsHidden().controlSize(.mini).frame(width: 112)
            }
            .tip("Weights prompt-cache savings against latency when choosing between ready providers.")
            Toggle(isOn: $settings.nimbusLocalOffload) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Nimbus local offload").font(.caption.weight(.medium))
                    Text("Spill queued local turns to cloud when Gateway permissions allow.")
                        .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .toggleStyle(.switch).controlSize(.mini)
            Divider().opacity(0.35)
            DisclosureGroup(isExpanded: $showCooldownDetails) {
                VStack(alignment: .leading, spacing: 5) {
                    Text("429 / 5xx / Tor errors cool down for 15s → 60s → 180s and clear session affinity automatically.")
                        .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if cooldowns.isEmpty {
                        Text("All providers healthy.").font(.caption2).foregroundStyle(.green)
                    } else {
                        ForEach(cooldowns.keys.sorted(by: { $0.rawValue < $1.rawValue }), id: \.self) { route in
                            let secs = max(1, Int((cooldowns[route]?.timeIntervalSinceNow ?? 0).rounded()))
                            Text("\(CloudAgentRoutingController.pillLabel(for: route)) · cooling \(secs)s")
                                .font(.caption2.monospacedDigit()).foregroundStyle(.orange)
                        }
                        Button("Reset cooldowns") { door.clearRouteCooldowns() }.controlSize(.mini)
                    }
                }.padding(.top, 4)
            } label: {
                HStack(spacing: 4) {
                    Text("Failover & cooldown").font(.caption2.weight(.medium))
                    Spacer(minLength: 4)
                    Text(cooldowns.isEmpty ? "Healthy" : "\(cooldowns.count) cooling")
                        .font(.caption2).foregroundStyle(cooldowns.isEmpty ? Color.secondary : Color.orange)
                }
            }
            Divider().opacity(0.35)
            HStack(spacing: 6) {
                Text("Transport").font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                Spacer(minLength: 4)
                if canToggleTor {
                    Toggle("Over Tor", isOn: Binding(
                        get: { torOn },
                        set: { on in
                            CloudAgentRoutingController.setTorEnabled(
                                on, for: primaryRoute, settings: settings, supervisor: supervisor,
                                boundless: AppDelegate.current?.boundless
                            )
                        }
                    )).toggleStyle(.switch).controlSize(.mini)
                } else {
                    Text(torOn ? "Tor (always)" : "Cloud Direct").font(.caption2).foregroundStyle(.secondary)
                }
            }
        }
        .padding(11)
        .waterfallBox(radius: 11, fill: Color.primary.opacity(0.025), stroke: Color.primary.opacity(0.11))
    }

    private func strategyOption(mode: CloudWaterfallMode, title: String, symbol: String, detail: String) -> some View {
        let selected = settings.cloudWaterfallMode == mode
        return Button { settings.cloudWaterfallMode = mode } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Image(systemName: symbol).font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                    Text(title).font(.caption.weight(.semibold)).foregroundStyle(.primary)
                    Spacer(minLength: 4)
                    if selected {
                        Image(systemName: "checkmark.circle.fill").font(.system(size: 11)).foregroundStyle(Color.accentColor)
                    }
                }
                Text(detail).font(.caption2).foregroundStyle(.secondary)
                    .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.horizontal, 8).padding(.vertical, 6).frame(maxWidth: .infinity, alignment: .leading)
            .waterfallBox(
                radius: 8,
                fill: selected ? Color.accentColor.opacity(0.11) : Color.primary.opacity(0.03),
                stroke: selected ? Color.accentColor.opacity(0.45) : Color.primary.opacity(0.09)
            )
        }
        .buttonStyle(.plain).disabled(waterfall.count < 2)
    }

    @ViewBuilder
    private var connectEndpointCard: some View {
        let live = door.state == .open && !settings.doorPaused
        let endpointValue: String = switch endpointFormat {
        case .openAI: door.address
        case .claude: door.baseURL
        case .worker:
            "Use the OpenAI-compatible worker at \(door.address) (model: \(isCloudOn ? "cloak" : "cloak-local")) "
                + "with your Cloak app API key for routine coding, summarization, and review subtasks."
        }
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 8) {
                Text("Connect to Cloak").font(.caption.weight(.semibold))
                HStack(spacing: 4) {
                    Circle().fill(live ? Color.green : Color.orange).frame(width: 6, height: 6)
                    Text(live ? "Connectable" : (settings.doorPaused ? "Paused" : "Starting"))
                        .font(.caption2).foregroundStyle(live ? Color.green : Color.secondary)
                }
                Spacer(minLength: 4)
                Picker("Format", selection: $endpointFormat) {
                    ForEach(EndpointFormat.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented).labelsHidden().controlSize(.small).frame(maxWidth: 240)
                if let onConfigureSubagents {
                    Button(action: onConfigureSubagents) {
                        Label("Subagents…", systemImage: "cpu").font(.caption.weight(.medium))
                    }
                    .controlSize(.small)
                    .tip("Configure Codex, Claude Code, and Pi subagent worker delegation in 1 click.")
                }
            }
            Copyable(text: endpointValue).font(.caption.monospaced())
        }
        .padding(10)
        .waterfallBox(radius: 10, fill: Color.primary.opacity(0.02), stroke: Color.primary.opacity(0.08))
    }

    @ViewBuilder
    private func waterfallRow(
        route: Door.MacRoute,
        tierIndex: Int,
        tierCount: Int,
        indexInTier: Int,
        tierSize: Int,
        eligibleCount: Int,
        totalTierWeight: Int,
        totalProviders: Int,
        cooldownUntil: Date?
    ) -> some View {
        let itemDesc = CloudAgentRoutingController.descriptor(for: route)
        let isPrimary = tierIndex == 0 && indexInTier == 0
        let isSelected = primaryRoute == route
        let isDropTarget = dropTargetRoute == route
        let isMuted = CloudAgentRoutingController.isDisabled(route, settings: settings)
        let blocked = AppSettings.doorRouteRefusal(for: route, in: .standard) != nil
        let routeTor = CloudAgentRoutingController.isTorEnabled(for: route, settings: settings)
        let routeWeight = CloudAgentRoutingController.weight(for: route, settings: settings)
        let canMoveUp = indexInTier > 0 || tierIndex > 0
        let canMoveDown = indexInTier + 1 < tierSize || tierIndex + 1 < tierCount || tierSize > 1
        let effectiveWeight = settings.cloudWaterfallMode == .weightedRoundRobin ? routeWeight : 1
        let sharePct: Int? = if !isMuted && !blocked && cooldownUntil == nil && totalTierWeight > 0
            && settings.cloudWaterfallMode != .waterfall && eligibleCount > 1
        {
            Int(((Double(effectiveWeight) / Double(totalTierWeight)) * 100.0).rounded())
        } else {
            nil
        }
        HStack(spacing: 7) {
            Image(systemName: "circle.grid.2x3.fill").font(.system(size: 10, weight: .medium))
                .foregroundStyle(.tertiary).help("Drag to reorder or move between tiers").accessibilityHidden(true)
            if let asset = itemDesc.brandAsset {
                BrandLogoView(asset: asset, size: 15)
            } else {
                Image(systemName: itemDesc.fallbackSymbol).font(.system(size: 12, weight: .medium))
                    .foregroundStyle(.secondary).frame(width: 15)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(itemDesc.shortLabel).font(.callout.weight(isSelected && !isMuted ? .semibold : .medium)).lineLimit(1)
                Text(routeTor ? "Tor" : "Cloud Direct").font(.caption2).foregroundStyle(.secondary)
            }
            Spacer(minLength: 4)
            if isMuted {
                Text("Disabled").font(.caption2.weight(.medium)).foregroundStyle(.secondary)
            } else if let until = cooldownUntil {
                let secs = max(1, Int(until.timeIntervalSinceNow.rounded()))
                Text("Cooling \(secs)s").font(.caption2.weight(.medium).monospacedDigit()).foregroundStyle(.orange)
            } else if blocked {
                Text("Unavailable").font(.caption2.weight(.medium)).foregroundStyle(.orange)
            } else if let sharePct {
                Text("\(sharePct)%").font(.caption2.weight(.semibold).monospacedDigit()).foregroundStyle(Color.accentColor)
            } else if isSelected {
                Text(isPrimary ? "First" : "Active").font(.caption2.weight(.semibold)).foregroundStyle(Color.accentColor)
            }
            if settings.cloudWaterfallMode == .weightedRoundRobin && !isMuted {
                HStack(spacing: 2) {
                    Button { CloudAgentRoutingController.setWeight(routeWeight - 1, for: route, settings: settings) } label: {
                        Image(systemName: "minus").font(.system(size: 8, weight: .bold))
                    }.buttonStyle(.borderless).disabled(routeWeight <= 1)
                    Text("\(routeWeight)x").font(.caption2.weight(.semibold).monospacedDigit()).frame(minWidth: 20)
                    Button { CloudAgentRoutingController.setWeight(routeWeight + 1, for: route, settings: settings) } label: {
                        Image(systemName: "plus").font(.system(size: 8, weight: .bold))
                    }.buttonStyle(.borderless).disabled(routeWeight >= 10)
                }
                .padding(.horizontal, 5).padding(.vertical, 2)
                .background(Color.primary.opacity(0.05), in: Capsule())
            }
            HStack(spacing: 3) {
                Button {
                    CloudAgentRoutingController.toggleDisabled(
                        route, settings: settings, door: door, supervisor: supervisor, boundless: AppDelegate.current?.boundless
                    )
                } label: { Image(systemName: isMuted ? "eye.slash" : "eye").font(.system(size: 10, weight: .medium)) }
                    .buttonStyle(.borderless)
                    .help(isMuted ? "Enable \(itemDesc.shortLabel)" : "Disable \(itemDesc.shortLabel) without removing")
                Button {
                    CloudAgentRoutingController.stepWaterfallRoute(
                        route, direction: -1, settings: settings, door: door,
                        supervisor: supervisor, boundless: AppDelegate.current?.boundless
                    )
                } label: { Image(systemName: "arrow.up").font(.system(size: 10, weight: .semibold)) }
                    .buttonStyle(.borderless).disabled(!canMoveUp)
                Button {
                    CloudAgentRoutingController.stepWaterfallRoute(
                        route, direction: 1, settings: settings, door: door,
                        supervisor: supervisor, boundless: AppDelegate.current?.boundless
                    )
                } label: { Image(systemName: "arrow.down").font(.system(size: 10, weight: .semibold)) }
                    .buttonStyle(.borderless).disabled(!canMoveDown)
                Menu {
                    ForEach(0..<tierCount, id: \.self) { targetTier in
                        Button("Move to Tier \(targetTier + 1)") {
                            CloudAgentRoutingController.moveRouteToTier(
                                route, tierIndex: targetTier, settings: settings, door: door,
                                supervisor: supervisor, boundless: AppDelegate.current?.boundless
                            )
                        }.disabled(targetTier == tierIndex)
                    }
                    if tierSize > 1 {
                        Divider()
                        Button("New Tier \(tierCount + 1)") {
                            CloudAgentRoutingController.moveRouteToTier(
                                route, tierIndex: tierCount, settings: settings, door: door,
                                supervisor: supervisor, boundless: AppDelegate.current?.boundless
                            )
                        }
                    }
                } label: { Image(systemName: "square.stack.3d.up").font(.system(size: 10, weight: .medium)) }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                Button { onOpenCloudProvider(itemDesc.cloudTab) } label: {
                    Image(systemName: "gearshape").font(.system(size: 10, weight: .medium))
                }.buttonStyle(.borderless)
                Button {
                    CloudAgentRoutingController.removeWaterfallRoute(
                        route, settings: settings, door: door, supervisor: supervisor, boundless: AppDelegate.current?.boundless
                    )
                } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)) }
                    .buttonStyle(.borderless).disabled(totalProviders <= 1)
            }.foregroundStyle(.secondary)
        }
        .opacity(isMuted ? 0.58 : 1.0)
        .padding(.horizontal, 9).padding(.vertical, 6)
        .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .waterfallBox(
            radius: 8,
            fill: isDropTarget
                ? Color.accentColor.opacity(0.12)
                : Color.primary.opacity(isSelected && !isMuted ? 0.055 : 0.02),
            stroke: isDropTarget
                ? Color.accentColor
                : (isSelected && !isMuted ? Color.accentColor.opacity(0.32) : Color.primary.opacity(0.08)),
            lineWidth: isDropTarget ? 1.5 : 0.75
        )
        .draggable(route.rawValue) {
            HStack(spacing: 6) {
                if let asset = itemDesc.brandAsset { BrandLogoView(asset: asset, size: 14) }
                else { Image(systemName: itemDesc.fallbackSymbol).font(.caption) }
                Text(itemDesc.shortLabel).font(.callout.weight(.medium))
            }
            .padding(.horizontal, 10).padding(.vertical, 6)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .dropDestination(for: String.self) { items, _ in
            guard let raw = items.first, let dragged = Door.MacRoute(rawValue: raw), dragged != route else { return false }
            CloudAgentRoutingController.moveDraggedRoute(
                dragged, before: route, settings: settings, door: door,
                supervisor: supervisor, boundless: AppDelegate.current?.boundless
            )
            return true
        } isTargeted: { targeted in
            dropTargetRoute = targeted ? route : (dropTargetRoute == route ? nil : dropTargetRoute)
        }
    }
}
