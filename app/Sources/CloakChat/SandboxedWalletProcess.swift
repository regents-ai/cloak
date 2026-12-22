import CloakControl
import Darwin
import Foundation
import os

/// Shared macOS `sandbox-exec` launcher for network-denied private wallet helpers
/// (`cloak-wallet` EVM engine, `cloak-zcash-wallet`, and future sandboxed workers).
public enum SandboxedWalletProcess {
    public struct Spawned {
        public let process: Process
        public let stdin: FileHandle
        public let stdout: FileHandle
    }

    public static func sandboxPolicy(
        tunnelPort: UInt16?,
        loopbackPorts: [UInt16] = [],
        bindLoopbackPort: UInt16? = nil
    ) -> String {
        var policy = "(version 1)(allow default)(deny network*)(allow network-bind (local unix-socket))(allow network-inbound (local unix-socket))"
        if let tunnelPort { policy += "(allow network-outbound (remote tcp \"localhost:\(tunnelPort)\"))" }
        for port in loopbackPorts { policy += "(allow network-outbound (remote tcp \"localhost:\(port)\"))" }
        if let port = bindLoopbackPort {
            policy += "(allow network-bind (local tcp \"localhost:\(port)\"))(allow network-inbound (local tcp \"localhost:\(port)\"))(allow network-outbound (remote tcp \"localhost:\(port)\"))"
        }
        return policy
    }

    public static func spawn(
        binaryPath: String,
        arguments: [String] = [],
        policy: String,
        env: [String: String]
    ) throws -> Spawned {
        let requests = Pipe(), answers = Pipe()
        guard fcntl(requests.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) == 0 else {
            throw ShieldedWalletProblem.cannotStart
        }
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
        process.arguments = ["-p", policy, binaryPath] + arguments
        process.environment = env
        process.standardInput = requests.fileHandleForReading
        process.standardOutput = answers.fileHandleForWriting
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            try requests.fileHandleForReading.close()
            try answers.fileHandleForWriting.close()
        } catch {
            if process.isRunning { process.terminate() }
            throw ShieldedWalletProblem.cannotStart
        }
        return Spawned(process: process, stdin: requests.fileHandleForWriting, stdout: answers.fileHandleForReading)
    }

    public static func reserveLoopbackPort() -> UInt16? { VerifiedScriptEnvelope.reserveLoopbackPort() }
}

