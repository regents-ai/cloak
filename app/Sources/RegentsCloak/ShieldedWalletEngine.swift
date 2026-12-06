#if CLOAK_SHIELDED_WALLET_DEV
import CloakControl
import Darwin
import Foundation

/// One run of the wallet engine, `cloak-wallet`, under `sandbox-exec`: one
/// JSON request per line in, progress lines and one final answer per request
/// out. The engine answers strictly in order, so each request is written at
/// once and takes the next final answer; a second press while the first runs
/// waits its turn inside the engine.
@MainActor
final class ShieldedWalletEngine {
    /// False once the engine has stopped, by `end()` or by itself.
    private(set) var isRunning = true
    private let process: Process
    private let input: FileHandle
    private let tunnel: ShieldedWalletTunnel?
    private var waiting: [Request] = []
    /// What every later request fails with once the engine has stopped.
    private var stoppedWith: any Error = ShieldedWalletProblem.stopped

    private struct Request {
        let progress: (Data) throws -> Void
        let answer: CheckedContinuation<Data, any Error>
    }

    /// Starts the engine. With a network it reaches that network's hosts
    /// through a new tunnel, and the test chain's own port directly; without
    /// one it has no network at all.
    static func start(network: ShieldedWalletNetworkConfig?) async throws -> ShieldedWalletEngine {
        guard let network else { return try ShieldedWalletEngine(tunnel: nil, testChainPort: nil) }
        let tunnel = try await ShieldedWalletTunnel.start(allowing: network.hosts)
        do {
            return try ShieldedWalletEngine(tunnel: tunnel, testChainPort: network.testChainPort)
        } catch {
            tunnel.stop()
            throw error
        }
    }

    private init(tunnel: ShieldedWalletTunnel?, testChainPort: UInt16?) throws {
        var policy = "(version 1)(allow default)(deny network*)(allow network-bind (local unix-socket))"
            + "(allow network-inbound (local unix-socket))"
        var environment: [String: String] = [:]
        if let tunnel {
            policy += "(allow network-outbound (remote tcp \"localhost:\(tunnel.port)\"))"
            environment["HTTPS_PROXY"] = "http://127.0.0.1:\(tunnel.port)"
        }
        if let testChainPort {
            policy += "(allow network-outbound (remote tcp \"localhost:\(testChainPort)\"))"
        }
        let requests = Pipe(), answers = Pipe()
        // A write after the engine exits fails instead of killing Cloak.
        guard fcntl(requests.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) == 0 else {
            throw ShieldedWalletProblem.cannotStart
        }
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
        process.arguments = ["-p", policy, Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-wallet").path]
        process.environment = environment
        process.standardInput = requests.fileHandleForReading
        process.standardOutput = answers.fileHandleForWriting
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            // Only the engine keeps these ends, so its exit reads as the end of its answers.
            try requests.fileHandleForReading.close()
            try answers.fileHandleForWriting.close()
        } catch {
            if process.isRunning { process.terminate() }
            throw ShieldedWalletProblem.cannotStart
        }
        self.process = process
        self.input = requests.fileHandleForWriting
        self.tunnel = tunnel
        let output = answers.fileHandleForReading
        Task { [weak self] in
            var bytes = output.bytes.makeAsyncIterator()
            var line = Data()
            // Lines end at a newline byte alone: JSON may hold other line separators inside a string.
            while let byte = try? await bytes.next() {
                guard byte == 0x0A else {
                    line.append(byte)
                    continue
                }
                self?.receive(line)
                Places.zeroize(&line)
                line = Data()
            }
            Places.zeroize(&line)
            self?.stop(with: ShieldedWalletProblem.stopped)
        }
    }

    /// Stops the engine and its tunnel. Requests still waiting fail with
    /// `CancellationError`, which the screens don't show.
    func end() {
        stop(with: CancellationError())
    }

    func phrase() async throws -> String {
        struct Answer: Decodable { let phrase: String }
        return try decode(Answer.self, from: await request("phrase")).phrase
    }

