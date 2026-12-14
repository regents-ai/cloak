import AppKit
import SwiftUI
import WebKit

/// The release's own documentation, read entirely from the signed app bundle.
struct UserGuideView: View {
    @State private var externalURL: URL?
    @State private var failed = false
    @State private var attempt = 0

    static func window() -> NSWindow {
        let window = ClosingWindow(contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.title = "Cloak User Guide"
        let content = NSHostingController(rootView: UserGuideView())
        content.sizingOptions = []
        window.contentViewController = content
        window.enforceMinimumContentSize(NSSize(width: 560, height: 420))
        window.setContentSize(NSSize(width: 1040, height: 760))
        window.setFrameAutosaveName("sh.regents.cloak.window.user-guide")
        return window
    }

    var body: some View {
        Group {
            if let index = Bundle.main.url(forResource: "index", withExtension: "html", subdirectory: "UserGuide") {
                if failed {
                    ContentUnavailableView {
                        Label("The guide couldn’t open", systemImage: "book.closed")
                    } description: {
                        Text("Try again, or reinstall Cloak to restore its included documentation.")
                    } actions: {
                        Button("Try Again") { failed = false; attempt += 1 }
                    }
                } else {
                    UserGuideWebView(index: index, onExternalURL: { externalURL = $0 }, onFailure: { failed = true })
                        .id(attempt)
                }
            } else {
                ContentUnavailableView("The guide is missing", systemImage: "book.closed", description: Text("Reinstall Cloak to restore its included documentation."))
            }
        }
        .textSelection(.enabled)
        .cloakExternalBrowserSheet($externalURL)
    }
}

private struct UserGuideWebView: NSViewRepresentable {
    let index: URL
    let onExternalURL: @MainActor (URL) -> Void
    let onFailure: @MainActor () -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(directory: index.deletingLastPathComponent(), onExternalURL: onExternalURL, onFailure: onFailure)
    }

    func makeNSView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
        // No script message handlers: the bundled guide has no access to native Cloak APIs.
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.navigationDelegate = context.coordinator
        view.allowsBackForwardNavigationGestures = true
        view.loadFileURL(index, allowingReadAccessTo: index.deletingLastPathComponent())
        return view
    }

    func updateNSView(_ view: WKWebView, context: Context) {
        context.coordinator.onExternalURL = onExternalURL
        context.coordinator.onFailure = onFailure
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate {
        let directory: URL
        var onExternalURL: @MainActor (URL) -> Void
        var onFailure: @MainActor () -> Void

        init(directory: URL, onExternalURL: @escaping @MainActor (URL) -> Void, onFailure: @escaping @MainActor () -> Void) {
            self.directory = directory.standardizedFileURL.resolvingSymlinksInPath()
            self.onExternalURL = onExternalURL
            self.onFailure = onFailure
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
            guard let target = navigationAction.request.url else { decisionHandler(.cancel); return }
            if target.isFileURL, target.host == nil || target.host == "" {
                let path = target.standardizedFileURL.resolvingSymlinksInPath().path
                if path.hasPrefix(directory.path + "/") { decisionHandler(.allow); return }
            }
            if navigationAction.navigationType == .linkActivated,
               ["https", "http"].contains(target.scheme?.lowercased() ?? ""),
               target.host != nil, target.user == nil, target.password == nil {
                onExternalURL(target)
            }
            decisionHandler(.cancel)
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { reportFailure(error) }
        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { reportFailure(error) }
        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { onFailure() }

        private func reportFailure(_ error: Error) {
            let failure = error as NSError
            guard !(failure.domain == NSURLErrorDomain && failure.code == NSURLErrorCancelled) else { return }
            // WebKitErrorFrameLoadInterruptedByPolicyChange: a link intentionally stayed out of this reader.
            guard !(failure.domain == "WebKitErrorDomain" && failure.code == 102) else { return }
            onFailure()
        }
    }
}
