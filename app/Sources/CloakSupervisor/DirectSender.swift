import CloakControl
import CloakHost
import Darwin
import Foundation
import os

actor DirectSender {
    private let manifest: Manifest
    private let layout: Layout
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "direct-sender")
    private var process: Process?
    private var stdinPipe: Pipe?
    private var socketPath: String?
    private var starting: (id: UUID, task: Task<String, any Error>)?

    init(manifest: Manifest, layout: Layout) { self.manifest = manifest; self.layout = layout }

    func connect() async throws -> Int32 {
        let path = try await ensureRunning()
        do { return try Self.connectUnix(path) } catch {
            if process?.isRunning != true { cleanUp(); return try Self.connectUnix(try await ensureRunning()) }
            throw error
        }
    }

    func stop() { starting?.task.cancel(); starting = nil; cleanUp() }

    private func ensureRunning() async throws -> String {
        if let proc = process, proc.isRunning, let path = socketPath { return path }
        if let starting { return try await starting.task.value }
        cleanUp()
        let token = UUID()
        let task = Task<String, any Error> { try await self.launch() }
        starting = (token, task)
        defer { if starting?.id == token { starting = nil } }
        return try await task.value
    }

    private func launch() async throws -> String {
        guard let pin = manifest.pin(for: .sender) else { throw Sender.Failure(description: "direct sender helper is not bundled in this build") }
        let helperURL = layout.url(pin)
        if case (_, let failure?) = await Checks.pinCheck(pin, at: helperURL) {
            throw Sender.Failure(description: "direct sender failed verification: \(failure.detail)")
        }
        try Task.checkCancellation()
        let path = try prepareSocketPath()
        try? FileManager.default.removeItem(atPath: path)
        let proc = Process(), stdin = Pipe(), stdout = Pipe(), stderr = Pipe(), log = logger
        proc.executableURL = helperURL; proc.arguments = ["--unix", path]
        proc.standardInput = stdin; proc.standardOutput = stdout; proc.standardError = stderr
        stderr.fileHandleForReading.readabilityHandler = { h in
            let data = h.availableData
            guard !data.isEmpty else { h.readabilityHandler = nil; return }
            if let text = String(data: data, encoding: .utf8) {
                for line in text.split(separator: "\n") where !line.isEmpty { log.info("\(line, privacy: .public)") }
            }
        }
        do { try proc.run() } catch {
            stderr.fileHandleForReading.readabilityHandler = nil
            throw Sender.Failure(description: "cannot start direct sender: \(error.localizedDescription)")
        }
        guard !Task.isCancelled, await Self.waitForReady(stdout: stdout.fileHandleForReading, process: proc), !Task.isCancelled else {
            stderr.fileHandleForReading.readabilityHandler = nil
            try? stdin.fileHandleForWriting.close()
            if proc.isRunning { proc.terminate() }
            try? FileManager.default.removeItem(atPath: path)
            if Task.isCancelled { throw CancellationError() }
            throw Sender.Failure(description: "direct sender exited before becoming ready")
        }
        process = proc; stdinPipe = stdin; socketPath = path
        logger.info("direct sender ready at \(path, privacy: .public)")
        return path
    }

    private func prepareSocketPath() throws -> String {
        let preferred = layout.directSenderSocket
        if preferred.path.utf8.count < 100 { try Places.makeOwnerOnly(preferred.deletingLastPathComponent()); return preferred.path }
        return FileManager.default.temporaryDirectory.appending(path: "cloak-sender-\(getpid()).sock").path
    }

    private func cleanUp() {
        try? stdinPipe?.fileHandleForWriting.close()
        if let p = process, p.isRunning { p.terminate() }
        if let s = socketPath { try? FileManager.default.removeItem(atPath: s) }
        process = nil; stdinPipe = nil; socketPath = nil
    }

    private static func waitForReady(stdout: FileHandle, process: Process) async -> Bool {
        let cancelled = OSAllocatedUnfairLock(initialState: false)
        return await withTaskCancellationHandler {
            await withCheckedContinuation { cont in
                DispatchQueue.global(qos: .userInitiated).async {
                    var buf = Data(); let deadline = Date.now.addingTimeInterval(10), fd = stdout.fileDescriptor
                    while true {
                        if cancelled.withLock({ $0 }) { break }
                        let rem = Int32(max(0, deadline.timeIntervalSinceNow * 1000))
                        if rem <= 0 { break }
                        var pfd = pollfd(fd: fd, events: Int16(POLLIN | POLLHUP | POLLERR), revents: 0)
                        let ready = Darwin.poll(&pfd, 1, min(rem, 100))
                        if ready == 0 { continue }
                        if ready < 0 { if errno == EINTR { continue }; break }
                        let chunk = stdout.availableData
                        guard !chunk.isEmpty else { cont.resume(returning: false); return }
                        buf.append(chunk)
                        if String(data: buf, encoding: .utf8)?.split(separator: "\n").contains("ready") == true { cont.resume(returning: true); return }
                    }
                    if process.isRunning { process.terminate() }
                    cont.resume(returning: false)
                }
            }
        } onCancel: {
            cancelled.withLock { $0 = true }
            if process.isRunning { process.terminate() }
        }
    }

    private static func connectUnix(_ path: String) throws -> Int32 {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw Sender.Failure(description: "cannot create unix socket (errno \(errno))") }
        var addr = sockaddr_un(); addr.sun_family = sa_family_t(AF_UNIX)
        let utf8 = path.utf8CString
        guard utf8.count <= MemoryLayout.size(ofValue: addr.sun_path) else { Darwin.close(fd); throw Sender.Failure(description: "direct sender socket path too long") }
        withUnsafeMutablePointer(to: &addr.sun_path) {
            $0.withMemoryRebound(to: CChar.self, capacity: utf8.count) { dst in _ = utf8.withUnsafeBufferPointer { memcpy(dst, $0.baseAddress!, utf8.count) } }
        }
        let res = withUnsafePointer(to: &addr) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }
        guard res == 0 else { let err = errno; Darwin.close(fd); throw Sender.Failure(description: "cannot connect to direct sender (errno \(err))") }
        return fd
    }
}