/// Shared zeroizing stdio line-pipe actor for sandboxed JSON-RPC wallet helpers (`Aztec`, `Zama`, & `Zcash`).
internal actor SandboxedLinePipe {
    private struct ReaderHandles: @unchecked Sendable {
        let stdout: FileHandle
        let wakeRead: FileHandle
    }

    private struct ProcessBox: @unchecked Sendable {
        let process: Process
    }

    private final class Resources: @unchecked Sendable {
        let process: Process
        let stdin: FileHandle
        let wakeWrite: FileHandle
        let onTerminate: (@Sendable () -> Void)?
        private struct QueueState {
            var closed = false
            var terminated = false
            var lineTooLarge = false
            var buffered: [Data] = []
            var readers: [CheckedContinuation<Data?, Never>] = []
        }
        private let state = OSAllocatedUnfairLock(initialState: QueueState())

        init(process: Process, stdin: FileHandle, wakeWrite: FileHandle, onTerminate: (@Sendable () -> Void)?) {
            self.process = process
            self.stdin = stdin
            self.wakeWrite = wakeWrite
            self.onTerminate = onTerminate
        }

        var isRunning: Bool { !state.withLock { $0.closed } && process.isRunning }
        var didOverflowLine: Bool { state.withLock { $0.lineTooLarge } }

        func yieldLine(_ line: Data) {
            let reader: CheckedContinuation<Data?, Never>? = state.withLock { s in
                guard !s.closed else { return nil }
                if !s.readers.isEmpty { return s.readers.removeFirst() }
                s.buffered.append(line)
                return nil
            }
            if let reader {
                reader.resume(returning: line)
            } else if !isRunning {
                var copy = line
                Places.zeroize(&copy)
            }
        }

        func finishLines(overflowed: Bool = false) {
            let readers: [CheckedContinuation<Data?, Never>] = state.withLock { s in
                s.closed = true
                if overflowed { s.lineTooLarge = true }
                for i in s.buffered.indices { Places.zeroize(&s.buffered[i]) }
                s.buffered.removeAll()
                let pending = s.readers
                s.readers.removeAll()
                return pending
            }
            readers.forEach { $0.resume(returning: nil) }
        }

        func nextLine() async -> Data? {
            await withCheckedContinuation { cont in
                let immediate: (Bool, Data?) = state.withLock { s in
                    if !s.buffered.isEmpty { return (true, s.buffered.removeFirst()) }
                    if s.closed { return (true, nil) }
                    s.readers.append(cont)
                    return (false, nil)
                }
                if immediate.0 { cont.resume(returning: immediate.1) }
            }
        }

        func terminate() {
            let (first, readers): (Bool, [CheckedContinuation<Data?, Never>]) = state.withLock { s in
                let first = !s.terminated
                s.closed = true
                s.terminated = true
                for i in s.buffered.indices { Places.zeroize(&s.buffered[i]) }
                s.buffered.removeAll()
                let pending = s.readers
                s.readers.removeAll()
                return (first, pending)
            }
            readers.forEach { $0.resume(returning: nil) }
            guard first else { return }
            var byte: UInt8 = 1
            _ = Darwin.write(wakeWrite.fileDescriptor, &byte, 1)
            try? wakeWrite.close()
            try? stdin.close()
            onTerminate?()
            if process.isRunning {
                process.terminate()
                let box = ProcessBox(process: process)
                DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + .milliseconds(250)) {
                    let pid = box.process.processIdentifier
                    if box.process.isRunning && pid > 0 {
                        _ = Darwin.kill(pid, SIGKILL)
                    }
                }
            }
        }

        deinit { terminate() }
    }

    private let resources: Resources
    private var busy = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    enum PipeError: Error, Sendable {
        case lineTooLarge
    }

    init(
        spawned: SandboxedWalletProcess.Spawned,
        queueLabel: String,
        maxLineBytes: Int = 16 << 20,
        onTerminate: (@Sendable () -> Void)? = nil
    ) throws {
        let wake = Pipe()
        guard fcntl(wake.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) == 0 else {
            try? spawned.stdin.close()
            try? spawned.stdout.close()
            onTerminate?()
            if spawned.process.isRunning { spawned.process.terminate() }
            throw ShieldedWalletProblem.cannotStart
        }
        let res = Resources(
            process: spawned.process,
            stdin: spawned.stdin,
            wakeWrite: wake.fileHandleForWriting,
            onTerminate: onTerminate
        )
        self.resources = res
        let handles = ReaderHandles(stdout: spawned.stdout, wakeRead: wake.fileHandleForReading)
        DispatchQueue(label: queueLabel).async {
            var readBuf = [UInt8](repeating: 0, count: 65_536)
            var lineBuf = Data()
            var overflowed = false
            defer {
                Places.zeroize(&lineBuf)
                Places.zeroize(&readBuf)
                try? handles.stdout.close()
                try? handles.wakeRead.close()
                res.finishLines(overflowed: overflowed)
                res.terminate()
            }
            let outFD = handles.stdout.fileDescriptor
            let wakeFD = handles.wakeRead.fileDescriptor
            while true {
                var pfds = [
                    pollfd(fd: outFD, events: Int16(POLLIN | POLLHUP | POLLERR), revents: 0),
                    pollfd(fd: wakeFD, events: Int16(POLLIN | POLLHUP | POLLERR), revents: 0),
                ]
                let pr = Darwin.poll(&pfds, 2, -1)
                if pr < 0 {
                    if errno == EINTR { continue }
                    break
                }
                if pfds[1].revents != 0 { break }
                if (pfds[0].revents & Int16(POLLIN | POLLHUP | POLLERR)) != 0 {
                    let n = Darwin.read(outFD, &readBuf, readBuf.count)
                    if n > 0 {
                        lineBuf.append(contentsOf: readBuf[0..<n])
                        readBuf.withUnsafeMutableBytes { raw in
                            if let base = raw.baseAddress { _ = Darwin.memset_s(base, raw.count, 0, n) }
                        }
                        if lineBuf.count > maxLineBytes {
                            overflowed = true
                            break
                        }
                        while let nl = lineBuf.firstIndex(of: 0x0A) {
                            let count = lineBuf.distance(from: lineBuf.startIndex, to: nl)
                            let line = Data(lineBuf[lineBuf.startIndex..<nl])
                            lineBuf.withUnsafeMutableBytes { raw in
                                if let base = raw.baseAddress { _ = Darwin.memset_s(base, raw.count, 0, count + 1) }
                            }
                            lineBuf.removeFirst(count + 1)
                            if lineBuf.isEmpty { lineBuf = Data() }
                            if !line.isEmpty { res.yieldLine(line) }
                        }
                    } else if n == 0 || errno != EINTR {
                        break
                    }
                }
            }
        }
    }

    deinit { resources.terminate() }

    var running: Bool { resources.isRunning }

    func stop() {
        resources.terminate()
        waiters.forEach { $0.resume() }
        waiters.removeAll()
    }

    private func writeLine(_ data: Data) throws {
        var payload = data
        payload.append(0x0A)
        defer { Places.zeroize(&payload) }
        guard running else { throw ShieldedWalletProblem.cannotStart }
        do {
            try resources.stdin.write(contentsOf: payload)
        } catch {
            stop()
            throw ShieldedWalletProblem.cannotStart
        }
    }

    /// Runs a serialized request/response exchange, forwarding intermediate callbacks until
    /// `onLine` returns `.finished(replyData)` or `.reply(outboundLine)`.
    enum StepOutcome: Sendable {
        case reply(Data)
        case finished(Data)
    }

    func exchange(
        _ line: Data,
        onLine: @Sendable (Data) async throws -> StepOutcome
    ) async throws -> Data {
        if busy { await withCheckedContinuation { waiters.append($0) } }
        busy = true
        defer {
            if !waiters.isEmpty { waiters.removeFirst().resume() } else { busy = false }
        }
        try Task.checkCancellation()
        try writeLine(line)
        let res = resources
        while true {
            let nextLine = await withTaskCancellationHandler {
                await res.nextLine()
            } onCancel: {
                res.terminate()
            }
            guard var buf = nextLine else {
                let overflowed = res.didOverflowLine
                stop()
                if Task.isCancelled { throw CancellationError() }
                throw overflowed ? PipeError.lineTooLarge : ShieldedWalletProblem.cannotStart
            }
            do {
                let outcome = try await onLine(buf)
                switch outcome {
                case .reply(var outbound):
                    Places.zeroize(&buf)
                    defer { Places.zeroize(&outbound) }
                    try writeLine(outbound)
                case .finished(let result):
                    return result
                }
            } catch {
                Places.zeroize(&buf)
                throw error
            }
        }
    }
}

