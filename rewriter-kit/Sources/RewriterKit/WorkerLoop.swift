import Foundation

/// Shared CLI argument parsing, SHA-256 pin verification, and `Frames.incoming()`
/// event loop for Cloak's sandboxed local workers (`cloak-rewriter-llama`,
/// `cloak-worker-vmlx`, and `cloak-worker-nano`).
public enum WorkerBootstrap {
    public struct Options: Sendable {
        public let name: String
        public let directory: URL
        public let lora: URL?
        public let pin: ModelPin
    }

    public static func initialize(
        usage: String,
        allowLora: Bool = false,
        validatePin: ((ModelPin) -> String?)? = nil
    ) -> Options {
        Frames.claimOutput()
        signal(SIGPIPE, SIG_IGN)

        let allowedFlags = allowLora ? ["--name", "--dir", "--lora"] : ["--name", "--dir"]
        var arguments = [String: String]()
        var rest = CommandLine.arguments.dropFirst()
        while let flag = rest.popFirst() {
            guard allowedFlags.contains(flag), arguments[flag] == nil, let value = rest.popFirst() else {
                stop(usage)
            }
            arguments[flag] = value
        }
        guard let name = arguments["--name"], let dir = arguments["--dir"] else {
            stop(usage)
        }
        let directory = URL(filePath: dir, directoryHint: .isDirectory)
        let lora = arguments["--lora"].map { URL(filePath: $0, directoryHint: .notDirectory) }

        let pin: ModelPin
        do {
            pin = try ModelPin.load(name: name)
        } catch {
            stop("cannot load \(name): \(error)")
        }
        if let reason = validatePin?(pin) {
            stop(reason)
        }
        do {
            try pin.verify(directory: directory)
            if let lora {
                try pin.verifyLora(file: lora)
            }
        } catch {
            stop("cannot load \(name): \(error)", status: 3)
        }
        return Options(name: name, directory: directory, lora: lora, pin: pin)
    }

    public static func runLoop(
        receive: @Sendable (Frames.Incoming) throws -> Void,
        finish: @Sendable () async -> Void
    ) async {
        guard Frames.ready() else {
            await finish()
            stop("supervisor channel closed")
        }
        do {
            for try await frame in Frames.incoming() {
                try receive(frame)
            }
            await finish()
        } catch {
            await finish()
            stop("\(error)")
        }
    }
}
