import CoreGraphics
import Foundation

/// The four cardinal pillars of Cloak's 2-ring Radial Command Wheel.
public enum CommandWheelQuadrant: String, CaseIterable, Identifiable, Sendable {
    case north, east, south, west
    public var id: Self { self }

    public var title: String {
        switch self { case .north: "ASK"; case .east: "POSTURE"; case .south: "PROTECT"; case .west: "OPEN" }
    }
    public var symbol: String {
        switch self {
        case .north: "bubble.left.and.bubble.right"; case .east: "shield.lefthalf.filled"
        case .south: "lock.shield"; case .west: "square.grid.2x2"
        }
    }
    /// Center angle in SwiftUI screen coordinates (0° = East, +90° = South, -90° = North, 180° = West).
    public var centerDegrees: Double {
        switch self { case .north: -90; case .east: 0; case .south: 90; case .west: 180 }
    }
    /// Ring 1 angular bounds `[startDegrees, endDegrees]` in SwiftUI coordinates.
    public var ring1RangeDegrees: (start: Double, end: Double) { (centerDegrees - 45, centerDegrees + 45) }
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
    case quickBar, newLocalChat, newCloudChat, voiceNote
    case profileLocalOnly, profileAnonOnly, profileAllModes, togglePauseApps
    case scrubClipboard, testSecretBlock, liveActivity, trustProofs
    case connectedApps, cloudAndFunds, library, settings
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

    public init(id: CommandWheelActionID, title: String, symbol: String, isActive: Bool = false, isEnabled: Bool = true, disabledReason: String? = nil) {
        self.id = id; self.title = title; self.symbol = symbol
        self.isActive = isActive; self.isEnabled = isEnabled; self.disabledReason = disabledReason
    }
}

/// Immutable live state rendered inside the Command Wheel hub and outer wedges.
public struct CommandWheelSnapshot: Equatable, Sendable {
    public let hubTitle: String
    public let hubSubtitle: String
    public let items: [CommandWheelQuadrant: [CommandWheelItem]]

    public init(hubTitle: String, hubSubtitle: String, items: [CommandWheelQuadrant: [CommandWheelItem]]) {
        self.hubTitle = hubTitle; self.hubSubtitle = hubSubtitle; self.items = items
    }

    public func item(for quadrant: CommandWheelQuadrant, sliceIndex: Int) -> CommandWheelItem? {
        guard let list = items[quadrant], list.indices.contains(sliceIndex) else { return nil }
        return list[sliceIndex]
    }

