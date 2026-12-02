import CloakControl
import Foundation

struct WebsitePreview: Decodable, Sendable {
    struct Page: Decodable, Sendable {
        let url: String
        let title: String
        let text: String
    }
    let pages: [Page]
    let warnings: [String]
}

struct SavedWebsite: Codable, Identifiable, Sendable {
    struct Page: Codable, Sendable {
        let url: String
        let title: String
    }
    let id: UUID
    let title: String
    let saved: Date
    let pages: [Page]
}

/// Each new import moves into place as a complete directory. The only files
/// approved for Local Access are its Markdown pages, never its metadata.
struct WebsiteLibrary: Sendable {
    let root: URL

    init(projectID: UUID?, support: URL = Places.support) {
        root = support.appending(path: "Websites", directoryHint: .isDirectory)
            .appending(path: projectID?.uuidString ?? "Personal", directoryHint: .isDirectory)
    }

    func folder(_ site: SavedWebsite) -> URL {
        root.appending(path: site.id.uuidString, directoryHint: .isDirectory).appending(path: "Pages", directoryHint: .isDirectory)
    }

    func list() throws -> ([SavedWebsite], Int) {
        let directories: [URL]
        do {
            directories = try FileManager.default.contentsOfDirectory(at: root, includingPropertiesForKeys: nil, options: .skipsHiddenFiles)
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
            return ([], 0)
        }
        var sites: [SavedWebsite] = []
        var unreadable = 0
        for directory in directories where UUID(uuidString: directory.lastPathComponent) != nil {
            if let data = try? Data(contentsOf: directory.appending(path: "website.json")),
               let site = try? JSONDecoder().decode(SavedWebsite.self, from: data),
               site.id.uuidString == directory.lastPathComponent, !site.pages.isEmpty {
                sites.append(site)
            } else {
                unreadable += 1
            }
        }
        return (sites.sorted { $0.saved > $1.saved }, unreadable)
    }

    func save(_ preview: WebsitePreview) throws -> SavedWebsite {
        guard let first = preview.pages.first else { throw WebsiteImportError.noPages }
        let site = SavedWebsite(id: UUID(), title: first.title.isEmpty ? first.url : first.title, saved: .now,
                                pages: preview.pages.map { .init(url: $0.url, title: $0.title.isEmpty ? $0.url : $0.title) })
        try Places.makeOwnerOnly(root)
        let staging = root.appending(path: ".\(site.id.uuidString)", directoryHint: .isDirectory)
        let pages = staging.appending(path: "Pages", directoryHint: .isDirectory)
        try Places.makeOwnerOnly(staging)
        defer { if FileManager.default.fileExists(atPath: staging.path) { try? FileManager.default.removeItem(at: staging) } }
        try Places.makeOwnerOnly(pages)
        for (index, page) in preview.pages.enumerated() {
            try Places.writeOwnerOnlyAtomically(Data(page.text.utf8), to: pages.appending(path: "\(index + 1).md"))
        }
        try Places.writeOwnerOnlyAtomically(JSONEncoder().encode(site), to: staging.appending(path: "website.json"))
        try FileManager.default.moveItem(at: staging, to: root.appending(path: site.id.uuidString))
        return site
    }

    func read(_ site: SavedWebsite, page index: Int) throws -> String {
        try String(contentsOf: folder(site).appending(path: "\(index + 1).md"), encoding: .utf8)
    }

    func delete(_ site: SavedWebsite) throws {
        try FileManager.default.removeItem(at: root.appending(path: site.id.uuidString))
    }
}

enum WebsiteImportError: LocalizedError {
    case noPages
    case missingHelper
    case failed(String)
    var errorDescription: String? {
        switch self {
        case .noPages: "This website returned no readable pages."
        case .missingHelper: "This copy of Cloak is missing its website tools. Reinstall the app to import a website."
        case .failed(let text): text
        }
    }
}

@MainActor
@Observable
final class WebsiteImportSession {
    enum Phase { case entry, importing, opening, browsing, capturing, preview, saving }

    var phase = Phase.entry
    var preview: WebsitePreview?
    var error: String?
    private var process: Process?
    private var input: FileHandle?

    func start(url: URL, scope: String, interactive: Bool) {
        cancel()
        error = nil
        let child = Process()
        let stdin = Pipe(), stdout = Pipe(), stderr = Pipe()
        do {
            guard let helper = Bundle.main.resourceURL?.appending(path: "web-tools/cloak-web"),
                  FileManager.default.isExecutableFile(atPath: helper.path) else { throw WebsiteImportError.missingHelper }
            child.executableURL = helper
            child.arguments = interactive ? ["browse", "--url", url.absoluteString] : ["import", "--url", url.absoluteString, "--scope", scope]
            child.standardInput = stdin
            child.standardOutput = stdout
            child.standardError = stderr
            try child.run()
        } catch {
            self.error = error.localizedDescription
            return
        }
        process = child
        input = stdin.fileHandleForWriting
        phase = interactive ? .opening : .importing
        // Both pipes must be drained concurrently, including while the browser
        // stays open waiting for the user's capture command.
        let payload = Task.detached(priority: .utility) {
            try stdout.fileHandleForReading.readToEnd() ?? Data()
        }
        Task {
            var message = ""
            do {
                for try await line in stderr.fileHandleForReading.bytes.lines {
                    if line == "READY" {
                        if process === child, phase == .opening { phase = .browsing }
                    } else if !line.isEmpty {
                        message = line
                    }
                }
                let data = try await payload.value
                await Task.detached(priority: .utility) { child.waitUntilExit() }.value
                guard process === child else { return }
                guard child.terminationStatus == 0 else {
                    throw WebsiteImportError.failed(message.isEmpty ? "Cloak couldn’t read this website. Check the address and try again." : message)
                }
                let result = try await Task.detached(priority: .utility) { try JSONDecoder().decode(WebsitePreview.self, from: data) }.value
                guard process === child else { return }
                guard !result.pages.isEmpty else { throw WebsiteImportError.noPages }
                preview = result
                phase = .preview
            } catch {
                guard process === child else { return }
                self.error = error.localizedDescription
                phase = .entry
            }
            if process === child {
                try? input?.close()
                input = nil
                process = nil
            }
        }
    }

    func capture() {
        guard phase == .browsing, let input else { return }
        do {
            try input.write(contentsOf: Data("save\n".utf8))
            phase = .capturing
        } catch {
            cancel()
            self.error = "The browser session ended. Open the page again to capture it."
        }
    }

    func cancel() {
        // EOF tells the helper to close its own browser and temporary profile.
        try? input?.close()
        input = nil
        process = nil
        preview = nil
        phase = .entry
    }
}
