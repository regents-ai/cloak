import AppKit
import CloakChat
import CloakControl
import Observation
import SwiftUI

/// SwiftUI AnchorPreferenceKey for intra-hierarchy live spotlight resolution.
struct BoundlessTourAnchorKey: PreferenceKey {
    static var defaultValue: [BoundlessTourAnchor: Anchor<CGRect>] { [:] }

    static func reduce(
        value: inout [BoundlessTourAnchor: Anchor<CGRect>],
        nextValue: () -> [BoundlessTourAnchor: Anchor<CGRect>]
    ) {
        value.merge(nextValue(), uniquingKeysWith: { _, latest in latest })
    }
}

/// Coordinates the interactive Boundless x402 & Tempo MPP spotlight tour across all Main Window spheres.
/// Strictly read-only: never initiates payments, wallet mutations, or security downgrades.
@MainActor
@Observable
final class BoundlessTourController {
    static let shared = BoundlessTourController()

    private(set) var state = BoundlessTourState()
    private(set) var windowFrames: [BoundlessTourAnchor: CGRect] = [:]
    private(set) var pendingScrollAnchor: BoundlessTourAnchor?
    private(set) var scrollNonce: UInt64 = 0
    @ObservationIgnored private var scrollTask: Task<Void, Never>?

    var isActive: Bool { state.isActive }
    var activeTrack: BoundlessTourTrack? { state.activeTrack }
    var currentStop: BoundlessTourStop? { state.currentStop }

    private init() {}

    func start(_ track: BoundlessTourTrack) {
        if let app = AppDelegate.current {
            app.conversations.showingWallet = false
        }
        windowFrames.removeAll()
        state.start(track)
        navigateToCurrentStop()
    }

    func next() {
        if state.advanceOrFinish() {
            cleanupAfterDismiss()
        } else {
            navigateToCurrentStop()
        }
    }

    func back() {
        state.back()
        navigateToCurrentStop()
    }

    func jump(to index: Int) {
        state.jump(to: index)
        navigateToCurrentStop()
    }

    func switchTrack(_ track: BoundlessTourTrack) {
        windowFrames.removeAll()
        state.switchTrack(track)
        navigateToCurrentStop()
    }

    func dismiss() {
        state.dismiss()
        cleanupAfterDismiss()
    }

    func handleSecurityInterrupt() {
        guard state.isActive else { return }
        state.handleSecurityInterrupt()
        cleanupAfterDismiss()
    }

    func updateFrame(_ anchor: BoundlessTourAnchor, rect: CGRect?) {
        guard state.isActive else { return }
        if let rect, rect.width > 4, rect.height > 4 {
            if let prev = windowFrames[anchor], rectsNearlyEqual(prev, rect) { return }
            windowFrames[anchor] = rect
        } else if windowFrames[anchor] != nil {
            windowFrames.removeValue(forKey: anchor)
        }
    }

    private func cleanupAfterDismiss() {
        scrollTask?.cancel()
        scrollTask = nil
        pendingScrollAnchor = nil
        windowFrames.removeAll()
    }

    private func rectsNearlyEqual(_ a: CGRect, _ b: CGRect) -> Bool {
        abs(a.minX - b.minX) < 0.75
            && abs(a.minY - b.minY) < 0.75
            && abs(a.width - b.width) < 0.75
            && abs(a.height - b.height) < 0.75
    }

    private func navigateToCurrentStop() {
        guard let stop = state.currentStop, let app = AppDelegate.current else { return }
        switch stop.destination {
        case .cloudBoundlessBase:
            if !app.boundless.busy, app.boundless.taskSession?.live != true, !app.boundless.rail.isBase {
                app.boundless.select(.base)
            }
            app.showPrivateCloudSettings(.boundless)
        case .cloudBoundlessTempo:
            if !app.boundless.busy, app.boundless.taskSession?.live != true, app.boundless.rail != .tempo {
                app.boundless.select(.tempo)
            }
            app.showPrivateCloudSettings(.boundless)
        case .chat:
            app.mainSelection.openChat()
            app.mainWindow.show()
        case .connectedApps, .connectedAppsFirewall:
            app.showAgents()
        }
        scheduleScroll(to: stop.anchor)
    }

