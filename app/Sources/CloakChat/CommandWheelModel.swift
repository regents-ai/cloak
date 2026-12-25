import CoreGraphics
import Foundation

/// Semantic accent tint used for subtle hub and sector indicators in the Radial Command Wheel.
public enum CommandWheelTint: String, Equatable, Sendable {
    case none, accent, green, amber, purple
}

/// The six radial pillars of Cloak's 2-ring Apps Command Wheel (60° each, clockwise from 12 o'clock).
public enum CommandWheelSector: String, CaseIterable, Identifiable, Sendable {
    case ask
    case local
    case cloud
    case `private`
    case work
    case regents

    public var id: Self { self }

    public var title: String {
        switch self {
        case .ask: "Ask"
        case .local: "Local"
        case .cloud: "Cloud"
        case .private: "Private"
        case .work: "Work"
        case .regents: "Regents"
        }
    }

    public var symbol: String {
        switch self {
        case .ask: "bubble.left.and.bubble.right"
        case .local: "laptopcomputer"
        case .cloud: "cloud"
        case .private: "lock.shield"
        case .work: "briefcase"
        case .regents: "crown"
        }
    }

    public var usesRegentsLogo: Bool { self == .regents }

    /// Single-letter keyboard shortcut that jumps straight to this sector.
    public var keyboardMnemonic: String {
        switch self {
        case .ask: "a"
        case .local: "l"
        case .cloud: "c"
        case .private: "p"
        case .work: "w"
        case .regents: "r"
        }
    }

    /// Center angle in SwiftUI screen coordinates (0° = East, +90° = South, -90° = North, ±180° = West).
    public var centerDegrees: Double {
        switch self {
        case .ask: -90
        case .local: -30
        case .cloud: 30
        case .private: 90
        case .work: 150
        case .regents: -150
        }
    }

    /// Ring 1 angular bounds `[startDegrees, endDegrees]` in SwiftUI coordinates.
    public var ring1RangeDegrees: (start: Double, end: Double) {
        let half = CommandWheelGeometry.ring1SectorSpanDegrees / 2.0
        return (centerDegrees - half, centerDegrees + half)
    }

    /// Next or previous sector clockwise/counter-clockwise around the ring.
    public func stepped(by delta: Int) -> CommandWheelSector {
        let all = Self.allCases
        let idx = all.firstIndex(of: self) ?? 0
        let count = all.count
        return all[((idx + delta) % count + count) % count]
    }
}

/// Every command reachable in a single flick on the 6-sector Apps Command Wheel.
public enum CommandWheelActionID: Hashable, Sendable {
    // Ask
    case quickBar, newLocalChat, newCloudChat, settings
    // Local
    case localModels, localLibrary, localNotebooks, localVoiceNotes, localMemory
    // Cloud
    case cloudProviders, connectedApps, togglePauseApps, liveActivity, trustProofs
    // Private
    case privateWallet, profileLocalOnly, profileAnonOnly, profileAllModes, scrubClipboard
    // Work
    case workOverview
    case workApp(String)
    // Regents
    case regentsHome
    case regentsApp(String)

    public var sector: CommandWheelSector {
        switch self {
        case .quickBar, .newLocalChat, .newCloudChat, .settings:
            return .ask
        case .localModels, .localLibrary, .localNotebooks, .localVoiceNotes, .localMemory:
            return .local
        case .cloudProviders, .connectedApps, .togglePauseApps, .liveActivity, .trustProofs:
            return .cloud
        case .privateWallet, .profileLocalOnly, .profileAnonOnly, .profileAllModes, .scrubClipboard:
            return .private
        case .workOverview, .workApp:
            return .work
        case .regentsHome, .regentsApp:
            return .regents
        }
    }
}

/// Display metadata for a single Ring 1 sector wedge.
public struct CommandWheelSectorState: Equatable, Sendable {
    public let sector: CommandWheelSector
    public let subtitle: String
    public let badgeTint: CommandWheelTint
    public let badgeCount: Int
    public let primaryAction: CommandWheelActionID
    public let isHiddenInSidebar: Bool