    /// `secret` and `network` are JSON, put into the request as they are.
    func open(secret: Data, network: Data, stateDirectory: URL) async throws -> ShieldedWalletOpened {
        try decode(ShieldedWalletOpened.self, from: await request("open", [
            ("secret", secret),
            ("network", network),
            ("stateDirectory", ShieldedWalletJSON.value(stateDirectory.path)),
        ]))
    }

    func sync(progress: @escaping (ShieldedWalletSyncProgress) -> Void) async throws -> ShieldedWalletSnapshot {
        try decode(ShieldedWalletSnapshot.self, from: await request("sync", progress: Self.updates(progress)))
    }

    func quote(_ action: ShieldedWalletAction) async throws -> ShieldedQuote {
        let raw = try await request("quote", [("action", ShieldedWalletJSON.value(action))])
        return ShieldedQuote(raw: raw, terms: try decode(ShieldedQuote.Terms.self, from: raw))
    }

    /// Sends the quote's own bytes back, exactly as the engine gave them.
    func send(_ quote: ShieldedQuote, progress: @escaping (ShieldedWalletSendStep) -> Void) async throws -> ShieldedWalletSent {
        let answer = try await request("send", [("quote", quote.raw)], progress: Self.updates {
            (update: ShieldedWalletSendProgress) in progress(update.step)
        })
        return try decode(ShieldedWalletSent.self, from: answer)
    }

    func faucet() async throws -> ShieldedWalletSnapshot {
        try decode(ShieldedWalletSnapshot.self, from: await request("faucet"))
    }

    /// Writes one request and waits for its final answer, passing each
    /// progress line on as it comes.
    private func request(
        _ op: String, _ fields: [(key: String, value: Data)] = [], progress: @escaping (Data) throws -> Void = { _ in }
    ) async throws -> Data {
        guard isRunning else { throw stoppedWith }
        var line = ShieldedWalletJSON.object([("op", try ShieldedWalletJSON.value(op))] + fields)
        line.append(0x0A)
        return try await withCheckedThrowingContinuation { answer in
            defer { Places.zeroize(&line) }
            waiting.append(Request(progress: progress, answer: answer))
            do {
                try input.write(contentsOf: line)
            } catch {
                stop(with: ShieldedWalletProblem.stopped)
            }
        }
    }

    /// Reads progress lines as `Update`. A line that can't be read stops the
    /// engine like any other unreadable line.
    private static func updates<Update: Decodable>(_ deliver: @escaping (Update) -> Void) -> (Data) throws -> Void {
        { deliver(try JSONDecoder().decode(Update.self, from: $0)) }
    }

    private func receive(_ line: Data) {
        guard isRunning else { return }
        guard let (key, value) = ShieldedWalletJSON.split(line) else {
            stop(with: ShieldedWalletProblem.unreadable)
            return
        }
        switch key {
        case "progress":
            do { try waiting.first?.progress(value) } catch { stop(with: ShieldedWalletProblem.unreadable) }
        case "ok" where !waiting.isEmpty:
            waiting.removeFirst().answer.resume(returning: value)
        case "error" where !waiting.isEmpty:
            guard let failure = try? JSONDecoder().decode(ShieldedWalletFailure.self, from: value) else {
                stop(with: ShieldedWalletProblem.unreadable)
                return
            }
            waiting.removeFirst().answer.resume(throwing: failure)
        default:
            stop(with: ShieldedWalletProblem.unreadable)
        }
    }

    private func stop(with error: any Error) {
        guard isRunning else { return }
        isRunning = false
        stoppedWith = error
        if process.isRunning { process.terminate() }
        // The engine is gone either way; a failed close leaves nothing to undo.
        try? input.close()
        tunnel?.stop()
        let unanswered = waiting
        waiting = []
        for request in unanswered { request.answer.resume(throwing: error) }
    }

    private func decode<Answer: Decodable>(_ type: Answer.Type, from data: Data) throws -> Answer {
        do { return try JSONDecoder().decode(type, from: data) } catch { throw ShieldedWalletProblem.unreadable }
    }
}
#endif
