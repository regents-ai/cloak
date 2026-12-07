import CoreGraphics
import Testing
@testable import CloakChat

@Suite("Command Wheel Polar Geometry & Action Model")
struct CommandWheelTests {
    @Test("Center hub acts as a dead zone for cancel")
    func centerDeadZone() {
        #expect(CommandWheelGeometry.hitTest(offset: .zero, activeQuadrant: nil) == .center)
        #expect(CommandWheelGeometry.hitTest(offset: CGVector(dx: 20, dy: -30), activeQuadrant: .north) == .center)
        #expect(CommandWheelGeometry.hitTest(offset: CGVector(dx: 53, dy: 0), activeQuadrant: .east) == .center)
    }

    @Test("Ring 1 maps all four cardinal directions cleanly")
    func ring1CardinalDirections() {
        #expect(CommandWheelGeometry.hitTest(offset: CGVector(dx: 0, dy: -90), activeQuadrant: nil) == .ring1(.north))
        #expect(CommandWheelGeometry.hitTest(offset: CGVector(dx: 90, dy: 0), activeQuadrant: nil) == .ring1(.east))
        #expect(CommandWheelGeometry.hitTest(offset: CGVector(dx: 0, dy: 90), activeQuadrant: nil) == .ring1(.south))
        #expect(CommandWheelGeometry.hitTest(offset: CGVector(dx: -90, dy: 0), activeQuadrant: nil) == .ring1(.west))
    }

    @Test("Ring 2 maps all four outer slices left-to-right for South (matching screenshot layout)")
    func ring2SouthSlices() {
        let r = Double(175)
        // Leftmost South slice (index 0: Scrub Clipboard) sits around +145° (bottom-left)
        let left = CGVector(dx: r * cos(145 * .pi / 180), dy: r * sin(145 * .pi / 180))
        // Rightmost South slice (index 3: Trust & Proofs) sits around +35° (bottom-right)
        let right = CGVector(dx: r * cos(35 * .pi / 180), dy: r * sin(35 * .pi / 180))

        #expect(CommandWheelGeometry.hitTest(offset: left, activeQuadrant: .south) == .ring2(.south, 0))
        #expect(CommandWheelGeometry.hitTest(offset: right, activeQuadrant: .south) == .ring2(.south, 3))
    }

    @Test("Ring 2 hysteresis keeps active quadrant locked during outward diagonal flicks")
    func ring2Hysteresis() {
        // Angle +20° is normally East (-45..+45), but with activeQuadrant == .south,
        // +20° is 70° away from South (+90°), well within South's ±74° outer arc!
        let r = Double(175)
        let diagonal = CGVector(dx: r * cos(20 * .pi / 180), dy: r * sin(20 * .pi / 180))
        #expect(CommandWheelGeometry.hitTest(offset: diagonal, activeQuadrant: .south) == .ring2(.south, 3))
    }

    @Test("Multi-monitor clamping keeps panel fully inside visibleFrame")
    func multiMonitorClamping() {
        let visible = CGRect(x: 1728, y: 0, width: 2560, height: 1415)
        let size = CGSize(width: 464, height: 464)
        let nearEdge = CGPoint(x: 1735, y: 1410)
        let origin = CommandWheelGeometry.clampedPanelOrigin(
            cursor: nearEdge,
            panelSize: size,
            visibleFrame: visible,
            margin: 12
        )
        #expect(origin.x >= visible.minX + 12)
        #expect(origin.y + size.height <= visible.maxY - 12)
    }

    @Test("Snapshot gates Cloud Chat under Local Only and flips Pause Apps dynamically")
    func snapshotPostureState() {
        let localSnap = CommandWheelSnapshot.build(
            profile: .localOnly,
            localReady: true,
            connectedAppsCount: 2,
            appsPaused: true
        )
        #expect(localSnap.hubTitle == "Local only")
        #expect(localSnap.hubSubtitle.contains("Apps paused"))
        #expect(localSnap.item(for: .north, sliceIndex: 2)?.isEnabled == false)
        #expect(localSnap.item(for: .east, sliceIndex: 0)?.isActive == true)
        #expect(localSnap.item(for: .east, sliceIndex: 3)?.title == "Resume Apps")

        let allSnap = CommandWheelSnapshot.build(
            profile: .privateCloud,
            localReady: true,
            connectedAppsCount: 2,
            appsPaused: false,
            balanceSummary: "$3.72"
        )
        #expect(allSnap.item(for: .north, sliceIndex: 2)?.isEnabled == true)
        #expect(allSnap.item(for: .east, sliceIndex: 2)?.isActive == true)
        #expect(allSnap.item(for: .east, sliceIndex: 3)?.title == "Pause Apps")
        #expect(allSnap.hubSubtitle.contains("$3.72"))
    }
}