    private func scheduleScroll(to anchor: BoundlessTourAnchor) {
        scrollTask?.cancel()
        pendingScrollAnchor = anchor
        scrollNonce &+= 1
        scrollTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(95))
            guard let self, !Task.isCancelled, self.state.currentStop?.anchor == anchor else { return }
            self.pendingScrollAnchor = anchor
            self.scrollNonce &+= 1
        }
    }
}

/// Reports an element's exact top-left frame in Main Window coordinates across AppKitPaneDeck boundaries.
/// Stays completely idle (zero layout/scroll work) when the tour is inactive.
private struct BoundlessTourFrameProbe: NSViewRepresentable {
    let anchor: BoundlessTourAnchor
    let active: Bool
    let nonce: UInt64

    func makeNSView(context: Context) -> ProbeView {
        let view = ProbeView()
        view.anchor = anchor
        view.active = active
        return view
    }

    func updateNSView(_ view: ProbeView, context: Context) {
        view.anchor = anchor
        view.active = active
        view.scheduleMeasure()
    }

    static func dismantleNSView(_ view: ProbeView, coordinator: ()) {
        view.teardown()
    }

    final class ProbeView: NSView {
        var anchor: BoundlessTourAnchor = .boundlessRailPicker
        var active = false {
            didSet {
                if active { attachScrollObserver() } else { detachScrollObserver() }
            }
        }
        private var scrollObserver: NSObjectProtocol?
        private var frameObserver: NSObjectProtocol?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if active { attachScrollObserver() }
            scheduleMeasure()
        }

        override func viewDidHide() {
            super.viewDidHide()
            let targetAnchor = anchor
            Task { @MainActor in BoundlessTourController.shared.updateFrame(targetAnchor, rect: nil) }
        }

        override func viewDidUnhide() {
            super.viewDidUnhide()
            scheduleMeasure()
        }

        override func layout() {
            super.layout()
            scheduleMeasure()
        }

        func scheduleMeasure() {
            guard active else { return }
            let targetAnchor = anchor
            DispatchQueue.main.async { [weak self] in
                guard let self, self.active else { return }
                self.reportFrame(for: targetAnchor)
            }
        }

        private func attachScrollObserver() {
            guard scrollObserver == nil, let clip = enclosingScrollView?.contentView else { return }
            clip.postsBoundsChangedNotifications = true
            scrollObserver = NotificationCenter.default.addObserver(
                forName: NSView.boundsDidChangeNotification,
                object: clip,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.scheduleMeasure() }
            }
            if frameObserver == nil, let win = window {
                frameObserver = NotificationCenter.default.addObserver(
                    forName: NSWindow.didResizeNotification,
                    object: win,
                    queue: .main
                ) { [weak self] _ in
                    MainActor.assumeIsolated { self?.scheduleMeasure() }
                }
            }
        }

        private func detachScrollObserver() {
            if let scrollObserver {
                NotificationCenter.default.removeObserver(scrollObserver)
                self.scrollObserver = nil
            }
            if let frameObserver {
                NotificationCenter.default.removeObserver(frameObserver)
                self.frameObserver = nil
            }
        }

        func teardown() {
            active = false
            detachScrollObserver()
            let targetAnchor = anchor
            Task { @MainActor in
                BoundlessTourController.shared.updateFrame(targetAnchor, rect: nil)
            }
        }

        @MainActor
        private func reportFrame(for targetAnchor: BoundlessTourAnchor) {
            guard active,
                  let win = window,
                  win === AppDelegate.current?.mainWindow,
                  let content = win.contentView,
                  !isHiddenOrHasHiddenAncestor,
                  bounds.width > 4,
                  bounds.height > 4 else {
                BoundlessTourController.shared.updateFrame(targetAnchor, rect: nil)
                return
            }
            let rectInContent = convert(bounds, to: content)
            let topY = content.isFlipped
                ? rectInContent.minY
                : (content.bounds.height - rectInContent.maxY)
            let swiftUIRect = CGRect(
                x: rectInContent.minX,
                y: topY,
                width: rectInContent.width,
                height: rectInContent.height
            )
            BoundlessTourController.shared.updateFrame(targetAnchor, rect: swiftUIRect)
        }
    }
}

private struct BoundlessTourAnchorModifier: ViewModifier {
    let anchor: BoundlessTourAnchor
    private var tour: BoundlessTourController { .shared }

