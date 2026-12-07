import CoreGraphics
import Foundation

/// The four cardinal pillars of Cloak's 2-ring Radial Command Wheel.
public enum CommandWheelQuadrant: String, CaseIterable, Identifiable, Sendable {
    case north
    case east
    case south
    case west

    public var id: Self { self }

    public var title: String {
        switch self {
        case .north: "ASK"
        case .east: "POSTURE"
        case .south: "PROTECT"
        case .west: "OPEN"
        }
    }

    public var symbol: String {
        switch self {
        case .north: "bubble.left.and.bubble.right"
        case .east: "shield.lefthalf.filled"
        case .south: "lock.shield"
        case .west: "square.grid.2x2"
        }
    }

    /// Center angle in SwiftUI screen coordinates (0° = East, +90° = South, -90° = North, 180° = West).
    public var centerDegrees: Double {
        switch self {
        case .north: -90
        case .east: 0
        case .south: 90
        case .west: 180
        }
    }

    /// Ring 1 angular bounds `[startDegrees, endDegrees]` in SwiftUI coordinates.
    public var ring1RangeDegrees: (start: Double, end: Double) {
        (centerDegrees - 45, centerDegrees + 45)
    }

    /// Ring 2 ordered action slots (4 per quadrant = 16 total actions).
    public var actionIDs: [CommandWheelActionID] {
        switch self {
        case .north: [.quickBar, .newLocalChat, .newCloudChat, .voiceNote]
        case .east: [.profileLocalOnly, .profileAnonOnly, .profileAllModes, .togglePauseApps]
        case .south: [.scrubClipboard, .testSecretBlock, .liveActivity, .trustProofs]
        case .west: [.connectedApps, .cloudAndFunds, .library, .settings]
        }
    }
}

/// Every command reachable in a single flick on the 4×4 Radial Command Wheel.
public enum CommandWheelActionID: String, CaseIterable, Identifiable, Sendable {
    // North — Ask
    case quickBar
    case newLocalChat
    case newCloudChat
    case voiceNote

    // East — Posture
    case profileLocalOnly
    case profileAnonOnly
    case profileAllModes
    case togglePauseApps

    // South — Protect
    case scrubClipboard
    case testSecretBlock
    case liveActivity
    case trustProofs

    // West — Open
    case connectedApps
    case cloudAndFunds
    case library
    case settings

    public var id: Self { self }

    public var quadrant: CommandWheelQuadrant {
        switch self {
        case .quickBar, .newLocalChat, .newCloudChat, .voiceNote: .north
        case .profileLocalOnly, .profileAnonOnly, .profileAllModes, .togglePauseApps: .east
        case .scrubClipboard, .testSecretBlock, .liveActivity, .trustProofs: .south
        case .connectedApps, .cloudAndFunds, .library, .settings: .west
        }
    }
}

/// Display metadata for a single Ring 2 action wedge.
public struct CommandWheelItem: Equatable, Identifiable, Sendable {
    public let id: CommandWheelActionID
    public let title: String
    public let symbol: String
    public let isActive: Bool
    public let isEnabled: Bool
    public let disabledReason: String?

    public init(
        id: CommandWheelActionID,
        title: String,
        symbol: String,
        isActive: Bool = false,
        isEnabled: Bool = true,
        disabledReason: String? = nil
    ) {
        self.id = id
        self.title = title
        self.symbol = symbol
        self.isActive = isActive
        self.isEnabled = isEnabled
        self.disabledReason = disabledReason
    }
}

/// Immutable live state rendered inside the Command Wheel hub and outer wedges.
public struct CommandWheelSnapshot: Equatable, Sendable {
    public let hubTitle: String
    public let hubSubtitle: String
    public let items: [CommandWheelQuadrant: [CommandWheelItem]]

    public init(
        hubTitle: String,
        hubSubtitle: String,
        items: [CommandWheelQuadrant: [CommandWheelItem]]
    ) {
        self.hubTitle = hubTitle
        self.hubSubtitle = hubSubtitle
        self.items = items
    }

    public func item(for quadrant: CommandWheelQuadrant, sliceIndex: Int) -> CommandWheelItem? {
        guard let list = items[quadrant], list.indices.contains(sliceIndex) else { return nil }
        return list[sliceIndex]
    }

