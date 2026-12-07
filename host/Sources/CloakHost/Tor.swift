import Foundation
import os

/// Tor child process on an owner-only Unix SOCKS socket (`IsolateSOCKSAuth`, persistent DataDirectory).
public final class Tor: Sendable {
    static let bootstrapLimit = 90
    static let bootstrappedLine = "[notice] Bootstrapped 100% (done)"

    public let bootstrapped: Bool
    private let listener: String
    private let child: Child
    public var socket: String { listener }
    private let relayed: OSAllocatedUnfairLock<Set<Int32>?>

    private init(listener: String, bootstrapped: Bool, child: Child, relayed: OSAllocatedUnfairLock<Set<Int32>?>) {
        self.listener = listener; self.bootstrapped = bootstrapped; self.child = child; self.relayed = relayed
    }

    public static func start(executable: URL, data: URL) async throws -> Tor {
        let absent = data.appending(path: "torrc").path
        try FileManager.default.createDirectory(at: data, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try await waitForLockRelease(in: data)
        let folder = try socketFolder()
        let listener = folder.appending(path: "socks").path
        let process = Process()
        process.executableURL = executable
        process.arguments = [
            "--defaults-torrc", absent, "--ignore-missing-torrc", "-f", absent,
            "--SocksPort", "unix:\(listener) IsolateSOCKSAuth",
            "--CircuitBuildTimeout", "20", "--SocksTimeout", "30",
            "--DataDirectory", data.path, "--Log", "notice stdout",
            "--__OwningControllerProcess", String(getpid()),
        ]
        let output = Pipe()
        process.standardInput = FileHandle.nullDevice; process.standardOutput = output
        let relayed = OSAllocatedUnfairLock<Set<Int32>?>(initialState: [])
        let stopped: @Sendable () -> Void = {
            relayed.withLock { guests in for g in guests ?? [] { shutdown(g, SHUT_RDWR) }; guests = nil }
        }
        let child: Child
        do {
            child = try Child(process) { stopped(); remove(folder); log("tor exited with status \($0.terminationStatus)") }
        } catch { remove(folder); throw error }

        let pid = process.processIdentifier
        let (listening, timedOut, bootstrapped) = try await withTaskCancellationHandler {
            try await onThread { () -> (Bool, Bool, Bool) in
                let limit = DispatchTime.now() + .seconds(Self.bootstrapLimit)
                let listening = OSAllocatedUnfairLock(initialState: false), bootstrapped = OSAllocatedUnfairLock(initialState: false)
                let started = DispatchSemaphore(value: 0)
                Thread { [lines = Lines(output: output.fileHandleForReading)] in
                    var lines = lines
                    let opened = lines.until { $0.hasSuffix("Opened Socks listener connection (ready) on \(listener)") }
                    listening.withLock { $0 = opened }
                    let done = lines.until { $0.contains(Tor.bootstrappedLine) }
                    bootstrapped.withLock { $0 = done }
                    started.signal()
                    lines.forward()
                }.start()
                let timedOut = started.wait(timeout: limit) == .timedOut
                return (listening.withLock { $0 }, timedOut, !timedOut && bootstrapped.withLock { $0 })
            }
        } onCancel: { kill(pid, SIGTERM) }

        if timedOut { stopped(); process.terminate() }
        guard listening else {
            await child.stopped("tor")
            throw TorError(description: timedOut
                ? "its SOCKS port did not open within \(Self.bootstrapLimit) seconds; stopped it"
                : "it exited before its SOCKS port opened")
        }
        if timedOut { log("tor did not bootstrap within \(Self.bootstrapLimit) seconds; stopped it, so every Tor connection fails") }
        return Tor(listener: listener, bootstrapped: bootstrapped, child: child, relayed: relayed)
    }

    private static func waitForLockRelease(in data: URL) async throws {
        let lockPath = data.appending(path: "lock").path
        let deadline = ContinuousClock.now + .seconds(18)
        var logged = false
        while true {
            let fd = Darwin.open(lockPath, O_RDWR | O_CLOEXEC)
            if fd < 0 { return }
            let acquired = flock(fd, LOCK_EX | LOCK_NB) == 0, code = errno
            if acquired { _ = flock(fd, LOCK_UN); Darwin.close(fd); return }
            Darwin.close(fd)
            guard code == EWOULDBLOCK, ContinuousClock.now < deadline else { return }
            if !logged { log("tor data directory is locked by an exiting tor; waiting for it to release"); logged = true }
            try await Task.sleep(for: .milliseconds(250))
        }
    }

    private static func socketFolder() throws -> URL {
        var template = Array(FileManager.default.temporaryDirectory.appending(path: "cloak-tor.XXXXXX").path.utf8CString)
        guard let made = template.withUnsafeMutableBufferPointer({ mkdtemp($0.baseAddress!).map { String(cString: $0) } }) else {
            throw TorError(description: "cannot make its socket's folder: \(String(cString: strerror(errno)))")
        }
        return URL(filePath: made, directoryHint: .isDirectory)
    }

    private static func remove(_ folder: URL) {
        do { try FileManager.default.removeItem(at: folder) } catch { log("cannot remove tor's socket folder: \(error)") }
    }

    func connect(_ guest: Int32) -> Int32? {
        relayed.withLock { guests in
            guard guests != nil else {
                log("cannot reach tor (it has stopped); closed a Tor port connection without an answer"); return nil
            }
            let socks = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
            guard socks >= 0 else { return nil }
            var address = sockaddr_un()
            address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size); address.sun_family = sa_family_t(AF_UNIX)
            withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: listener.utf8) }
            let connected = withUnsafePointer(to: &address) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(socks, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
            }
            guard connected == 0 else {
                log("cannot reach tor (\(String(cString: strerror(errno)))); closed a Tor port connection without an answer")
                close(socks); return nil
            }
            guests?.insert(guest); return socks
        }
    }

    func disconnect(_ guest: Int32) { relayed.withLock { _ = $0?.remove(guest) } }
    public var processIdentifier: Int32 { child.process.processIdentifier }
    public var command: [String] { child.command }
    public func exited() async -> Termination { await child.exited() }
    public func stop() async { child.process.terminate(); await child.stopped("tor") }
}

private struct Lines: Sendable {
    let output: FileHandle
    private var pending = Data()
    init(output: FileHandle) { self.output = output }

    mutating func until(_ match: (String) -> Bool) -> Bool {
        while let line = next() { if match(line) { return true } }
        return false
    }
    mutating func forward() { while next() != nil {} }

    private mutating func next() -> String? {
        while true {
            if let end = pending.firstIndex(of: 0x0a) {
                let line = String(decoding: pending[..<end], as: UTF8.self)
                pending.removeSubrange(...end); log("tor: \(line)"); return line
            }
            let block = output.availableData
            if block.isEmpty { return nil }
            pending += block
        }
    }
}

struct TorError: Error, CustomStringConvertible { let description: String }
