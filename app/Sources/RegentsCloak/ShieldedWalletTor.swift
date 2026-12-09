import CloakChat
import Darwin
import Foundation
import os

/// Bundled `tor` process for Shielded Wallet on an owner-only data dir and Unix SOCKS5 socket.
final class ShieldedWalletTor: Sendable {
    static let bootstrapTimeoutSeconds = 90
    private static let bootstrappedMarker = "[notice] Bootstrapped 100% (done)"

    let socketPath: String
    private let socketFolder: URL
    private let process: Process
    private let stopped = OSAllocatedUnfairLock(initialState: false)

    private init(socketPath: String, socketFolder: URL, process: Process) {
        self.socketPath = socketPath; self.socketFolder = socketFolder; self.process = process
    }

    var isRunning: Bool { !stopped.withLock { $0 } && process.isRunning }
    var pid: pid_t { process.processIdentifier }
    static var bundledExecutable: URL { Bundle.main.bundleURL.appending(path: "Contents/Resources/tor/tor") }

    static func start(executable: URL, dataDirectory: URL) async throws -> ShieldedWalletTor {
        guard FileManager.default.isExecutableFile(atPath: executable.path) else { throw ShieldedWalletProblem.torUnavailable }
        try FileManager.default.createDirectory(at: dataDirectory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dataDirectory.path)

        let socketFolder = try makeOwnerOnlySocketFolder()
        let socketPath = socketFolder.appending(path: "socks").path
        let absentTorrc = dataDirectory.appending(path: "torrc").path

        let process = Process()
        process.executableURL = executable
        process.arguments = [
            "--defaults-torrc", absentTorrc, "--ignore-missing-torrc", "-f", absentTorrc,
            "--SocksPort", "unix:\(socketPath) IsolateSOCKSAuth",
            "--CircuitBuildTimeout", "20", "--SocksTimeout", "30",
            "--DataDirectory", dataDirectory.path, "--Log", "notice stdout",
            "--__OwningControllerProcess", String(getpid()),
        ]
        let output = Pipe()
        process.standardInput = FileHandle.nullDevice; process.standardOutput = output; process.standardError = FileHandle.nullDevice
        do { try process.run() } catch { try? FileManager.default.removeItem(at: socketFolder); throw ShieldedWalletProblem.torUnavailable }

        let pid = process.processIdentifier
        let ready: Bool = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                Thread {
                    let deadline = Date.now.addingTimeInterval(Double(Self.bootstrapTimeoutSeconds))
                    let handle = output.fileHandleForReading
                    var buffer = Data(), listening = false, bootstrapped = false
                    let listenMarker = "Opened Socks listener connection (ready) on \(socketPath)"
                    while Date.now < deadline {
                        let remMs = max(1, min(1000, Int32(deadline.timeIntervalSinceNow * 1000)))
                        var pfd = pollfd(fd: handle.fileDescriptor, events: Int16(POLLIN | POLLHUP | POLLERR), revents: 0)
                        let pr = Darwin.poll(&pfd, 1, remMs)
                        if pr == 0 { continue }
                        if pr < 0 { if errno == EINTR { continue }; break }
                        let chunk = handle.availableData
                        if chunk.isEmpty { break }
                        buffer.append(chunk)
                        while let nl = buffer.firstIndex(of: 0x0A) {
                            let line = String(decoding: buffer[..<nl], as: UTF8.self)
                            buffer.removeSubrange(...nl)
                            if line.hasSuffix(listenMarker) { listening = true }
                            if line.contains(Self.bootstrappedMarker) { bootstrapped = true; break }
                        }
                        if listening && bootstrapped { break }
                    }
                    continuation.resume(returning: listening && bootstrapped)
                    if listening && bootstrapped { while !handle.availableData.isEmpty {} }
                }.start()
            }
        } onCancel: { kill(pid, SIGTERM) }

        guard ready else {
            if process.isRunning { process.terminate(); process.waitUntilExit() }
            try? FileManager.default.removeItem(at: socketFolder)
            if Task.isCancelled { throw CancellationError() }
            throw ShieldedWalletProblem.torBootstrapFailed
        }
        return ShieldedWalletTor(socketPath: socketPath, socketFolder: socketFolder, process: process)
    }

    func stop() {
        guard !stopped.withLock({ let prev = $0; $0 = true; return prev }) else { return }
        let proc = process, folder = socketFolder, pid = process.processIdentifier
        try? FileManager.default.removeItem(atPath: socketPath)
        if proc.isRunning {
            proc.terminate()
            DispatchQueue.global(qos: .utility).async {
                let deadline = Date.now.addingTimeInterval(2)
                while proc.isRunning, Date.now < deadline { Thread.sleep(forTimeInterval: 0.05) }
                if proc.isRunning { kill(pid, SIGKILL) }
                try? FileManager.default.removeItem(at: folder)
            }
        } else {
            try? FileManager.default.removeItem(at: folder)
        }
    }

    private static func makeOwnerOnlySocketFolder() throws -> URL {
        var template = Array(FileManager.default.temporaryDirectory.appending(path: "cloak-wallet-tor.XXXXXX").path.utf8CString)
        guard let created = template.withUnsafeMutableBufferPointer({ mkdtemp($0.baseAddress!).map { String(cString: $0) } }) else {
            throw ShieldedWalletProblem.torUnavailable
        }
        return URL(filePath: created, directoryHint: .isDirectory)
    }
}