    /// Builds a live 4×4 snapshot from Cloak's runtime posture and counts.
    public static func build(
        profile: SecurityProfile,
        localReady: Bool,
        connectedAppsCount: Int,
        appsPaused: Bool,
        balanceSummary: String? = nil
    ) -> CommandWheelSnapshot {
        let appPart: String = if appsPaused {
            "Apps paused"
        } else if connectedAppsCount == 1 {
            "1 app"
        } else if connectedAppsCount > 1 {
            "\(connectedAppsCount) apps"
        } else {
            localReady ? "Local ready" : "Ready"
        }
        let subtitle: String = if let balanceSummary, profile.allowsAnyCloud {
            "\(appPart) · \(balanceSummary)"
        } else if localReady && connectedAppsCount > 0 && !appsPaused {
            "Local ready · \(appPart)"
        } else {
            appPart
        }

        let cloudAllowed = profile.allowsAnyCloud
        let north: [CommandWheelItem] = [
            CommandWheelItem(id: .quickBar, title: "Quick Bar", symbol: "bolt.horizontal.circle"),
            CommandWheelItem(id: .newLocalChat, title: "Local Chat", symbol: "laptopcomputer"),
            CommandWheelItem(
                id: .newCloudChat,
                title: "Cloud Chat",
                symbol: "cloud",
                isEnabled: cloudAllowed,
                disabledReason: cloudAllowed ? nil : "Disabled in Local only"
            ),
            CommandWheelItem(id: .voiceNote, title: "Voice Note", symbol: "waveform"),
        ]

        let east: [CommandWheelItem] = [
            CommandWheelItem(
                id: .profileLocalOnly,
                title: "Local Only",
                symbol: "laptopcomputer",
                isActive: profile == .localOnly
            ),
            CommandWheelItem(
                id: .profileAnonOnly,
                title: "Anon Only",
                symbol: "theatermasks",
                isActive: profile == .anonCloud
            ),
            CommandWheelItem(
                id: .profileAllModes,
                title: "All Modes",
                symbol: "globe",
                isActive: profile == .privateCloud
            ),
            CommandWheelItem(
                id: .togglePauseApps,
                title: appsPaused ? "Resume Apps" : "Pause Apps",
                symbol: appsPaused ? "play.circle.fill" : "pause.circle.fill",
                isActive: appsPaused
            ),
        ]

        let south: [CommandWheelItem] = [
            CommandWheelItem(id: .scrubClipboard, title: "Scrub Clipboard", symbol: "eraser"),
            CommandWheelItem(id: .testSecretBlock, title: "Test Secret Block", symbol: "flask"),
            CommandWheelItem(id: .liveActivity, title: "Live Activity", symbol: "waveform.path.ecg"),
            CommandWheelItem(id: .trustProofs, title: "Trust & Proofs", symbol: "checkmark.seal"),
        ]

        let west: [CommandWheelItem] = [
            CommandWheelItem(id: .connectedApps, title: "Connected Apps", symbol: "cable.connector"),
            CommandWheelItem(id: .cloudAndFunds, title: "Cloud & Funds", symbol: "creditcard"),
            CommandWheelItem(id: .library, title: "Library", symbol: "books.vertical"),
            CommandWheelItem(id: .settings, title: "Settings", symbol: "gearshape"),
        ]

        return CommandWheelSnapshot(
            hubTitle: profile.title,
            hubSubtitle: subtitle,
            items: [
                .north: north,
                .east: east,
                .south: south,
                .west: west,
            ]
        )
    }
}

/// Polar hit-testing result for the 2-ring wheel.
public enum CommandWheelHit: Equatable, Sendable {
    case center
    case ring1(CommandWheelQuadrant)
    case ring2(CommandWheelQuadrant, Int)

    public var activeQuadrant: CommandWheelQuadrant? {
        switch self {
        case .center: nil
        case .ring1(let q), .ring2(let q, _): q
        }
    }

    public var ring2SliceIndex: Int? {
        switch self {
        case .ring2(_, let idx): idx
        case .center, .ring1: nil
        }
    }
}

/// Pure polar geometry & multi-monitor screen clamping for Cloak's 2-ring Radial Command Wheel.
///
/// Angles follow SwiftUI screen coordinates (0° = East, +90° = South, -90° = North, ±180° = West),
/// where `+dy` points downward in SwiftUI view space.
public enum CommandWheelGeometry {
    public static let hubRadius: CGFloat = 54
    public static let ring1InnerRadius: CGFloat = 58
    public static let ring1OuterRadius: CGFloat = 126
    public static let ring2InnerRadius: CGFloat = 130
    public static let ring2OuterRadius: CGFloat = 216
    public static let panelDiameter: CGFloat = 464
    public static let ring2TotalSpanDegrees: Double = 148
    public static let sliceCount: Int = 4
    public static let ring2HysteresisDegrees: Double = 8

    /// Angular slice bounds `(start, end)` in SwiftUI degrees for each of the 4 Ring 2 wedges
    /// in visual reading order (left-to-right for North/South, top-to-bottom for East/West).
    public static func ring2SliceAngles(for quadrant: CommandWheelQuadrant) -> [(start: Double, end: Double)] {
        let half = ring2TotalSpanDegrees / 2.0
        let step = ring2TotalSpanDegrees / Double(sliceCount)
        let center = quadrant.centerDegrees

        // North (-90°) sweeps left-to-right (-164° -> -16°): increasing angle.
        // East (0°) sweeps top-to-bottom (-74° -> +74°): increasing angle.
        // South (+90°) sweeps left-to-right (+164° -> +16°): decreasing angle so index 0 sits on the left.
        // West (180°) sweeps top-to-bottom (+254° -> +106°): decreasing angle so index 0 sits at the top.
        let reversesForReadingOrder = (quadrant == .south || quadrant == .west)

        return (0..<sliceCount).map { idx in
            let visualIndex = reversesForReadingOrder ? (sliceCount - 1 - idx) : idx
            let start = center - half + Double(visualIndex) * step
            let end = start + step
            return (start, end)
        }
    }