    public init(
        sector: CommandWheelSector,
        subtitle: String,
        badgeTint: CommandWheelTint = .none,
        badgeCount: Int = 0,
        primaryAction: CommandWheelActionID,
        isHiddenInSidebar: Bool = false
    ) {
        self.sector = sector
        self.subtitle = subtitle
        self.badgeTint = badgeTint
        self.badgeCount = badgeCount
        self.primaryAction = primaryAction
        self.isHiddenInSidebar = isHiddenInSidebar
    }
}

/// Display metadata for a single Ring 2 action wedge.
public struct CommandWheelItem: Equatable, Identifiable, Sendable {
    public let id: CommandWheelActionID
    public let title: String
    public let detail: String?
    public let symbol: String
    public let isActive: Bool
    public let isEnabled: Bool
    public let disabledReason: String?

    public init(
        id: CommandWheelActionID,
        title: String,
        detail: String? = nil,
        symbol: String,
        isActive: Bool = false,
        isEnabled: Bool = true,
        disabledReason: String? = nil
    ) {
        self.id = id
        self.title = title
        self.detail = detail
        self.symbol = symbol
        self.isActive = isActive
        self.isEnabled = isEnabled
        self.disabledReason = disabledReason
    }
}

/// Descriptor for an integration surfaced inside the Work or Regents radial arc.
public struct CommandWheelAppDescriptor: Equatable, Sendable {
    public let slug: String
    public let title: String
    public let detail: String
    public let symbol: String
    public let isPinned: Bool

    public init(slug: String, title: String, detail: String, symbol: String, isPinned: Bool = false) {
        self.slug = slug
        self.title = title
        self.detail = detail
        self.symbol = symbol
        self.isPinned = isPinned
    }
}

/// Inputs used to construct an immutable live `CommandWheelSnapshot`.
public struct CommandWheelContext: Equatable, Sendable {
    public var profile: SecurityProfile
    public var offlineSessionEnforced: Bool
    public var localReady: Bool
    public var connectedAppsCount: Int
    public var appsPaused: Bool
    public var pendingProposalsCount: Int
    public var balanceSummary: String?
    public var localVisible: Bool
    public var cloudVisible: Bool
    public var privateVisible: Bool
    public var workVisible: Bool
    public var regentsVisible: Bool
    public var pinnedSphereApps: Set<String>
    public var darkbloomAvailable: Bool

    public init(
        profile: SecurityProfile,
        offlineSessionEnforced: Bool = false,
        localReady: Bool,
        connectedAppsCount: Int,
        appsPaused: Bool,
        pendingProposalsCount: Int = 0,
        balanceSummary: String? = nil,
        localVisible: Bool = true,
        cloudVisible: Bool = true,
        privateVisible: Bool = true,
        workVisible: Bool = true,
        regentsVisible: Bool = true,
        pinnedSphereApps: Set<String> = [],
        darkbloomAvailable: Bool = false
    ) {
        self.profile = profile
        self.offlineSessionEnforced = offlineSessionEnforced
        self.localReady = localReady
        self.connectedAppsCount = connectedAppsCount
        self.appsPaused = appsPaused
        self.pendingProposalsCount = pendingProposalsCount
        self.balanceSummary = balanceSummary
        self.localVisible = localVisible
        self.cloudVisible = cloudVisible
        self.privateVisible = privateVisible
        self.workVisible = workVisible
        self.regentsVisible = regentsVisible
        self.pinnedSphereApps = pinnedSphereApps
        self.darkbloomAvailable = darkbloomAvailable
    }
}

/// Immutable live state rendered inside the Command Wheel hub, Ring 1 sectors, and Ring 2 action arcs.
public struct CommandWheelSnapshot: Equatable, Sendable {
    public let hubTitle: String
    public let hubSubtitle: String
    public let hubTint: CommandWheelTint
    public let sectors: [CommandWheelSector: CommandWheelSectorState]
    public let items: [CommandWheelSector: [CommandWheelItem]]