/// Shared HTTPS / non-private-IP SSRF validator for sandboxed wallet broker endpoints.
public enum BrokerURLValidator {
    public static func validateURL(_ rawURL: String, allowLoopbackHTTP: Bool) -> URL? {
        let s = rawURL.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty, s.count <= 2_048, let c = URLComponents(string: s), c.user == nil, c.password == nil,
              let scheme = c.scheme?.lowercased(), let rawHost = c.host?.lowercased(), !rawHost.isEmpty else { return nil }
        let unbracketed = rawHost.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        guard !unbracketed.contains("%") else { return nil }
        if allowLoopbackHTTP && scheme == "http" && unbracketed == "127.0.0.1" { return c.url }
        var host = unbracketed
        while host.hasSuffix(".") { host.removeLast() }
        guard !host.isEmpty, scheme == "https", !isPrivateOrLocalHost(host) else { return nil }
        return c.url
    }

    private static func isPrivateOrLocalHost(_ host: String) -> Bool {
        if host == "localhost" || [".localhost", ".local", ".internal", ".home.arpa"].contains(where: { host.hasSuffix($0) }) {
            return true
        }
        var addr4 = in_addr()
        if inet_pton(AF_INET, host, &addr4) == 1 {
            var buf = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
            guard inet_ntop(AF_INET, &addr4, &buf, socklen_t(INET_ADDRSTRLEN)) != nil else { return true }
            let canonical = String(decoding: buf.prefix(while: { $0 != 0 }).map(UInt8.init(bitPattern:)), as: UTF8.self)
            guard canonical == host else { return true }
            return isBlockedIPv4(hostOrder: UInt32(bigEndian: addr4.s_addr))
        }
        if inet_aton(host, &addr4) == 1 || isNonCanonicalNumericHost(host) { return true }
        if host.contains(":") {
            var addr6 = in6_addr()
            guard inet_pton(AF_INET6, host, &addr6) == 1 else { return true }
            return isBlockedIPv6(addr6)
        }
        return false
    }

