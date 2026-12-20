import CloakHost
import Foundation

public struct BoundlessTransfer: Codable, Equatable, Sendable {
    public let transaction: String
    public let blockHash: String
    public let blockNumber: UInt64
    public let logIndex: UInt64
    public let finalized: Bool
}

/// The caller binds both connections to the reviewed route for the entire attempt.
public struct BoundlessTransport: Sendable {
    public let network: String
    package static func host(for network: String) -> String? {
        switch network {
        case "eip155:8453": "api.inference.boundless.network"
        #if BOUNDLESS_PREVIEW
        case "eip155:84532": "api.staging.inference.boundless.network"
        #endif
        default: nil
        }
    }

    private var baseURL: String {
        get throws {
            guard let host = Self.host(for: network) else {
                throw RemoteStop(code: .failed, detail: "This build does not support that Boundless network.")
            }
            return "https://\(host)/x402/v1"
        }
    }

    private let identity: String
    private let stream: @Sendable (Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error>
    private let exchange: Exchange

    public init(
        network: String,
        identity: String,
        stream: @escaping @Sendable (Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error>,
        exchange: @escaping Exchange
    ) {
        self.network = network
        self.identity = identity
        self.stream = stream
        self.exchange = exchange
    }

    public func models() async throws -> SurplusResponse {
        try await request(body: nil, paymentSignature: nil)
    }

    public func chat(body: Data, paymentSignature: String? = nil) async throws -> SurplusResponse {
        guard let text = String(data: body, encoding: .utf8), text.utf8.elementsEqual(body) else {
            throw RemoteStop(code: .failed, detail: "The approved request could not be read.")
        }
        return try await request(body: text, paymentSignature: paymentSignature)
    }

    private func request(body: String?, paymentSignature: String?) async throws -> SurplusResponse {
        var headers = ["accept": "application/json"]
        if body != nil {
            headers["content-type"] = "application/json"
            headers["accept"] = "text/event-stream, application/json"
            headers["payment-signature"] = paymentSignature
        }
        var frame: [String: Any] = [
            "op": "provider_proxy", "provider": "boundless_x402", "identity": identity,
            "method": body == nil ? "GET" : "POST", "headers": headers,
            "url": try baseURL + (body == nil ? "/models" : "/chat/completions")
        ]
        frame["body"] = body
        let line = try JSONSerialization.data(withJSONObject: frame, options: .withoutEscapingSlashes)
        try Task.checkCancellation()
        let (status, responseHeaders, chunks) = try await Remote.streamHTTP(
            line: line, stream: stream, makeError: VeniceUnreachable.init(sent:)
        )
        return SurplusResponse(status: status, headers: responseHeaders, body: chunks)
    }

    package struct Funds: Decodable, Sendable {
        package let balance, block: UInt64
    }

    package func balance(payer: String) async throws -> Funds {
        try await read { ["kind": "balance", "payer": payer] }
    }

    public struct DebitEvidence: Decodable, Equatable, Sendable {
        public let transfer: BoundlessTransfer?
        public let authorizationUsed: Bool?
    }

    public func debit(
        transaction: String?, payer: String, payee: String, amount: UInt64, nonce: String, fromBlock: UInt64?
    ) async throws -> BoundlessTransfer? {
        try await debitEvidence(
            transaction: transaction, payer: payer, payee: payee, amount: amount, nonce: nonce, fromBlock: fromBlock
        ).transfer
    }

    public func debitEvidence(
        transaction: String?, payer: String, payee: String, amount: UInt64, nonce: String, fromBlock: UInt64?
    ) async throws -> DebitEvidence {
        try await read {
            var query: [String: Any] = [
                "kind": "debit", "payer": payer, "payee": payee, "amount": amount, "nonce": nonce
            ]
            query["transaction"] = transaction
            query["fromBlock"] = fromBlock
            return query
        }
    }

    public func refund(
        transaction: String, payer: String, source: String, amount: UInt64
    ) async throws -> BoundlessTransfer? {
        let result: DebitEvidence = try await read {
            ["kind": "refund", "transaction": transaction, "payer": payer, "source": source, "amount": amount]
        }
        return result.transfer
    }

    public func unusedAfterExpiry(payer: String, nonce: String, validBefore: UInt64) async throws -> Bool {
        struct Expiry: Decodable { let unusedAfterExpiry: Bool }
        let result: Expiry = try await read {
            ["kind": "expiry", "payer": payer, "nonce": nonce, "validBefore": validBefore]
        }
        return result.unusedAfterExpiry
    }

    private func read<T: Decodable>(_ query: @escaping @Sendable () -> [String: Any]) async throws -> T {
        try Task.checkCancellation()
        _ = try baseURL
        return try await Remote.run(exchange) { [network] in
            ["op": "boundless_read", "network": network, "query": query()]
        }
    }
}