    func body(content: Content) -> some View {
        content
            .id(anchor.scrollID)
            .anchorPreference(key: BoundlessTourAnchorKey.self, value: .bounds) { [anchor: $0] }
            .background {
                if tour.isActive {
                    BoundlessTourFrameProbe(anchor: anchor, active: tour.isActive, nonce: tour.scrollNonce)
                        .allowsHitTesting(false)
                }
            }
    }
}

extension View {
    func boundlessTourAnchor(_ anchor: BoundlessTourAnchor) -> some View {
        modifier(BoundlessTourAnchorModifier(anchor: anchor))
    }

    func boundlessTourOverlay(settings: AppSettings) -> some View {
        overlay {
            BoundlessTourSpotlightOverlay(settings: settings)
        }
    }
}

/// Interactive hover-or-click `Tour` button opening the Base x402 & Tempo MPP track selector.
struct BoundlessTourButton: View {
    var compact: Bool = false
    var onStartTrack: ((BoundlessTourTrack) -> Void)? = nil

    @State private var isOpen = false
    @State private var pinnedByClick = false
    @State private var hoveringTrigger = false
    @State private var hoveringPopover = false
    @State private var hoveredTrack: BoundlessTourTrack?
    @State private var hoverTask: Task<Void, Never>?
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Button {
            hoverTask?.cancel()
            if isOpen && pinnedByClick {
                isOpen = false
                pinnedByClick = false
            } else {
                isOpen = true
                pinnedByClick = true
            }
        } label: {
            Label("Tour", systemImage: "map")
                .font(compact ? .caption.weight(.medium) : .callout.weight(.medium))
                .lineLimit(1)
        }
        .buttonStyle(.bordered)
        .controlSize(.small)
        .fixedSize()
        .accessibilityLabel("Interactive Boundless Tour")
        .accessibilityHint("Hover or click to choose the Base x402 or Tempo MPP tour")
        .onHover { inside in
            hoveringTrigger = inside
            if inside {
                scheduleOpenOnHover()
            } else {
                scheduleCloseIfUnpinned()
            }
        }
        .popover(
            isPresented: Binding(
                get: { isOpen },
                set: { next in
                    isOpen = next
                    if !next {
                        pinnedByClick = false
                        hoveringPopover = false
                        hoveredTrack = nil
                        hoverTask?.cancel()
                    }
                }
            ),
            arrowEdge: .bottom
        ) {
            selectorCard
                .onHover { inside in
                    hoveringPopover = inside
                    if inside {
                        hoverTask?.cancel()
                    } else {
                        scheduleCloseIfUnpinned()
                    }
                }
        }
        .onDisappear { hoverTask?.cancel() }
    }

    private func scheduleOpenOnHover() {
        hoverTask?.cancel()
        guard !isOpen else { return }
        hoverTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(140))
            guard !Task.isCancelled, hoveringTrigger else { return }
            isOpen = true
        }
    }

    private func scheduleCloseIfUnpinned() {
        hoverTask?.cancel()
        guard !pinnedByClick else { return }
        hoverTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(280))
            guard !Task.isCancelled, !pinnedByClick, !hoveringTrigger, !hoveringPopover else { return }
            isOpen = false
            hoveredTrack = nil
        }
    }

    private var selectorCard: some View {
        let previewTrack = hoveredTrack ?? .baseX402
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                BrandLogoView(asset: .boundless, size: 17)
                VStack(alignment: .leading, spacing: 1) {
                    Text("Boundless Interactive Tour")
                        .font(.subheadline.weight(.semibold))
                    Text("Walk through live UI screens — completely read-only")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
            }

            VStack(spacing: 8) {
                trackRow(.baseX402)
                trackRow(.tempoMPP)
            }

            Divider()

            HStack(spacing: 6) {
                Image(systemName: "point.topleft.down.to.point.bottomright.curvepath")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text("5 stops · \(previewTrack.previewTrail)")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                CloakExternalLink("Guide", url: URL(string: IntegrationCardSpec.boundlessGuide)!)
                    .buttonStyle(.link)
                    .font(.caption2)
                    .fixedSize()
            }
        }
        .padding(14)
        .frame(width: 344)
    }

    private func trackRow(_ track: BoundlessTourTrack) -> some View {
        let isHovered = hoveredTrack == track
        let isBase = track == .baseX402
        let accent = isBase
            ? (colorScheme == .dark
                ? Color(.sRGB, red: 70 / 255, green: 132 / 255, blue: 1)
                : Color(.sRGB, red: 0, green: 0, blue: 1))
            : Color.accentColor
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)

        return Button {
            hoverTask?.cancel()
            isOpen = false
            pinnedByClick = false
            hoveringPopover = false
            hoveredTrack = nil
            if let onStartTrack {
                onStartTrack(track)
            } else {
                BoundlessTourController.shared.start(track)
            }
        } label: {
            HStack(alignment: .top, spacing: 10) {
                Group {
                    if isBase {
                        BrandLogoView(asset: .base, size: 16)
                    } else {
                        BrandLogoView(asset: .tempoWordmark, size: 10, width: 42)
                    }
                }
                .frame(width: 44, height: 26)
                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(track.title)
                            .font(.callout.weight(.semibold))
                            .foregroundStyle(.primary)
                        Text(track.shortBadge)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1.5)
                            .background(Color.primary.opacity(0.06), in: Capsule())
                        Spacer(minLength: 4)
                        Image(systemName: "arrow.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(isHovered ? accent : .secondary)
                            .accessibilityHidden(true)
                    }
                    Text(track.subtitle)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                isHovered ? accent.opacity(colorScheme == .dark ? 0.16 : 0.08) : Color.primary.opacity(0.03),
                in: shape
            )
            .overlay {
                shape.strokeBorder(
                    isHovered ? accent.opacity(0.65) : Color.primary.opacity(0.10),
                    lineWidth: isHovered ? 1.25 : 0.75
                )
            }
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .onHover { inside in
            if inside {
                hoveredTrack = track
            } else if hoveredTrack == track {
                hoveredTrack = nil
            }
        }
    }
}

