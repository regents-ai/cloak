import AppKit
import CloakControl
import Foundation
import os

/// Prompts users running `Cloak.app` from a mounted DMG, App Translocation,
/// `~/Downloads`, or `~/Desktop` to move it into Applications and relaunch.
@MainActor
enum MoveToApplications {
    private static let logger = Logger(subsystem: "sh.regents.cloak.app", category: "install")
    private static let suppressKey = "suppressMoveToApplications"

    @discardableResult
    static func promptIfNeeded() -> Bool {
        guard !Places.isDev, !UserDefaults.standard.bool(forKey: suppressKey) else { return false }
        let bundleURL = Bundle.main.bundleURL.standardizedFileURL
        guard shouldPrompt(for: bundleURL) else { return false }

        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = "Move Cloak to your Applications folder?"
        alert.informativeText = "Running Cloak from Applications keeps automatic updates working and prevents Cloak from disappearing after you eject the disk image or restart."
        alert.addButton(withTitle: "Move to Applications")
        alert.addButton(withTitle: "Not Now")
        alert.showsSuppressionButton = true
        alert.suppressionButton?.title = "Don't ask again"

        let response = alert.runModal()
        if alert.suppressionButton?.state == .on { UserDefaults.standard.set(true, forKey: suppressKey) }
        guard response == .alertFirstButtonReturn else { NSApp.setActivationPolicy(.accessory); return false }

        do {
            let destination = try installCopy(from: bundleURL)
            relaunchAndQuit(at: destination, previous: bundleURL)
            return true
        } catch {
            logger.error("move to Applications failed: \(String(describing: error), privacy: .public)")
            let failed = NSAlert()
            failed.alertStyle = .warning
            failed.messageText = "Couldn't move Cloak automatically"
            failed.informativeText = "Drag Cloak.app into your Applications folder in Finder, then open it from there."
            failed.runModal()
            NSApp.setActivationPolicy(.accessory)
            return false
        }
    }

    static func shouldPrompt(for bundleURL: URL) -> Bool {
        let path = bundleURL.path
        guard bundleURL.pathExtension == "app" else { return false }
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        if path.hasPrefix("/Applications/") || path.hasPrefix(home + "/Applications/") { return false }
        if ["/app/build/", "/.build/", "/DerivedData/", "/Build/Products/", "/repos/"].contains(where: path.contains) { return false }
        return path.hasPrefix("/Volumes/") || path.contains("/AppTranslocation/")
            || path.hasPrefix(home + "/Downloads/") || path.hasPrefix(home + "/Desktop/")
    }

    private static func installCopy(from source: URL) throws -> URL {
        let fm = FileManager.default
        let systemApps = URL(filePath: "/Applications", directoryHint: .isDirectory)
        let targetDir: URL
        if fm.isWritableFile(atPath: systemApps.path) {
            targetDir = systemApps
        } else {
            let userApps = fm.homeDirectoryForCurrentUser.appending(path: "Applications", directoryHint: .isDirectory)
            try fm.createDirectory(at: userApps, withIntermediateDirectories: true)
            targetDir = userApps
        }
        let appName = source.lastPathComponent
        let destination = targetDir.appending(path: appName)
        let staging = targetDir.appending(path: ".\(appName).\(UUID().uuidString).staging")
        defer { try? fm.removeItem(at: staging) }

        let copy = Process()
        copy.executableURL = URL(filePath: "/usr/bin/ditto")
        copy.arguments = [source.path, staging.path]
        try copy.run(); copy.waitUntilExit()
        guard copy.terminationStatus == 0 else { throw NSError(domain: "sh.regents.cloak.move", code: Int(copy.terminationStatus)) }

        let xattr = Process()
        xattr.executableURL = URL(filePath: "/usr/bin/xattr")
        xattr.arguments = ["-dr", "com.apple.quarantine", staging.path]
        if (try? xattr.run()) != nil { xattr.waitUntilExit() }

        if fm.fileExists(atPath: destination.path) { _ = try fm.replaceItemAt(destination, withItemAt: staging) }
        else { try fm.moveItem(at: staging, to: destination) }
        return destination
    }

    private static func relaunchAndQuit(at destination: URL, previous: URL) {
        let pid = ProcessInfo.processInfo.processIdentifier
        let parentDir = previous.deletingLastPathComponent()
        let mountedVolume = (previous.path.hasPrefix("/Volumes/")
            && (parentDir.lastPathComponent == "Cloak" || parentDir.lastPathComponent.hasPrefix("Regents Cloak")))
            ? parentDir.path : nil
        let script = mountedVolume != nil
            ? "while kill -0 \(pid) 2>/dev/null; do sleep 0.1; done\nopen -a \"$1\"\nhdiutil detach \"$2\" -quiet 2>/dev/null || true"
            : "while kill -0 \(pid) 2>/dev/null; do sleep 0.1; done\nopen -a \"$1\""
        let helper = Process()
        helper.executableURL = URL(filePath: "/bin/sh")
        helper.arguments = ["-c", script, "cloak-relaunch", destination.path] + (mountedVolume.map { [$0] } ?? [])
        try? helper.run()
        NSApp.terminate(nil)
    }
}