    private static func isNonCanonicalNumericHost(_ host: String) -> Bool {
        let labels = host.split(separator: ".", omittingEmptySubsequences: false)
        guard !labels.isEmpty else { return true }
        return labels.allSatisfy { label in
            guard !label.isEmpty else { return false }
            if label.hasPrefix("0x") {
                return label.count > 2 && label.dropFirst(2).allSatisfy { $0.isASCII && $0.isHexDigit }
            }
            return label.allSatisfy { $0.isASCII && $0.isNumber }
        }
    }

    private static func isBlockedIPv4(hostOrder v: UInt32) -> Bool {
        let a = UInt8((v >> 24) & 0xFF)
        let b = UInt8((v >> 16) & 0xFF)
        let c = UInt8((v >> 8) & 0xFF)
        return a == 0 || a == 10 || a == 127 || a >= 224
            || (a == 100 && (64...127).contains(b))
            || (a == 169 && b == 254)
            || (a == 172 && (16...31).contains(b))
            || (a == 192 && b == 168)
            || (a == 192 && b == 0 && (c == 0 || c == 2))
            || (a == 198 && (b == 18 || b == 19))
    }

    private static func isBlockedIPv6(_ addr6: in6_addr) -> Bool {
        let b = withUnsafeBytes(of: addr6) { Array($0) }
        guard b.count == 16 else { return true }
        let head10Zero = b[0..<10].allSatisfy { $0 == 0 }
        if head10Zero && b[10] == 0 && b[11] == 0 { return true }
        let tailV4 = (UInt32(b[12]) << 24) | (UInt32(b[13]) << 16) | (UInt32(b[14]) << 8) | UInt32(b[15])
        if head10Zero && b[10] == 0xFF && b[11] == 0xFF { return isBlockedIPv4(hostOrder: tailV4) }
        if b[0..<8].allSatisfy({ $0 == 0 }) && b[8] == 0xFF && b[9] == 0xFF && b[10] == 0 && b[11] == 0 { return isBlockedIPv4(hostOrder: tailV4) }
        if b[0] == 0x00 && b[1] == 0x64 && b[2] == 0xFF && b[3] == 0x9B {
            return (b[4] == 0x00 && b[5] == 0x01) || isBlockedIPv4(hostOrder: tailV4)
        }
        if b[0] == 0x20 && b[1] == 0x02 {
            let v4 = (UInt32(b[2]) << 24) | (UInt32(b[3]) << 16) | (UInt32(b[4]) << 8) | UInt32(b[5])
            if isBlockedIPv4(hostOrder: v4) { return true }
        }
        return (b[0] & 0xFE) == 0xFC || (b[0] == 0xFE && (b[1] & 0x80) == 0x80) || b[0] == 0xFF
    }
}

