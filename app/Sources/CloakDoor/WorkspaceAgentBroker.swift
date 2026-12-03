import Foundation
import Network

/// A fresh loopback endpoint for one confined helper. It exposes no general-purpose proxy.
@MainActor
public final class WorkspaceAgentBroker {
    private let listener: NWListener
    private let queue = DispatchQueue(label: "sh.regents.cloak.workspace-agent")
    public let pass = UUID().uuidString + UUID().uuidString
    private var pending: CheckedContinuation<UInt16, any Error>?
    private var connections: [UUID: (NWConnection, Task<Void, Never>)] = [:]
    private var closed = false
    private var turns = 0
    public private(set) var readSources = false
    public private(set) var failure: String?
    private let check: @MainActor () throws -> Void
    private let passages: @MainActor () async throws -> Data
    private let complete: @MainActor (Data) async throws -> Data
    public var onFailure: (@MainActor () -> Void)?

    public init(check: @escaping @MainActor () throws -> Void, passages: @escaping @MainActor () async throws -> Data,
                complete: @escaping @MainActor (Data) async throws -> Data) throws {
        self.check = check
        self.passages = passages
        self.complete = complete
        let params = NWParameters.tcp
        params.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        params.acceptLocalOnly = true
        listener = try NWListener(using: params)
    }

    public func start() async throws -> UInt16 {
        try check()
        return try await withCheckedThrowingContinuation { continuation in
            pending = continuation
            listener.stateUpdateHandler = { [weak self] state in Task { @MainActor in
                guard let self, let waiting = self.pending else { return }
                switch state {
                case .ready where self.listener.port != nil:
                    self.pending = nil
                    waiting.resume(returning: self.listener.port!.rawValue)
                case .failed, .cancelled:
                    self.pending = nil
                    waiting.resume(throwing: CocoaError(.userCancelled))
                default: break
                }
            }}
            listener.newConnectionHandler = { [weak self] link in Task { @MainActor in
                guard let self, !self.closed, self.connections.count < 8 else { link.cancel(); return }
                link.start(queue: self.queue)
                let id = UUID()
                let task = Task { await self.serve(link); link.cancel(); self.connections[id] = nil }
                self.connections[id] = (link,task)
            }}
            listener.start(queue: queue)
        }
    }

    private func serve(_ link: NWConnection) async {
        var authorized = false
        do {
            let (head, after) = try await HTTPRequest.head(link)
            guard head.method == "POST", head.headers["x-workspace-pass"] == pass, head.headers["origin"] == nil,
                  !closed else { throw Failure.pass }
            authorized = true
            try check()
            let bytes = try await head.body(after: after, from: link)
            try check()
            let answer: HTTPResponse
            switch head.path {
            case "/passages":
                let data = try await passages()
                try check()
                readSources = true
                answer = HTTPResponse(status: 200, type: "text/plain; charset=utf-8", body: data)
            case "/v1/messages":
                guard turns < 8 else { throw Failure.invalid("The agent reached the local step limit.") }
                turns += 1
                let query = try Anthropic.translateRequest(bytes)
                let completion = try await complete(Data(query.openAIBytes))
                try check()
                answer = try Anthropic.answer(completion, requestedModel: query.requestedModel, streaming: query.streaming)
            default: throw Failure.invalid("Unsupported workspace operation.")
            }
            try check()
            await link.write(answer.bytes, final: true)
        } catch {
            if authorized && !closed {
                failure = (error as? Failure)?.message ?? error.localizedDescription
                onFailure?()
            }
            await link.write(Failure.pass.anthropicResponse.bytes, final: true)
        }
    }

    public func stop() {
        closed = true
        pending?.resume(throwing: CancellationError())
        pending = nil
        listener.cancel()
        for (link,task) in connections.values { task.cancel(); link.cancel() }
        connections.removeAll()
    }
}