/// Spotlight scrim, accent highlight ring, and clamped floating callout card hosted on MainWorkspaceView.
private struct BoundlessTourSpotlightOverlay: View {
    let settings: AppSettings
    private var tour: BoundlessTourController { .shared }
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Group {
            if tour.isActive, let stop = tour.currentStop {
                GeometryReader { geo in
                    let bounds = CGRect(origin: .zero, size: geo.size)
                    let liveTarget = resolvedTargetRect(for: stop.anchor, in: bounds)
                    let accent = accentColor(for: stop.track)
                    let cardWidth = min(360.0, max(260.0, geo.size.width - 24.0))
                    let cardPosition = calloutCenter(
                        target: liveTarget,
                        in: geo.size,
                        cardWidth: cardWidth
                    )

                    ZStack(alignment: .topLeading) {
                        SpotlightScrimShape(cutout: liveTarget?.insetBy(dx: -8, dy: -8), cornerRadius: 12)
                            .fill(
                                Color.black.opacity(colorScheme == .dark ? 0.36 : 0.22),
                                style: FillStyle(eoFill: true)
                            )
                            .allowsHitTesting(false)

                        if let rect = liveTarget {
                            let padded = rect.insetBy(dx: -8, dy: -8)
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(accent, lineWidth: 2)
                                .shadow(color: accent.opacity(0.45), radius: 10)
                                .frame(width: padded.width, height: padded.height)
                                .position(x: padded.midX, y: padded.midY)
                                .allowsHitTesting(false)
                        }

                        calloutCard(stop: stop, accent: accent, width: cardWidth)
                            .position(x: cardPosition.x, y: cardPosition.y)
                    }
                    .animation(reduceMotion ? nil : .snappy(duration: 0.22), value: stop.id)
                    .animation(reduceMotion ? nil : .snappy(duration: 0.18), value: liveTarget)
                }
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .cloakEmergencyLockdown)) { _ in
            tour.handleSecurityInterrupt()
        }
        .onChange(of: settings.offlineSessionEnforced) { _, offline in
            if offline { tour.handleSecurityInterrupt() }
        }
        .onChange(of: settings.securityProfile) { _, profile in
            if profile == .localOnly { tour.handleSecurityInterrupt() }
        }
    }

    private func accentColor(for track: BoundlessTourTrack) -> Color {
        if track == .baseX402 {
            return colorScheme == .dark
                ? Color(.sRGB, red: 70 / 255, green: 132 / 255, blue: 1)
                : Color(.sRGB, red: 0, green: 0, blue: 1)
        }
        return Color.accentColor
    }

    private func resolvedTargetRect(for anchor: BoundlessTourAnchor, in bounds: CGRect) -> CGRect? {
        guard let raw = tour.windowFrames[anchor] else { return nil }
        let clipped = raw.intersection(bounds.insetBy(dx: 4, dy: 4))
        guard !clipped.isNull, clipped.width > 12, clipped.height > 12 else { return nil }
        return clipped
    }

    private func calloutCenter(target: CGRect?, in size: CGSize, cardWidth: CGFloat) -> CGPoint {
        let estHeight: CGFloat = 216
        let margin: CGFloat = 14
        let minX = margin + cardWidth / 2
        let maxX = max(minX, size.width - margin - cardWidth / 2)
        let minY = margin + estHeight / 2
        let maxY = max(minY, size.height - margin - estHeight / 2)

        guard let target else {
            return CGPoint(x: size.width / 2, y: min(max(size.height * 0.56, minY), maxY))
        }
        let clampedX = min(max(target.midX, minX), maxX)
        let belowY = target.maxY + 20 + estHeight / 2
        let aboveY = target.minY - 20 - estHeight / 2
        let chosenY: CGFloat
        if belowY + estHeight / 2 <= size.height - margin {
            chosenY = belowY
        } else if aboveY - estHeight / 2 >= margin {
            chosenY = aboveY
        } else {
            chosenY = min(max(size.height - margin - estHeight / 2, minY), maxY)
        }
        return CGPoint(x: clampedX, y: min(max(chosenY, minY), maxY))
    }

    private func calloutCard(stop: BoundlessTourStop, accent: Color, width: CGFloat) -> some View {
        let cloudPaused = !settings.effectiveSecurityProfile.allowsAnyCloud || settings.offlineSessionEnforced
        let counterpart = stop.track.counterpart
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                if stop.track == .baseX402 {
                    BrandLogoView(asset: .base, size: 14)
                } else {
                    BrandLogoView(asset: .tempoWordmark, size: 10, width: 42)
                }
                Text(stop.track.title)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(accent)
                Spacer(minLength: 4)
                Text("Step \(tour.state.stepNumber) of \(tour.state.stepCount)")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
                Button {
                    tour.dismiss()
                } label: {
                    Image(systemName: "xmark")
                        .font(.caption2.weight(.bold))
                        .frame(width: 20, height: 20)
                }
                .buttonStyle(.borderless)
                .help("Close tour (Esc)")
                .accessibilityLabel("Close tour")
            }

            HStack(spacing: 5) {
                ForEach(0..<tour.state.stepCount, id: \.self) { idx in
                    Button {
                        tour.jump(to: idx)
                    } label: {
                        Capsule()
                            .fill(idx == tour.state.stepIndex ? accent : Color.primary.opacity(0.16))
                            .frame(width: idx == tour.state.stepIndex ? 18 : 7, height: 5)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Step \(idx + 1)")
                }
                Spacer(minLength: 0)
            }

            Text(stop.title)
                .font(.headline)
                .fixedSize(horizontal: false, vertical: true)

            Text(stop.summary)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            if cloudPaused {
                Label(
                    "Cloud panels are paused under your current security posture.",
                    systemImage: "lock.shield"
                )
                .font(.caption)
                .foregroundStyle(.orange)
                .fixedSize(horizontal: false, vertical: true)
            }

            Divider()

            HStack(spacing: 8) {
                if tour.state.canGoBack {
                    Button("Back") { tour.back() }
                        .controlSize(.small)
                        .fixedSize()
                }
                Button("Switch to \(counterpart.title)") {
                    tour.switchTrack(counterpart)
                }
                .buttonStyle(.link)
                .font(.caption)
                .lineLimit(1)
                .fixedSize()
                Spacer(minLength: 4)
                Button(tour.state.isLastStep ? "Done" : "Next") {
                    tour.next()
                }
                .buttonStyle(.cloakProminent)
                .controlSize(.small)
                .fixedSize()
            }
        }
        .padding(14)
        .frame(width: width)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(accent.opacity(0.35), lineWidth: 1)
        }
        .shadow(color: .black.opacity(colorScheme == .dark ? 0.45 : 0.2), radius: 18, y: 8)
    }
}

private struct SpotlightScrimShape: Shape {
    let cutout: CGRect?
    let cornerRadius: CGFloat

    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.addRect(rect)
        if let cutout {
            path.addRoundedRect(in: cutout, cornerSize: CGSize(width: cornerRadius, height: cornerRadius))
        }
        return path
    }
}