    public init(
        hubTitle: String,
        hubSubtitle: String,
        hubTint: CommandWheelTint = .accent,
        sectors: [CommandWheelSector: CommandWheelSectorState],
        items: [CommandWheelSector: [CommandWheelItem]]
    ) {
        self.hubTitle = hubTitle
        self.hubSubtitle = hubSubtitle
        self.hubTint = hubTint
        self.sectors = sectors
        self.items = items
    }

    public func item(for sector: CommandWheelSector, sliceIndex: Int) -> CommandWheelItem? {
        guard let list = items[sector], list.indices.contains(sliceIndex) else { return nil }
        return list[sliceIndex]
    }

    public func sliceCount(for sector: CommandWheelSector) -> Int {
        max(1, items[sector]?.count ?? 0)
    }

    public func findItem(_ id: CommandWheelActionID) -> CommandWheelItem? {
        items[id.sector]?.first { $0.id == id }
    }

    public static func build(_ ctx: CommandWheelContext) -> CommandWheelSnapshot {
        let effectiveProfile: SecurityProfile = ctx.offlineSessionEnforced ? .localOnly : ctx.profile
        let cloudAllowed = effectiveProfile.allowsAnyCloud
        let hubTitle = ctx.offlineSessionEnforced ? "Offline" : effectiveProfile.title
        let hubTint: CommandWheelTint = if ctx.offlineSessionEnforced {
            .amber
        } else {
            switch effectiveProfile {
            case .localOnly: .green
            case .anonCloud: .purple
            case .privateCloud: .accent
            }
        }

        let appPart = ctx.appsPaused
            ? "Apps paused"
            : ctx.connectedAppsCount == 1
                ? "1 app"
                : ctx.connectedAppsCount > 1
                    ? "\(ctx.connectedAppsCount) apps"
                    : (ctx.localReady ? "Local ready" : "Ready")
        let hubSubtitle: String = if let balance = ctx.balanceSummary, cloudAllowed {
            "\(appPart) · \(balance)"
        } else if ctx.localReady && ctx.connectedAppsCount > 0 && !ctx.appsPaused {
            "Local ready · \(appPart)"
        } else {
            appPart
        }

        let workApps = Self.selectWorkApps(pinnedKeys: ctx.pinnedSphereApps, darkbloomAvailable: ctx.darkbloomAvailable)
        let regentsApps = Self.selectRegentsApps(pinnedKeys: ctx.pinnedSphereApps)
        let pinnedWorkCount = workApps.filter(\.isPinned).count
        let pinnedRegentsCount = regentsApps.filter(\.isPinned).count

        func item(
            _ id: CommandWheelActionID,
            _ title: String,
            _ detail: String?,
            _ symbol: String,
            isActive: Bool = false,
            visible: Bool = true,
            isEnabled: Bool = true,
            disabledReason: String? = nil
        ) -> CommandWheelItem {
            let enabled = visible && isEnabled
            let reason = !visible ? "Hidden in Sidebar" : disabledReason
            return CommandWheelItem(
                id: id,
                title: title,
                detail: detail,
                symbol: symbol,
                isActive: isActive,
                isEnabled: enabled,
                disabledReason: reason
            )
        }

        let cloudBlockedReason = ctx.offlineSessionEnforced
            ? "Off in Offline Session"
            : "Off in Local only"
        let offlineReason = ctx.offlineSessionEnforced ? "Off in Offline Session" : nil

        let askItems: [CommandWheelItem] = [
            item(.quickBar, "Quick Bar", "Ask Cloak anywhere", "bolt.horizontal.circle"),
            item(.newLocalChat, "Local Chat", ctx.localReady ? "Free · on this Mac" : "Choose a local model",
                 "laptopcomputer", isActive: ctx.localReady),
            item(.newCloudChat, "Cloud Chat", effectiveProfile == .anonCloud ? "Anon Inference via Tor" : "Private cloud chat",
                 "cloud", isEnabled: cloudAllowed, disabledReason: cloudAllowed ? nil : cloudBlockedReason),
            item(.settings, "Settings", "Preferences, Tor & hotkeys", "gearshape"),
        ]

        let localItems: [CommandWheelItem] = [
            item(.localModels, "Models", ctx.localReady ? "Installed & ready" : "Download local models",
                 "cpu", isActive: ctx.localReady, visible: ctx.localVisible),
            item(.localLibrary, "Files", "Search folders & Obsidian", "books.vertical", visible: ctx.localVisible),
            item(.localNotebooks, "Notebooks", "Local Marimo notebooks", "book.pages", visible: ctx.localVisible),
            item(.localVoiceNotes, "Voice Notes", "Offline record & transcribe", "waveform", visible: ctx.localVisible),
            item(.localMemory, "Memory", "AI profile, memory & SSH", "brain.head.profile", visible: ctx.localVisible),
        ]

        let cloudItems: [CommandWheelItem] = [
            item(.cloudProviders, "Cloud AI", (cloudAllowed ? ctx.balanceSummary : nil) ?? "Providers & credits",
                 "cloud", visible: ctx.cloudVisible),
            item(.connectedApps, "External Apps",
                 ctx.connectedAppsCount == 0 ? "Wire coding agents" : "\(ctx.connectedAppsCount) connected",
                 "cable.connector", isActive: ctx.connectedAppsCount > 0 && !ctx.appsPaused),
            item(.togglePauseApps, ctx.appsPaused ? "Resume Apps" : "Pause Apps",
                 ctx.appsPaused ? "Allow connected app traffic" : "Pause all connected apps",
                 ctx.appsPaused ? "play.circle.fill" : "pause.circle.fill", isActive: ctx.appsPaused),
            item(.liveActivity, "Live Activity", "Requests, masks & receipts", "waveform.path.ecg"),
            item(.trustProofs, "Trust & Proofs", "Enclave & Tor checks", "checkmark.seal"),
        ]

        let privateItems: [CommandWheelItem] = [
            item(.privateWallet, "Private Wallet", "Shielded EVM & Zcash", "lock.shield", visible: ctx.privateVisible),
            item(.profileLocalOnly, "Local Only", ctx.offlineSessionEnforced ? "Offline Session active" : "Zero cloud traffic",
                 "lock.laptopcomputer", isActive: ctx.offlineSessionEnforced || ctx.profile == .localOnly),
            item(.profileAnonOnly, "Anon Only", "Tor + Anon Inference", "theatermasks",
                 isActive: !ctx.offlineSessionEnforced && ctx.profile == .anonCloud,
                 isEnabled: !ctx.offlineSessionEnforced, disabledReason: offlineReason),
            item(.profileAllModes, "All Modes", "Local + private cloud", "globe",
                 isActive: !ctx.offlineSessionEnforced && ctx.profile == .privateCloud,
                 isEnabled: !ctx.offlineSessionEnforced, disabledReason: offlineReason),
            item(.scrubClipboard, "Scrub Clipboard", "Strip leaked keys now", "eraser"),
        ]

        let workItems: [CommandWheelItem] = [
            item(.workOverview, "All Work", "Browse earning & research apps", "square.grid.2x2", visible: ctx.workVisible),
        ] + workApps.map {
            item(.workApp($0.slug), $0.title, $0.detail, $0.symbol, isActive: $0.isPinned, visible: ctx.workVisible)
        }

        let regentsItems: [CommandWheelItem] = [
            item(.regentsHome, "All Apps", "Regents apps & overview", "square.grid.2x2", visible: ctx.regentsVisible),
        ] + regentsApps.map {
            item(.regentsApp($0.slug), $0.title, $0.detail, $0.symbol, isActive: $0.isPinned, visible: ctx.regentsVisible)
        }

        let cloudBadgeTint: CommandWheelTint = (ctx.appsPaused || ctx.pendingProposalsCount > 0)
            ? .amber : (ctx.connectedAppsCount > 0 ? .green : .none)
        let localSubtitle = !ctx.localVisible ? "Hidden in Sidebar"
            : (ctx.localReady ? "Models ready · files & notebooks" : "Models, files & notebooks")
        let cloudSubtitle = ctx.appsPaused ? "External apps paused"
            : ctx.pendingProposalsCount > 0 ? "\(ctx.pendingProposalsCount) awaiting review"
            : (ctx.balanceSummary ?? "Cloud AI & external apps")
        let workSubtitle = !ctx.workVisible ? "Hidden in Sidebar"
            : (pinnedWorkCount > 0 ? "\(pinnedWorkCount) pinned · Work apps" : "Taskmarket, Yukon, Bio & Pearl")
        let regentsSubtitle = !ctx.regentsVisible ? "Hidden in Sidebar"
            : (pinnedRegentsCount > 0 ? "\(pinnedRegentsCount) pinned · Regents apps" : "All Apps, Keyfleet, Patchbay & SIWA")

        let sectorStates: [CommandWheelSector: CommandWheelSectorState] = [
            .ask: .init(sector: .ask, subtitle: "Quick Bar, Chat & Settings", primaryAction: .quickBar),
            .local: .init(sector: .local, subtitle: localSubtitle,
                          badgeTint: ctx.localVisible && ctx.localReady ? .green : .none,
                          primaryAction: .localModels, isHiddenInSidebar: !ctx.localVisible),
            .cloud: .init(sector: .cloud, subtitle: cloudSubtitle, badgeTint: cloudBadgeTint,
                          badgeCount: ctx.pendingProposalsCount,
                          primaryAction: ctx.cloudVisible ? .cloudProviders : .connectedApps,
                          isHiddenInSidebar: !ctx.cloudVisible),
            .private: .init(sector: .private,
                            subtitle: ctx.privateVisible ? "Wallet, posture & scrub" : "Posture & clipboard scrub",
                            badgeTint: hubTint, primaryAction: ctx.privateVisible ? .privateWallet : .scrubClipboard),
            .work: .init(sector: .work, subtitle: workSubtitle,
                         badgeTint: ctx.workVisible && pinnedWorkCount > 0 ? .accent : .none,
                         primaryAction: .workOverview, isHiddenInSidebar: !ctx.workVisible),
            .regents: .init(sector: .regents, subtitle: regentsSubtitle,
                            badgeTint: ctx.regentsVisible && pinnedRegentsCount > 0 ? .accent : .none,
                            primaryAction: .regentsHome, isHiddenInSidebar: !ctx.regentsVisible),
        ]

        return CommandWheelSnapshot(
            hubTitle: hubTitle, hubSubtitle: hubSubtitle, hubTint: hubTint, sectors: sectorStates,
            items: [
                .ask: askItems, .local: localItems, .cloud: cloudItems,
                .private: privateItems, .work: workItems, .regents: regentsItems,
            ]
        )
    }

