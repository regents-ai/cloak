import AppKit
import SwiftUI

/// Native AppKit container that lazily creates one `NSHostingView` per visited pane
/// and switches via `NSView.isHidden` for instant (< 5ms) warm switches with zero hidden-pane CPU.
struct AppKitPaneDeck<Key: Hashable>: NSViewRepresentable {
    let selection: Key
    var onVisibilityChange: ((Key, Bool) -> Void)? = nil
    let makeContent: (Key) -> AnyView

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> DeckContainerView {
        let container = DeckContainerView()
        context.coordinator.sync(in: container, selection: selection, onVisibilityChange: onVisibilityChange, makeContent: makeContent)
        return container
    }

    func updateNSView(_ container: DeckContainerView, context: Context) {
        context.coordinator.sync(in: container, selection: selection, onVisibilityChange: onVisibilityChange, makeContent: makeContent)
    }

    static func dismantleNSView(_ container: DeckContainerView, coordinator: Coordinator) { coordinator.teardown() }

    final class DeckContainerView: NSView { override var isFlipped: Bool { true } }

    @MainActor
    final class Coordinator {
        private var hosts: [Key: NSHostingView<AnyView>] = [:]
        private var activeKey: Key?
        private var visibilityCallback: ((Key, Bool) -> Void)?

        func sync(in container: NSView, selection: Key, onVisibilityChange: ((Key, Bool) -> Void)?, makeContent: (Key) -> AnyView) {
            visibilityCallback = onVisibilityChange
            let host = hosts[selection] ?? {
                let created = NSHostingView(rootView: makeContent(selection))
                created.sizingOptions = []; created.frame = container.bounds; created.autoresizingMask = [.width, .height]
                container.addSubview(created); hosts[selection] = created; return created
            }()
            if activeKey != selection {
                if let previous = activeKey, let oldHost = hosts[previous] {
                    oldHost.isHidden = true; onVisibilityChange?(previous, false)
                }
                host.frame = container.bounds; host.isHidden = false
                activeKey = selection; onVisibilityChange?(selection, true)
            }
        }

        func teardown() {
            if let activeKey { visibilityCallback?(activeKey, false) }
            activeKey = nil; hosts.removeAll()
        }
    }
}
