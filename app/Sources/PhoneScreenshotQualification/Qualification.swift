import CloakChat
import CryptoKit
import Foundation

// Synthetic end-to-end fixture. The normal desktop command channel approves the
// simulated phone and changes the grant. Only the supplied fixture directory exists
// in this host's Library. Pairing keys never appear in command lines or output.
@main struct PhoneScreenshotQualification {
    struct Status: Decodable {
        let name: String?
        let pending: String?
        let requestID: String?
    }

    @MainActor static func main() async throws {
        let arguments = CommandLine.arguments
        guard arguments.count == 5 else { throw CocoaError(.fileReadInvalidFileName) }
        let fixture = URL(filePath: arguments[1], directoryHint: .isDirectory)
        let pack = URL(filePath: arguments[2], directoryHint: .isDirectory)
        let work = URL(filePath: arguments[3], directoryHint: .isDirectory)
        let helper = URL(filePath: arguments[4])
        let key = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
        let store = work.appending(path: "handoff.sealed")
        let host = PhoneScreenshotHost(helper: helper, store: store, key: key, pack: pack) {
            guard !FileManager.default.fileExists(atPath: work.appending(path: "disable-library").path),
                  let folder = PhoneScreenshotFolder(path: fixture.path, scope: "synthetic") else { return [] }
            return [folder]
        }
        var lastPair: String?
        var lastShared = false
        func writeInvitation() async throws {
            let response = try await host.command(["command": "invite", "server": "https://screenshot-proof.ts.net:8443"])
            let invitation = try JSONDecoder().decode([String: String].self, from: response)
            guard let url = invitation["url"] else { throw CocoaError(.fileReadCorruptFile) }
            try Data(url.utf8).write(to: work.appending(path: "invitation.txt"), options: .atomic)
        }
        try await writeInvitation()
        while true {
            let data = try await host.command(["command": "status"])
            let status = try JSONDecoder().decode(Status.self, from: data)
            if let id = status.requestID, status.pending != nil {
                _ = try await host.command(["command": "approve", "id": id])
                lastPair = id
                lastShared = false
            } else if let id = status.requestID, status.name != nil, id == lastPair {
                if FileManager.default.fileExists(atPath: work.appending(path: "revoke").path) {
                    _ = try await host.command(["command": "revoke"])
                    try FileManager.default.removeItem(at: work.appending(path: "revoke"))
                    lastPair = nil
                    lastShared = false
                    try await writeInvitation()
                } else {
                    let share = FileManager.default.fileExists(atPath: work.appending(path: "share").path)
                    if share != lastShared, let folder = PhoneScreenshotFolder(path: fixture.path, scope: "synthetic") {
                        try await host.share(folder: folder.id, with: id, enabled: share)
                        lastShared = share
                    }
                }
            }
            try await Task.sleep(for: .milliseconds(150))
        }
    }
}