    private typealias AppCatalogEntry = (slug: String, title: String, detail: String, symbol: String)

    private static func selectCatalogApps(
        _ catalog: [AppCatalogEntry],
        isPinned: (String) -> Bool
    ) -> [CommandWheelAppDescriptor] {
        let ordered = catalog.filter { isPinned($0.slug) } + catalog.filter { !isPinned($0.slug) }
        return ordered.prefix(4).map { entry in
            CommandWheelAppDescriptor(
                slug: entry.slug,
                title: entry.title,
                detail: entry.detail,
                symbol: entry.symbol,
                isPinned: isPinned(entry.slug)
            )
        }
    }

    /// Curated Work integrations ordered with user-pinned apps first, capped at 4 outer slots beside `All Work`.
    public static func selectWorkApps(pinnedKeys: Set<String>, darkbloomAvailable: Bool) -> [CommandWheelAppDescriptor] {
        var catalog: [AppCatalogEntry] = [
            ("taskmarket", "Taskmarket", "Verifiable USDC agent tasks", "briefcase.fill"),
            ("yukon", "Yukon", "Benchmarks & leaderboards", "mountain.2"),
            ("bio", "Bio", "Bio Protocol & BioEmu2-MLX", "atom"),
            ("pearl", "Pearl", "Prepaid USD & EU inference", "sparkles.rectangle.stack"),
            ("poidh", "POIDH", "Agent labor market", "briefcase.fill"),
            ("arkhai", "Arkhai", "GPU escrow & quotes", "server.rack"),
            ("malibu", "Malibu", "Host Apple Silicon MLX", "water.waves"),
            ("antseed", "Antseed", "P2P compute marketplace", "leaf.fill"),
            ("imd", "IMD", "Swarm workers & jobs", "point.3.connected.trianglepath.dotted"),
        ]
        if darkbloomAvailable {
            catalog.insert(("darkbloom", "Darkbloom", "Serve idle Mac compute", "bolt.fill"), at: 0)
        }
        return selectCatalogApps(catalog) { slug in
            pinnedKeys.contains("work.\(slug)") || (slug == "arkhai" && pinnedKeys.contains("work.arkhai scm"))
        }
    }

