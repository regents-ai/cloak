import Foundation

/// Managed child process with graceful exit wait and SIGKILL fallback after `exitLimit`.
final class Child: Sendable {
    static let exitLimit: Duration = .seconds(10)
    let process: Process
    private let exit: Task<Void, Never>

    init(_ process: Process, exited: @escaping @Sendable (Process) -> Void) throws {
        let (exits, ended) = AsyncStream.makeStream(of: Never.self)
        process.terminationHandler = { p in exited(p); ended.finish() }
        try process.run()
        self.process = process
        exit = Task { for await _ in exits {} }
    }

    var command: [String] { [process.executableURL!.path] + process.arguments! }

    func exited() async -> Termination {
        await exit.value
        return Termination(status: process.terminationStatus, signalled: process.terminationReason == .uncaughtSignal)
    }

    func stopped(_ name: String) async {
        let exit = self.exit, process = self.process
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await exit.value }
            group.addTask {
                guard (try? await Task.sleep(for: Self.exitLimit)) != nil, process.isRunning else { return }
                log("\(name) did not exit within \(Self.exitLimit.components.seconds) seconds of being stopped; killed it")
                kill(process.processIdentifier, SIGKILL)
            }
            await group.next(); group.cancelAll()
        }
    }
}

public struct Termination: Sendable, Equatable, CustomStringConvertible {
    public let status: Int32; public let signalled: Bool
    public init(status: Int32, signalled: Bool) { self.status = status; self.signalled = signalled }
    public var description: String { signalled ? "signal \(status)" : "exit status \(status)" }
}

func onThread<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
    try await withCheckedThrowingContinuation { cont in
        DispatchQueue.global().async { cont.resume(with: Result { try work() }) }
    }
}
