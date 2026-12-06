#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import Darwin
import Foundation
import os

/// Manages Cloak's bundled `tor` process for Shielded Wallet on its own
/// owner-only data directory (`Shielded Wallet/tor`) and owner-only Unix
/// SOCKS5 socket (`IsolateSOCKSAuth`). Never listens on TCP, never shares a
/// lock with Supervisor's VM Tor directory, and fails closed if Tor cannot
/// bootstrap.
final class ShieldedWalletTor: Sendable {
    static let bootstrapTimeoutSeconds = 90
    private static let bootstrappedMarker = "[notice] Bootstrapped 100% (done)"

    let socketPath: String
    private let socketFolder: URL
    private let process: Process
    private let stopped = OSAllocatedUnfairLock(initialState: false)

    private init(socketPath: String, socketFolder: URL, process: Process) {
        self.socketPath = socketPath
        self.socketFolder = socketFolder
        self.process = process
    }

    var isRunning: Bool {
        !stopped.withLock { $0 } && process.isRunning
    }

    /// Starts Cloak's bundled Tor executable (`Contents/Resources/tor/tor`) on
    /// `dataDirectory` (`0o700`) and returns once Tor reports 100% bootstrap on
    /// its Unix SOCKS5 socket (`IsolateSOCKSAuth`).
    static func start(executable: URL, dataDirectory: URL) async throws -> ShieldedWalletTor {
        guard FileManager.default.isExecutableFile(atPath: executable.path) else {
            throw ShieldedWalletProblem.torUnavailable
        }
        try FileManager.default.createDirectory(
            at: dataDirectory,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700])
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dataDirectory.path)

        let socketFolder = try makeOwnerOnlySocketFolder()
        let socketPath = socketFolder.appending(path: "socks").path
        let absentTorrc = dataDirectory.appending(path: "torrc").path

        let process = Process()
        process.executableURL = executable
        process.arguments = [
            "--defaults-torrc", absentTorrc,
            "--ignore-missing-torrc",
            "-f", absentTorrc,
            "--SocksPort", "unix:\(socketPath) IsolateSOCKSAuth",
            "--CircuitBuildTimeout", "20",
            "--SocksTimeout", "30",
            "--DataDirectory", dataDirectory.path,
            "--Log", "notice stdout",
            "--__OwningControllerProcess", String(getpid()),
        ]
        let output = Pipe()
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice

        do {
            try process.run()
        } catch {
            try? FileManager.default.removeItem(at: socketFolder)
            throw ShieldedWalletProblem.torUnavailable
        }

        let pid = process.processIdentifier
        let ready: Bool = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                Thread {
                    let deadline = Date.now.addingTimeInterval(Double(Self.bootstrapTimeoutSeconds))
                    let handle = output.fileHandleForReading
                    var buffer = Data()
                    var listening = false
                    var bootstrapped = false
                    let listenMarker = "Opened Socks listener connection (ready) on \(socketPath)"
                    while Date.now < deadline {
                        let chunk = handle.availableData
                        if chunk.isEmpty { break }
                        buffer.append(chunk)
                        while let nl = buffer.firstIndex(of: 0x0A) {
                            let line = String(decoding: buffer[..<nl], as: UTF8.self)
                            buffer.removeSubrange(...nl)
                            if line.hasSuffix(listenMarker) { listening = true }
                            if line.contains(Self.bootstrappedMarker) {
                                bootstrapped = true
                                break
                            }
                        }
                        if listening && bootstrapped { break }
                    }
                    continuation.resume(returning: listening && bootstrapped)
                    // Drain remaining stdout so tor never blocks on a full pipe.
                    while !handle.availableData.isEmpty {}
                }.start()
            }
        } onCancel: {
            kill(pid, SIGTERM)
        }

        guard ready else {
            if process.isRunning {
                process.terminate()
                process.waitUntilExit()
            }
            try? FileManager.default.removeItem(at: socketFolder)
            throw ShieldedWalletProblem.torBootstrapFailed
        }

        return ShieldedWalletTor(socketPath: socketPath, socketFolder: socketFolder, process: process)
    }

    /// Bundled Tor executable inside `Cloak.app` / `Cloak Dev.app`.
    static var bundledExecutable: URL {
        Bundle.main.bundleURL.appending(path: "Contents/Resources/tor/tor")
    }

    func stop() {
        let alreadyStopped = stopped.withLock { flag -> Bool in
            if flag { return true }
            flag = true
            return false
        }
        guard !alreadyStopped else { return }
        if process.isRunning {
            process.terminate()
            let deadline = Date.now.addingTimeInterval(2)
            while process.isRunning, Date.now < deadline {
                Thread.sleep(forTimeInterval: 0.05)
            }
            if process.isRunning {
                kill(process.processIdentifier, SIGKILL)
            }
        }
        try? FileManager.default.removeItem(at: socketFolder)
    }

    private static func makeOwnerOnlySocketFolder() throws -> URL {
        var template = Array(
            FileManager.default.temporaryDirectory
                .appending(path: "cloak-wallet-tor.XXXXXX")
                .path.utf8CString)
        guard let created = template.withUnsafeMutableBufferPointer({
            mkdtemp($0.baseAddress!).map { String(cString: $0) }
        }) else {
            throw ShieldedWalletProblem.torUnavailable
        }
        return URL(filePath: created, directoryHint: .isDirectory)
    }
}
#endif