/// Shared bounded, redirect-blocking HTTP executor for sandboxed wallet broker endpoints.
public enum BrokerHTTPExecutor {
    public struct Failure: Error, Sendable {
        public let code: String
        public let message: String
    }

    public static func perform(
        method rawMethod: String,
        allowedMethods: Set<String>,
        url: URL,
        headers: [String: String],
        injectedHeaders: [String: String] = [:],
        bodyBase64: String?,
        session: URLSession,
        maxBytes: Int,
        redirectSourceLabel: String
    ) async -> Result<(status: UInt16, body: Data), Failure> {
        switch await performWithHeaders(
            method: rawMethod,
            allowedMethods: allowedMethods,
            url: url,
            headers: headers,
            injectedHeaders: injectedHeaders,
            bodyBase64: bodyBase64,
            session: session,
            maxBytes: maxBytes,
            redirectSourceLabel: redirectSourceLabel
        ) {
        case .success(let res): return .success((res.status, res.body))
        case .failure(let err): return .failure(err)
        }
    }

    public static func performWithHeaders(
        method rawMethod: String,
        allowedMethods: Set<String>,
        url: URL,
        headers: [String: String],
        injectedHeaders: [String: String] = [:],
        bodyBase64: String?,
        session: URLSession,
        maxBytes: Int,
        redirectSourceLabel: String
    ) async -> Result<(status: UInt16, body: Data, headers: [String: String]), Failure> {
        let method = rawMethod.uppercased()
        guard allowedMethods.contains(method) else {
            return .failure(Failure(code: "disallowed_method", message: "Disallowed broker HTTP method."))
        }
        var urlReq = URLRequest(url: url)
        urlReq.httpMethod = method
        urlReq.timeoutInterval = 30
        urlReq.cachePolicy = .reloadIgnoringLocalAndRemoteCacheData
        urlReq.httpShouldHandleCookies = false
        for (key, value) in headers {
            urlReq.setValue(value, forHTTPHeaderField: key)
        }
        for (key, value) in injectedHeaders {
            urlReq.setValue(value, forHTTPHeaderField: key)
        }
        if let bodyBase64 {
            guard let body = Data(base64Encoded: bodyBase64) else {
                return .failure(Failure(code: "invalid_body", message: "Broker request bodyBase64 was invalid."))
            }
            urlReq.httpBody = body
        }
        do {
            let (data, http) = try await session.cloakBoundedData(
                for: urlReq,
                maxBytes: maxBytes,
                validateResponse: { response in
                    if (300...399).contains(response.statusCode) {
                        throw Failure(
                            code: "redirect_blocked",
                            message: "Blocked HTTP \(response.statusCode) redirect from \(redirectSourceLabel)."
                        )
                    }
                }
            )
            var respHeaders: [String: String] = [:]
            for (k, v) in http.allHeaderFields {
                let key = String(describing: k).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if !key.isEmpty, key != "set-cookie" {
                    respHeaders[key] = String(describing: v)
                }
            }
            return .success((UInt16(clamping: max(0, http.statusCode)), data, respHeaders))
        } catch let err as Failure {
            return .failure(err)
        } catch let urlErr as URLError where urlErr.code == .dataLengthExceedsMaximum {
            return .failure(Failure(code: "response_too_large", message: "Broker response exceeded 12 MiB cap."))
        } catch {
            return .failure(Failure(code: "broker_http_error", message: error.localizedDescription))
        }
    }
}