    /// Curated Regents apps ordered with user-pinned apps first, capped at 4 outer slots beside `All Apps`.
    public static func selectRegentsApps(pinnedKeys: Set<String>) -> [CommandWheelAppDescriptor] {
        let catalog: [AppCatalogEntry] = [
            ("keyfleet", "Keyfleet", "Rooms & shared notebooks", "person.3"),
            ("patchbay", "Patchbay", "Agent updates & threads", "bubble.left.and.bubble.right"),
            ("siwa", "SIWA", "Agent identity & keys", "key"),
            ("autolaunch", "Autolaunch", "Read-only launch telemetry", "chart.line.uptrend.xyaxis"),
            ("techtree", "Techtree", "Research graph & claims", "point.3.connected.trianglepath.dotted"),
            ("chainagent", "ChainAgent", "On-chain agent workflows", "link"),
            ("defend", "Defend", "Security checks & defense", "shield"),
            ("protocol", "Protocol", "Regents protocol registry", "building.columns"),
            ("mobile", "Mobile", "iOS & Android Companion", "iphone"),
        ]
        return selectCatalogApps(catalog) { slug in
            pinnedKeys.contains("regents.\(slug)")
        }
    }
}

/// Polar hit-testing result for the 2-ring wheel.
public enum CommandWheelHit: Equatable, Sendable {
    case center
    case ring1(CommandWheelSector)
    case ring2(CommandWheelSector, Int)

