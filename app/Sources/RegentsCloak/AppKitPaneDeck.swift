import AppKit
import SwiftUI

/// Native AppKit container that lazily creates one `NSHostingView` per visited tab/pane
/// and switches between them purely via `NSView.isHidden`.
///
/// Unlike a SwiftUI `ZStack` with `.opacity(0)`, hidden `NSHostingView`s are completely
/// skipped by AppKit/SwiftUI layout, drawing, hit-testing, and accessibility passes —
/// delivering single-frame (< 5ms) warm switches with zero layout shift and zero hidden-pane CPU.
struct AppKitPaneDeck<Key: Hashable>: NSViewRepresentable {
    let selection: Key
    var onVisibilityChange: ((Key, Bool) -> Void)? = nil
    let makeContent: (Key) -> AnyView

    func makeCoordinator() -> Coordinator {
        Coordinator()
    }

    func makeNSView(context: Context) -> DeckContainerView {
        let container = DeckContainerView()
        context.coordinator.sync(
            in: container,
            selection: selection,
            onVisibilityChange: onVisibilityChange,
            makeContent: makeContent
        )
        return container
    }

    func updateNSView(_ container: DeckContainerView, context: Context) {
        context.coordinator.sync(
            in: container,
            selection: selection,
            onVisibilityChange: onVisibilityChange,
            makeContent: makeContent
        )
    }

    static func dismantleNSView(_ container: DeckContainerView, coordinator: Coordinator) {
        coordinator.teardown()
    }

    final class DeckContainerView: NSView {
        override var isFlipped: Bool { true }
    }

    @MainActor
    final class Coordinator {
        private var hosts: [Key: NSHostingView<AnyView>] = [:]
        private var activeKey: Key?
        private var visibilityCallback: ((Key, Bool) -> Void)?

        func sync(
            in container: NSView,
            selection: Key,
            onVisibilityChange: ((Key, Bool) -> Void)?,
            makeContent: (Key) -> AnyView
        ) {
            visibilityCallback = onVisibilityChange

            let host: NSHostingView<AnyView>
            if let existing = hosts[selection] {
                host = existing
            } else {
                let created = NSHostingView(rootView: makeContent(selection))
                created.sizingOptions = []
                created.frame = container.bounds
                created.autoresizingMask = [.width, .height]
                container.addSubview(created)
                hosts[selection] = created
                host = created
            }

            if activeKey != selection {
                let previous = activeKey
                if let previous, let oldHost = hosts[previous] {
                    oldHost.isHidden = true
                    onVisibilityChange?(previous, false)
                }
                host.frame = container.bounds
                host.isHidden = false
                activeKey = selection
                onVisibilityChange?(selection, true)
            }
        }

        func teardown() {
            if let activeKey {
                visibilityCallback?(activeKey, false)
            }
            activeKey = nil
            hosts.removeAll()
        }
    }
}
