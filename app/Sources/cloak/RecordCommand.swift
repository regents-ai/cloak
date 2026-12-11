import ArgumentParser
import CloakControl
import CloakFFI
import Foundation

/// `cloak record`: checks a signed record of a Sealed VM job offline, or shows this Mac's record key.
/// The words, fields and exit codes are the shared `cloak` command's, read through the same core code.
struct RecordCommand: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "record",
        abstract: "Check a signed record of a Sealed VM job, or show this computer's record key.",
        subcommands: [VerifyRecord.self, RecordKey.self])
}

struct VerifyRecord: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "verify", abstract: "Say how strong a job record is: Altered, Signed, Pinned or Unreadable.")
    @Argument(help: "The job record file.") var file: String
    @Option(name: .long, help: "Cloak's built manifest.json; a record is Pinned only when every piece it ran on matches its pins. Defaults to the one in the Cloak.app that holds this cloak.")
    var manifest: String?
    @OptionGroup var output: Output

    struct Params: Encodable { let path: String; let manifestPath: String? }
    struct Check: Decodable { let strength: String; let keyId: String?; let sentence: String }

    func run() throws {
        let check: Check
        do { check = try CloakFFI.invoke("job_record.check", params: Params(path: file, manifestPath: manifest ?? bundledManifest())) }
        catch { fputs("\(error.localizedDescription)\n", stderr); throw ExitCode(2) }
        if output.json {
            print(try Rendering.prettyJSON(["path": file, "strength": check.strength, "keyId": check.keyId, "sentence": check.sentence] as [String: String?]))
        } else {
            print(check.strength)
            if let keyId = check.keyId { print("Key  \(keyId)") }
            print(check.sentence)
        }
        if !["Signed", "Pinned"].contains(check.strength) { throw ExitCode(2) }
    }

    /// The `manifest.json` in the Cloak.app that holds this `cloak`, when it is in one. Homebrew puts
    /// `cloak` on the PATH as a link into the app, so the link is followed first.
    private func bundledManifest() -> String? {
        guard let executable = Bundle.main.executableURL?.resolvingSymlinksInPath() else { return nil }
        let contents = executable.deletingLastPathComponent().deletingLastPathComponent()
        guard contents.lastPathComponent == "Contents", contents.deletingLastPathComponent().pathExtension == "app" else { return nil }
        let url = contents.appending(path: "Resources/manifest.json")
        return FileManager.default.isReadableFile(atPath: url.path) ? url.path : nil
    }
}

struct RecordKey: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "key", abstract: "Show this computer's record key, to compare with the key a record names.")
    @Option(name: .long, help: "Custom Cloak support data dir.") var dataDir: String?
    @OptionGroup var output: Output

    struct Params: Encodable { let dataDir: String }
    struct Key: Decodable { let keyId: String? }

    func run() throws {
        let key: Key
        do { key = try CloakFFI.invoke("job_record.key_id", params: Params(dataDir: dataDir ?? Places.support.path)) }
        catch { fputs("Couldn't read this computer's record key: \(error.localizedDescription)\n", stderr); throw ExitCode.failure }
        if output.json {
            print(try Rendering.prettyJSON(["keyId": key.keyId] as [String: String?]))
        } else {
            print(key.keyId ?? "No record key yet. Cloak makes one when it seals its first job record.")
        }
    }
}