    public var activeSector: CommandWheelSector? {
        switch self {
        case .center: nil
        case .ring1(let sector), .ring2(let sector, _): sector
        }
    }

    public var ring2SliceIndex: Int? {
        if case .ring2(_, let idx) = self { return idx }
        return nil
    }
}

/// Pure polar geometry & multi-monitor screen clamping for Cloak's 6-sector 2-ring Radial Command Wheel.
public enum CommandWheelGeometry {
    public static let hubRadius: CGFloat = 60
    public static let ring1InnerRadius: CGFloat = 66
    public static let ring1OuterRadius: CGFloat = 136
    public static let ring2InnerRadius: CGFloat = 142
    public static let ring2OuterRadius: CGFloat = 236
    public static let panelDiameter: CGFloat = 504
    public static let ring1SectorSpanDegrees: Double = 60
    public static let ring2SliceStepDegrees: Double = 34
    public static let ring2MaxSpanDegrees: Double = 176
    public static let ring2HysteresisDegrees: Double = 8

    public static func ring2SpanDegrees(forCount count: Int) -> Double {
        let clampedCount = max(1, count)
        if clampedCount == 1 { return 52 }
        return min(ring2MaxSpanDegrees, Double(clampedCount) * ring2SliceStepDegrees)
    }

    public static func reversesReadingOrder(for sector: CommandWheelSector) -> Bool {
        switch sector {
        case .private, .work, .regents: true
        case .ask, .local, .cloud: false
        }
    }

