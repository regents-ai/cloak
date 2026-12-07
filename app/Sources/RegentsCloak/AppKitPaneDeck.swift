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
        container.clipsToBounds = true
        context.coordinator.sync(in: container, selection: selection, onVisibilityChange: onVisibilityChange, makeContent: makeContent)
        return container
    }

    func updateNSView(_ container: DeckContainerView, context: Context) {
        context.coordinator.sync(in: container, selection: selection, onVisibilityChange: onVisibilityChange, makeContent: makeContent)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: DeckContainerView, context: Context) -> CGSize? {
        proposal.replacingUnspecifiedDimensions(by: CGSize(width: 640, height: 480))
    }

    static func dismantleNSView(_ container: DeckContainerView, coordinator: Coordinator) { coordinator.teardown() }

    final class DeckContainerView: NSView {
        override var isFlipped: Bool { true }
    }

    @MainActor
    final class Coordinator {
        private var hosts: [Key: NSHostingView<AnyView>] = [:]
        private var activeKey: Key?
        private var visibilityCallback: ((Key, Bool) -> Void)?

        func sync(in container: NSView, selection: Key, onVisibilityChange: ((Key, Bool) -> Void)?, makeContent: (Key) -> AnyView) {
            visibilityCallback = onVisibilityChange
            let host = hosts[selection] ?? {
                let wrapped = AnyView(
                    makeContent(selection)
                        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
                )
                let created = NSHostingView(rootView: wrapped)
                created.sizingOptions = []
                created.translatesAutoresizingMaskIntoConstraints = false
                container.addSubview(created)
                NSLayoutConstraint.activate([
                    created.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                    created.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                    created.topAnchor.constraint(equalTo: container.topAnchor),
                    created.bottomAnchor.constraint(equalTo: container.bottomAnchor),
                ])
                hosts[selection] = created; return created
            }()
            if activeKey != selection {
                if let previous = activeKey, let oldHost = hosts[previous] {
                    oldHost.isHidden = true; onVisibilityChange?(previous, false)
                }
                host.isHidden = false
                container.needsLayout = true
                activeKey = selection; onVisibilityChange?(selection, true)
            }
        }

        func teardown() {
            if let activeKey { visibilityCallback?(activeKey, false) }
            activeKey = nil; hosts.removeAll()
        }
    }
}