    /// Computes polar hit-test target from an offset `(dx, dy)` relative to the wheel center
    /// in SwiftUI view coordinates (`+dx` right, `+dy` down).
    public static func hitTest(
        offset: CGVector,
        activeQuadrant: CommandWheelQuadrant?
    ) -> CommandWheelHit {
        let distance = hypot(offset.dx, offset.dy)
        guard distance >= hubRadius else {
            return .center
        }

        let angleDegrees = atan2(Double(offset.dy), Double(offset.dx)) * 180.0 / .pi

        if distance <= ring1OuterRadius {
            return .ring1(cardinalQuadrant(forDegrees: angleDegrees))
        }

        // In Ring 2, honor hysteresis for the currently open quadrant so outward diagonal
        // flicks into outer slices 0 and 3 never snap prematurely to a neighboring quadrant.
        let targetQuadrant: CommandWheelQuadrant
        if let activeQuadrant,
           abs(signedAngleDelta(from: activeQuadrant.centerDegrees, to: angleDegrees))
                <= (ring2TotalSpanDegrees / 2.0 + ring2HysteresisDegrees)
        {
            targetQuadrant = activeQuadrant
        } else {
            targetQuadrant = cardinalQuadrant(forDegrees: angleDegrees)
        }

        let slice = ring2SliceIndex(forDegrees: angleDegrees, in: targetQuadrant)
        return .ring2(targetQuadrant, slice)
    }

    /// Maps an angle in degrees (SwiftUI space) to its nearest cardinal quadrant.
    public static func cardinalQuadrant(forDegrees degrees: Double) -> CommandWheelQuadrant {
        let normalized = normalizeSignedDegrees(degrees)
        if normalized >= -135 && normalized < -45 { return .north }
        if normalized >= -45 && normalized < 45 { return .east }
        if normalized >= 45 && normalized < 135 { return .south }
        return .west
    }

    /// Maps an angle in degrees to slice `0..<4` within `quadrant`'s Ring 2 sub-arc.
    public static func ring2SliceIndex(forDegrees degrees: Double, in quadrant: CommandWheelQuadrant) -> Int {
        let half = ring2TotalSpanDegrees / 2.0
        let delta = signedAngleDelta(from: quadrant.centerDegrees, to: degrees)
        let clamped = min(max(delta, -half), half - 0.0001)
        let normalized = (clamped + half) / ring2TotalSpanDegrees // [0, 1)
        let rawIndex = min(sliceCount - 1, max(0, Int(floor(normalized * Double(sliceCount)))))
        let reversesForReadingOrder = (quadrant == .south || quadrant == .west)
        return reversesForReadingOrder ? (sliceCount - 1 - rawIndex) : rawIndex
    }

    /// Centers a wheel panel of `panelSize` on `cursor` (AppKit bottom-left screen coordinates),
    /// clamping cleanly inside `visibleFrame` with `margin` padding so it never clips off-screen.
    public static func clampedPanelOrigin(
        cursor: CGPoint,
        panelSize: CGSize,
        visibleFrame: CGRect,
        margin: CGFloat = 12
    ) -> CGPoint {
        let idealX = cursor.x - panelSize.width / 2.0
        let idealY = cursor.y - panelSize.height / 2.0
        let minX = visibleFrame.minX + margin
        let maxX = max(minX, visibleFrame.maxX - panelSize.width - margin)
        let minY = visibleFrame.minY + margin
        let maxY = max(minY, visibleFrame.maxY - panelSize.height - margin)
        return CGPoint(
            x: min(max(idealX, minX), maxX),
            y: min(max(idealY, minY), maxY)
        )
    }

    /// Midpoint `(x, y)` in SwiftUI local coordinates relative to `(0, 0)` center for a wedge label.
    public static func polarPoint(radius: CGFloat, degrees: Double) -> CGPoint {
        let radians = degrees * .pi / 180.0
        return CGPoint(
            x: radius * CGFloat(cos(radians)),
            y: radius * CGFloat(sin(radians))
        )
    }

    /// Shortest signed angular delta `(to - from)` in `[-180, +180)`.
    public static func signedAngleDelta(from: Double, to: Double) -> Double {
        normalizeSignedDegrees(to - from)
    }

    private static func normalizeSignedDegrees(_ degrees: Double) -> Double {
        var value = degrees.truncatingRemainder(dividingBy: 360.0)
        if value >= 180.0 { value -= 360.0 }
        if value < -180.0 { value += 360.0 }
        return value
    }
}
