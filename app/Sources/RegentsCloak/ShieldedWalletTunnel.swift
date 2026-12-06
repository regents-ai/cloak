#if CLOAK_SHIELDED_WALLET_DEV
import Foundation
import Network

/// The engine's one way out. Its sandbox denies every network but this
/// loopback port, so each HTTPS connection it makes asks the tunnel with
/// `CONNECT host:443`, and only the selected network's hosts get through.
/// Bytes pass untouched: TLS runs between the engine and the host.
final class ShieldedWalletTunnel: Sendable {
    let port: UInt16
    private let listener: NWListener

    private static let queue = DispatchQueue(label: "sh.regents.cloak.shielded-wallet.tunnel")
    /// Longer than any CONNECT request with its headers.
    private static let headLimit = 8192

    private init(port: UInt16, listener: NWListener) {
        self.port = port
        self.listener = listener
    }

    static func start(allowing hosts: Set<String>) async throws -> ShieldedWalletTunnel {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        let listener: NWListener
        do { listener = try NWListener(using: parameters) } catch { throw ShieldedWalletProblem.tunnel }
        listener.newConnectionHandler = { client in
            client.start(queue: queue)
            readHead(of: client, buffered: Data(), allowing: hosts)
        }
        let port = try await withCheckedThrowingContinuation { (ready: CheckedContinuation<UInt16, any Error>) in
            // Once answered, the handler is dropped so it answers only once.
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    listener.stateUpdateHandler = nil
                    guard let port = listener.port?.rawValue else {
                        listener.cancel()
                        ready.resume(throwing: ShieldedWalletProblem.tunnel)
                        return
                    }
                    ready.resume(returning: port)
                case .failed, .waiting, .cancelled:
                    listener.stateUpdateHandler = nil
                    listener.cancel()
                    ready.resume(throwing: ShieldedWalletProblem.tunnel)
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }
        return ShieldedWalletTunnel(port: port, listener: listener)
    }

    /// Stops new connections. Open ones end when the engine stops.
    func stop() {
        listener.cancel()
    }

    private static func readHead(of client: NWConnection, buffered: Data, allowing hosts: Set<String>) {
        client.receive(minimumIncompleteLength: 1, maximumLength: headLimit - buffered.count) { content, _, isComplete, error in
            var buffered = buffered
            if let content { buffered.append(content) }
            if let end = buffered.range(of: Data("\r\n\r\n".utf8)) {
                guard let host = host(in: Data(buffered[..<end.lowerBound])), hosts.contains(host) else {
                    refuse(client)
                    return
                }
                connect(client, to: host, early: Data(buffered[end.upperBound...]))
            } else if error != nil || isComplete || buffered.count >= headLimit {
                refuse(client)
            } else {
                readHead(of: client, buffered: buffered, allowing: hosts)
            }
        }
    }

    /// The host of `CONNECT host:443 HTTP/1.1`, the one request the tunnel answers.
    private static func host(in head: Data) -> String? {
        guard let line = String(data: head, encoding: .utf8)?.components(separatedBy: "\r\n").first else { return nil }
        let parts = line.components(separatedBy: " ")
        guard parts.count == 3, parts[0] == "CONNECT", parts[2] == "HTTP/1.1", parts[1].hasSuffix(":443") else { return nil }
        return parts[1].dropLast(4).lowercased()
    }

    private static func refuse(_ client: NWConnection) {
        client.send(content: Data("HTTP/1.1 403 Forbidden\r\n\r\n".utf8), completion: .contentProcessed { _ in client.cancel() })
    }

    private static func connect(_ client: NWConnection, to host: String, early: Data) {
        let upstream = NWConnection(host: NWEndpoint.Host(host), port: 443, using: .tcp)
        upstream.stateUpdateHandler = { state in
            switch state {
            case .ready:
                let established = Data("HTTP/1.1 200 Connection established\r\n\r\n".utf8)
                client.send(content: established, isComplete: false, completion: .contentProcessed { error in
                    guard error == nil else {
                        close(client, upstream)
                        return
                    }
                    if !early.isEmpty {
                        upstream.send(content: early, isComplete: false, completion: .contentProcessed { _ in })
                    }
                    pump(from: client, to: upstream)
                    pump(from: upstream, to: client)
                })
            // A host that can't be reached now is closed, not waited for.
            case .failed, .waiting:
                close(client, upstream)
            default:
                break
            }
        }
        upstream.start(queue: queue)
    }

    /// Copies one side to the other, reading again only once the last bytes
    /// are sent. Either side closing or failing closes both.
    private static func pump(from source: NWConnection, to destination: NWConnection) {
        source.receive(minimumIncompleteLength: 1, maximumLength: 65536) { content, _, isComplete, error in
            guard error == nil, content != nil || isComplete else {
                close(source, destination)
                return
            }
            destination.send(
                content: content, contentContext: isComplete ? .finalMessage : .defaultMessage, isComplete: isComplete,
                completion: .contentProcessed { error in
                    if error != nil || isComplete {
                        close(source, destination)
                    } else {
                        pump(from: source, to: destination)
                    }
                })
        }
    }

    /// Cancels both connections and drops the upstream's state handler, which
    /// holds both.
    private static func close(_ first: NWConnection, _ second: NWConnection) {
        for connection in [first, second] {
            connection.stateUpdateHandler = nil
            connection.cancel()
        }
    }
}
#endif