    public static func build(
        profile: SecurityProfile, localReady: Bool, connectedAppsCount: Int, appsPaused: Bool, balanceSummary: String? = nil
    ) -> CommandWheelSnapshot {
        let appPart = appsPaused ? "Apps paused"
            : connectedAppsCount == 1 ? "1 app"
            : connectedAppsCount > 1 ? "\(connectedAppsCount) apps"
            : (localReady ? "Local ready" : "Ready")
        let subtitle = if let balanceSummary, profile.allowsAnyCloud { "\(appPart) · \(balanceSummary)" }
            else if localReady && connectedAppsCount > 0 && !appsPaused { "Local ready · \(appPart)" }
            else { appPart }
        let cloudAllowed = profile.allowsAnyCloud
        return CommandWheelSnapshot(
            hubTitle: profile.title,
            hubSubtitle: subtitle,
            items: [
                .north: [
                    .init(id: .quickBar, title: "Quick Bar", symbol: "bolt.horizontal.circle"),
                    .init(id: .newLocalChat, title: "Local Chat", symbol: "laptopcomputer"),
                    .init(id: .newCloudChat, title: "Cloud Chat", symbol: "cloud", isEnabled: cloudAllowed, disabledReason: cloudAllowed ? nil : "Disabled in Local only"),
                    .init(id: .voiceNote, title: "Voice Note", symbol: "waveform"),
                ],
                .east: [
                    .init(id: .profileLocalOnly, title: "Local Only", symbol: "laptopcomputer", isActive: profile == .localOnly),
                    .init(id: .profileAnonOnly, title: "Anon Only", symbol: "theatermasks", isActive: profile == .anonCloud),
                    .init(id: .profileAllModes, title: "All Modes", symbol: "globe", isActive: profile == .privateCloud),
                    .init(id: .togglePauseApps, title: appsPaused ? "Resume Apps" : "Pause Apps", symbol: appsPaused ? "play.circle.fill" : "pause.circle.fill", isActive: appsPaused),
                ],
                .south: [
                    .init(id: .scrubClipboard, title: "Scrub Clipboard", symbol: "eraser"),
                    .init(id: .testSecretBlock, title: "Test Secret Block", symbol: "flask"),
                    .init(id: .liveActivity, title: "Live Activity", symbol: "waveform.path.ecg"),
                    .init(id: .trustProofs, title: "Trust & Proofs", symbol: "checkmark.seal"),
                ],
                .west: [
                    .init(id: .connectedApps, title: "Connected Apps", symbol: "cable.connector"),
                    .init(id: .cloudAndFunds, title: "Cloud & Funds", symbol: "creditcard"),
                    .init(id: .library, title: "Library", symbol: "books.vertical"),
                    .init(id: .settings, title: "Settings", symbol: "gearshape"),
                ],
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
        switch self { case .center: nil; case .ring1(let q), .ring2(let q, _): q }
    }
    public var ring2SliceIndex: Int? {
        if case .ring2(_, let idx) = self { return idx }; return nil
    }
}

/// Pure polar geometry & multi-monitor screen clamping for Cloak's 2-ring Radial Command Wheel.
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

    public static func ring2SliceAngles(for quadrant: CommandWheelQuadrant) -> [(start: Double, end: Double)] {
        let half = ring2TotalSpanDegrees / 2.0, step = ring2TotalSpanDegrees / Double(sliceCount)
        let reverses = (quadrant == .south || quadrant == .west)
        return (0..<sliceCount).map { idx in
            let start = quadrant.centerDegrees - half + Double(reverses ? (sliceCount - 1 - idx) : idx) * step
            return (start, start + step)
        }
    }

    public static func hitTest(offset: CGVector, activeQuadrant: CommandWheelQuadrant?) -> CommandWheelHit {
        let distance = hypot(offset.dx, offset.dy)
        guard distance >= hubRadius else { return .center }
        let deg = atan2(Double(offset.dy), Double(offset.dx)) * 180.0 / .pi
        if distance <= ring1OuterRadius { return .ring1(cardinalQuadrant(forDegrees: deg)) }
        let target: CommandWheelQuadrant = if let q = activeQuadrant,
            abs(signedAngleDelta(from: q.centerDegrees, to: deg)) <= (ring2TotalSpanDegrees / 2.0 + ring2HysteresisDegrees)
        { q } else { cardinalQuadrant(forDegrees: deg) }
        return .ring2(target, ring2SliceIndex(forDegrees: deg, in: target))
    }

    public static func cardinalQuadrant(forDegrees degrees: Double) -> CommandWheelQuadrant {
        let n = normalizeSignedDegrees(degrees)
        return n >= -135 && n < -45 ? .north : (n >= -45 && n < 45 ? .east : (n >= 45 && n < 135 ? .south : .west))
    }

    public static func ring2SliceIndex(forDegrees degrees: Double, in quadrant: CommandWheelQuadrant) -> Int {
        let half = ring2TotalSpanDegrees / 2.0
        let clamped = min(max(signedAngleDelta(from: quadrant.centerDegrees, to: degrees), -half), half - 0.0001)
        let raw = min(sliceCount - 1, max(0, Int(floor((clamped + half) / ring2TotalSpanDegrees * Double(sliceCount)))))
        return (quadrant == .south || quadrant == .west) ? (sliceCount - 1 - raw) : raw
    }

    public static func clampedPanelOrigin(cursor: CGPoint, panelSize: CGSize, visibleFrame: CGRect, margin: CGFloat = 12) -> CGPoint {
        let minX = visibleFrame.minX + margin, maxX = max(minX, visibleFrame.maxX - panelSize.width - margin)
        let minY = visibleFrame.minY + margin, maxY = max(minY, visibleFrame.maxY - panelSize.height - margin)
        return CGPoint(x: min(max(cursor.x - panelSize.width / 2.0, minX), maxX), y: min(max(cursor.y - panelSize.height / 2.0, minY), maxY))
    }

    public static func polarPoint(radius: CGFloat, degrees: Double) -> CGPoint {
        let rad = degrees * .pi / 180.0
        return CGPoint(x: radius * CGFloat(cos(rad)), y: radius * CGFloat(sin(rad)))
    }

    public static func signedAngleDelta(from: Double, to: Double) -> Double { normalizeSignedDegrees(to - from) }

    private static func normalizeSignedDegrees(_ degrees: Double) -> Double {
        var v = degrees.truncatingRemainder(dividingBy: 360.0)
        if v >= 180.0 { v -= 360.0 }; if v < -180.0 { v += 360.0 }
        return v
    }
}