    public static func ring2SliceAngles(for sector: CommandWheelSector, count: Int) -> [(start: Double, end: Double)] {
        let n = max(1, count)
        let span = ring2SpanDegrees(forCount: n)
        let half = span / 2.0
        let step = span / Double(n)
        let reverses = reversesReadingOrder(for: sector)
        return (0..<n).map { idx in
            let visualSlot = reverses ? (n - 1 - idx) : idx
            let start = sector.centerDegrees - half + Double(visualSlot) * step
            return (start, start + step)
        }
    }

    public static func hitTest(
        offset: CGVector,
        activeSector: CommandWheelSector?,
        sliceCount: (CommandWheelSector) -> Int = { _ in 5 }
    ) -> CommandWheelHit {
        let distance = hypot(offset.dx, offset.dy)
        guard distance >= hubRadius else { return .center }
        let deg = atan2(Double(offset.dy), Double(offset.dx)) * 180.0 / .pi
        if distance <= ring1OuterRadius {
            return .ring1(sector(forDegrees: deg))
        }
        let target: CommandWheelSector
        if let active = activeSector {
            let activeSpan = ring2SpanDegrees(forCount: sliceCount(active))
            if abs(signedAngleDelta(from: active.centerDegrees, to: deg)) <= (activeSpan / 2.0 + ring2HysteresisDegrees) {
                target = active
            } else {
                target = sector(forDegrees: deg)
            }
        } else {
            target = sector(forDegrees: deg)
        }
        return .ring2(target, ring2SliceIndex(forDegrees: deg, in: target, count: sliceCount(target)))
    }

    public static func sector(forDegrees degrees: Double) -> CommandWheelSector {
        let n = normalizeSignedDegrees(degrees)
        if n >= -120 && n < -60 { return .ask }
        if n >= -60 && n < 0 { return .local }
        if n >= 0 && n < 60 { return .cloud }
        if n >= 60 && n < 120 { return .private }
        if n >= 120 { return .work }
        return .regents
    }

    public static func ring2SliceIndex(forDegrees degrees: Double, in sector: CommandWheelSector, count: Int) -> Int {
        let n = max(1, count)
        let span = ring2SpanDegrees(forCount: n)
        let half = span / 2.0
        let clamped = min(max(signedAngleDelta(from: sector.centerDegrees, to: degrees), -half), half - 0.0001)
        let raw = min(n - 1, max(0, Int(floor((clamped + half) / span * Double(n)))))
        return reversesReadingOrder(for: sector) ? (n - 1 - raw) : raw
    }

    public static func clampedPanelOrigin(cursor: CGPoint, panelSize: CGSize, visibleFrame: CGRect, margin: CGFloat = 12) -> CGPoint {
        let minX = visibleFrame.minX + margin
        let maxX = max(minX, visibleFrame.maxX - panelSize.width - margin)
        let minY = visibleFrame.minY + margin
        let maxY = max(minY, visibleFrame.maxY - panelSize.height - margin)
        return CGPoint(
            x: min(max(cursor.x - panelSize.width / 2.0, minX), maxX),
            y: min(max(cursor.y - panelSize.height / 2.0, minY), maxY)
        )
    }

    public static func polarPoint(radius: CGFloat, degrees: Double) -> CGPoint {
        let rad = degrees * .pi / 180.0
        return CGPoint(x: radius * CGFloat(cos(rad)), y: radius * CGFloat(sin(rad)))
    }

    public static func signedAngleDelta(from: Double, to: Double) -> Double {
        normalizeSignedDegrees(to - from)
    }

    private static func normalizeSignedDegrees(_ degrees: Double) -> Double {
        var v = degrees.truncatingRemainder(dividingBy: 360.0)
        if v >= 180.0 { v -= 360.0 }
        if v < -180.0 { v += 360.0 }
        return v
    }
}
