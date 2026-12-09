import Foundation

public struct WorkspaceStop: LocalizedError, Sendable {
    public let detail: String
    public init(_ detail: String) { self.detail = detail }
    public var errorDescription: String? { detail }
}

/// Nanocode is an optional dev helper. The host owns the selected worker and source handles.
@MainActor
public final class LocalWorkspaceAgent {
    private let process = Process()
    private var broker: WorkspaceAgentBroker?
    private var revoked = false

    public init() {}
    public func cancel() {
        revoked = true
        broker?.stop()
        if process.isRunning {
            let pid = process.processIdentifier
            process.terminate()
            if pid > 0 {
                DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 2) {
                    if kill(pid, 0) == 0 { _ = kill(pid, SIGKILL) }
                }
            }
        }
    }

    public static func confinement(port: UInt16) -> String {
        """
        (version 1)
        (deny default)
        (import "dyld-support.sb")
        (allow syscall* mach-bootstrap)
        (allow process-exec (literal (param "HELPER")))
        (allow signal (target self))
        (allow sysctl-read)
        (allow file-read-metadata file-test-existence
            (path-ancestors (param "HELPER")) (path-ancestors (param "SCRATCH"))
            (path-ancestors "/usr/share") (path-ancestors "/System/Library")
            (literal "/var") (literal "/tmp") (literal "/dev") (literal "/etc"))
        (allow file-read* file-map-executable (subpath "/System/Library") (subpath "/usr/lib") (subpath "/usr/share")
            (subpath "/Library/Apple/System") (subpath "/private/var/db/dyld")
            (literal "/dev/random") (literal "/dev/urandom") (literal "/dev/null")
            (literal (param "PARENT")) (literal (param "HELPER")) (subpath (param "RESOURCES")) (subpath (param "SCRATCH")))
        (allow file-write* file-lock (subpath (param "SCRATCH")) (literal "/dev/null"))
        (allow mach-lookup (global-name "com.apple.system.logger") (global-name "com.apple.system.notification_center"))
        (allow network-outbound (remote ip "localhost:\(port)"))
        """
    }

    private static func physicalPath(_ url: URL) throws -> String {
        guard let pointer = realpath(url.path, nil) else { throw CocoaError(.fileNoSuchFile) }
        defer { free(pointer) }
        return String(cString: pointer)
    }

    public func select(question: String, model: String, count: Int, helper: URL,
                       valid: @escaping @MainActor () throws -> Void,
                       passages: @escaping @MainActor () async throws -> Data,
                       complete: @escaping @MainActor (Data) async throws -> Data) async throws -> [Int] {
        try valid()
        guard !revoked, count > 0, count <= 24, FileManager.default.isExecutableFile(atPath: helper.path) else {
            throw WorkspaceStop("The internal workspace helper or its sources are unavailable.")
        }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("cloak-agent-" + UUID().uuidString).resolvingSymlinksInPath()
        let run = root.appendingPathComponent("run")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: run, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let journal = URL(filePath: try Self.physicalPath(run), directoryHint: .isDirectory)
        let bin = URL(filePath: try Self.physicalPath(helper))
        let endpoint = try WorkspaceAgentBroker(check: valid, passages: passages, complete: complete)
        broker = endpoint
        defer { cancel() }
        return try await withTaskCancellationHandler {
            let port = try await endpoint.start()
            try Task.checkCancellation()
            try valid()
            let pass = endpoint.pass
            let input = try JSONSerialization.data(withJSONObject: ["port": Int(port), "pass": pass, "model": model, "question": question, "count": count])
            guard input.count <= 32_768 else { throw WorkspaceStop("The question is too long for this local action.") }
            let config = root.appendingPathComponent("input")
            try input.write(to: config)
            let inputHandle = try FileHandle(forReadingFrom: config)
            defer { try? inputHandle.close() }
            let output = Pipe()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/sandbox-exec")
            process.currentDirectoryURL = journal
            let resources = bin.deletingLastPathComponent().appendingPathComponent("Nanocode_Nanocode.bundle")
            process.arguments = ["-D", "HELPER=\(bin.path)", "-D", "RESOURCES=\(resources.path)", "-D", "PARENT=\(bin.deletingLastPathComponent().path)", "-D", "SCRATCH=\(journal.path)",
                                 "-p", Self.confinement(port: port), bin.path]
            process.environment = ["HOME": journal.path, "TMPDIR": journal.path, "LANG": "en_US.UTF-8"]
            process.standardInput = inputHandle
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            endpoint.onFailure = { [weak self] in self?.cancel() }
            let clock = Task { [weak self] in
                try await Task.sleep(for: .seconds(120))
                self?.cancel()
            }
            defer { clock.cancel() }
            let drain = Task.detached(priority: .utility) { (try? output.fileHandleForReading.readToEnd()) ?? Data() }
            let status: Int32 = try await withCheckedThrowingContinuation { continuation in
                process.terminationHandler = { done in continuation.resume(returning: done.terminationStatus) }
                do { try process.run() } catch { try? output.fileHandleForWriting.close(); continuation.resume(throwing: error) }
            }
            let bytes = await drain.value
            if let reason = endpoint.failure { throw WorkspaceStop(reason) }
            try valid()
            guard !revoked, !Task.isCancelled else { throw WorkspaceStop("The local run stopped. Check your selected mode, model and sources, then try again.") }
            guard status == 0 else { throw WorkspaceStop("The workspace agent could not produce a cited answer with this model.") }
            guard endpoint.readSources, let ids = try? JSONDecoder().decode([Int].self, from: bytes),
                  Set(ids).count == ids.count, ids.allSatisfy({ (1...count).contains($0) }) else {
                throw WorkspaceStop("The model did not select verified source passages.")
            }
            return ids
        } onCancel: { Task { @MainActor in self.cancel() } }
    }
}
