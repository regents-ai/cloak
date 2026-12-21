import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import os

/// Process-lifetime launch singletons: manifest, bundle layout, shared payer queue, and supervisor.
@MainActor
enum Launch {
    static let manifest: Manifest = {
        do {
            try Places.makeOwnerOnly(Places.control)
            guard try Instance.claim() else { exit(0) }
            return try Manifest.bundled()
        } catch {
            Logger(subsystem: "sh.regents.cloak.app", category: "app").error("cannot open: \(String(describing: error), privacy: .public)")
            stop("Cloak is damaged.", "Reinstall Cloak.")
        }
    }()

    static let layout = Layout(bundle: Bundle.main.resourceURL!, support: Places.support)
    static let payQueue = PayQueue { [supervisor] ask, payload in try await supervisor.pay(ask, payload) }

    static let supervisor: Supervisor = {
        do {
            return try Supervisor(manifest: manifest, layout: layout, cover: { AppSettings.standard.cover }) { AppSettings.freeMemory(in: .standard).after }
        } catch {
            Logger(subsystem: "sh.regents.cloak.app", category: "app").error("cannot clear the boot files: \(String(describing: error), privacy: .public)")
            stop("Cloak can't open.", "Quit Cloak, then open it again.")
        }
    }()
    static let networkMonitor = NetworkTrafficMonitor()

    static var isHeadlessInvocation: Bool {
        CommandLine.arguments.contains { $0 == "--break-ui-snapshot" || $0 == "--perf-bench" }
            || ProcessInfo.processInfo.environment["CLOAK_HEADLESS"] == "1"
    }

    static func stop(_ message: String, _ remedy: String) -> Never {
        if isHeadlessInvocation {
            try? FileHandle.standardError.write(contentsOf: Data("\(message) \(remedy)\n".utf8))
            exit(1)
        }
        let alert = NSAlert()
        alert.alertStyle = .critical; alert.messageText = message; alert.informativeText = remedy
        NSApp.activate(); alert.runModal(); exit(1)
    }
}
