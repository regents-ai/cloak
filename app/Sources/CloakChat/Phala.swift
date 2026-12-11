import Foundation

/// The helper's proof that Phala's gateway passed its hardware check: the
/// workload keyset, the TLS key it serves, and the public code it runs.
public struct PhalaProof: Codable, Sendable, Equatable {
    public let passedAt: Date, keysetDigest: String, notAfter: Date, tlsKeySha256: String, appId: String, composeSha256: String, repoUrl: String, repoCommit: String
    public let tlsProtocol: String?, tlsCipherSuite: String?, tlsKeyExchange: String?
    public var commit: String { String(repoCommit.prefix(7)) }
    public var tlsKeyPrint: String { String(tlsKeySha256.prefix(16)) }
}

public struct PhalaUpstream: Codable, Sendable, Equatable { public let sessionId: String, modelId: String, host: String, teeSource: String }

/// Phala's signed receipt for one reply, checked by the helper before the reply is handed back.
public struct PhalaReceipt: Codable, Sendable, Equatable {
    public let id: String, servedAt: Date, keyId: String, requestSha256: String, responseSha256: String, upstream: [PhalaUpstream]
}

public struct PhalaEvidence: Codable, Sendable, Equatable {
    public let proof: PhalaProof, receipt: PhalaReceipt
    public init(proof: PhalaProof, receipt: PhalaReceipt) { self.proof = proof; self.receipt = receipt }
}

public struct PhalaModel: Decodable, Identifiable, Equatable, Hashable, Sendable {
    public static let defaultID = "qwen/qwen3.8-27b"
    public let id: String, name: String, contextLength: Int?, inputPerMillion: Decimal?, outputPerMillion: Decimal?
    public var isUncensored: Bool { id.contains("uncensored") }

    public init(id: String, name: String, contextLength: Int? = nil, inputPerMillion: Decimal? = nil, outputPerMillion: Decimal? = nil) {
        self.id = id; self.name = name; self.contextLength = contextLength; self.inputPerMillion = inputPerMillion; self.outputPerMillion = outputPerMillion
    }

    private enum CodingKeys: String, CodingKey { case id, name, contextLength, pricing }
    private struct Pricing: Decodable { let prompt: String?, completion: String? }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self), pricing = try c.decodeIfPresent(Pricing.self, forKey: .pricing)
        let perMillion = { (perToken: String?) in perToken.flatMap { Decimal(string: $0) }.map { $0 * 1_000_000 } }
        id = try c.decode(String.self, forKey: .id); name = try c.decodeIfPresent(String.self, forKey: .name) ?? id
        contextLength = try c.decodeIfPresent(Int.self, forKey: .contextLength)
        inputPerMillion = perMillion(pricing?.prompt); outputPerMillion = perMillion(pricing?.completion)
    }

    /// The OpenAI-style model list Connected Apps read, prices per million tokens.
    public static func openAIModelsJSON(for models: [PhalaModel]) throws -> Data {
        let items: [[String: Any]] = models.map { m in
            var e: [String: Any] = ["id": m.id, "object": "model", "owned_by": "phala", "name": m.name]
            if let ctx = m.contextLength { e["context_length"] = ctx }
            if let i = m.inputPerMillion, let o = m.outputPerMillion { e["pricing"] = ["input": NSDecimalNumber(decimal: i), "output": NSDecimalNumber(decimal: o)] }
            return e
        }
        return try JSONSerialization.data(withJSONObject: ["object": "list", "data": items], options: [.withoutEscapingSlashes])
    }
}

/// Phala runs through the same pinned helper as NEAR AI: one process, one line out, one line back.
extension Near {
    public func phalaModels(route: NearRoute) throws(NearStop) -> [PhalaModel] {
        let line = try exchange(asking: false) { ["request": "phala_models", "route": route.line] }
        switch try decoded(line, asking: false) as PhalaAnswer {
        case .models(let models):
            guard !models.isEmpty else { throw NearStop(kind: .fetch, sent: false, text: "Phala lists no hardware-checked chat models") }
            return models
        case .stopped(let s): throw s
        case .passed, .replied: throw NearStop(kind: .helper, sent: false, text: "the helper answered a Phala models request unexpectedly")
        }
    }

    public func phalaCheck(route: NearRoute, proofAge: ProofFreshness) throws(NearStop) -> PhalaProof {
        let line = try exchange(asking: false) { ["request": "phala_check", "route": route.line, "proof_age": proofAge.rawValue] }
        switch try decoded(line, asking: false) as PhalaAnswer {
        case .passed(let proof): return proof
        case .stopped(let s): throw s
        case .models, .replied: throw NearStop(kind: .helper, sent: false, text: "the helper answered a Phala check unexpectedly")
        }
    }

    /// Sends one chat request. A reply comes back only with a receipt that read; otherwise the stop says the message was sent.
    public func phalaAsk(route: NearRoute, proofAge: ProofFreshness, key: Key, body: Data) throws(NearStop) -> (reply: Data, proof: PhalaProof, receipt: PhalaReceipt) {
        guard let payload = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else { throw NearStop(kind: .request, sent: false, text: "request body did not read as JSON") }
        let line = try exchange(asking: true) { () throws(NearStop) in
            let secret: String; do { secret = try key() } catch { throw NearStop(kind: .key, sent: false, text: "\(error)") }
            return ["request": "phala_ask", "route": route.line, "proof_age": proofAge.rawValue, "key": secret, "body": payload]
        }
        switch try decoded(line, asking: true) as PhalaAnswer {
        case .replied(let proof, let receipt?):
            guard let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any], let reply = obj["reply"] as? [String: Any],
                  let completion = try? JSONSerialization.data(withJSONObject: reply, options: [.withoutEscapingSlashes]) else { throw NearStop(kind: .helper, sent: true, text: "the helper's reply did not read") }
            return (completion, proof, receipt)
        case .replied(_, nil):
            throw NearStop(kind: .receipt, sent: true, text: "the reply is withheld because Phala's receipt did not read; the message was already sent and may have been charged")
        case .stopped(let s): throw s
        case .models, .passed: throw NearStop(kind: .helper, sent: true, text: "the helper answered a Phala ask unexpectedly")
        }
    }
}

private enum PhalaAnswer: Decodable {
    case models([PhalaModel]), passed(PhalaProof), replied(PhalaProof, PhalaReceipt?), stopped(NearStop)
    private struct List: Decodable { let data: [PhalaModel] }
    private enum CodingKeys: String, CodingKey { case answer, sent, models, proof, receipt, stop, code, text }
    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .answer) {
        case "models": self = .models(try c.decode(List.self, forKey: .models).data)
        case "passed": self = .passed(try c.decode(PhalaProof.self, forKey: .proof))
        case "replied": self = .replied(try c.decode(PhalaProof.self, forKey: .proof), try? c.decode(PhalaReceipt.self, forKey: .receipt))
        case "stopped": self = .stopped(NearStop(kind: try c.decode(NearStop.Kind.self, forKey: .stop), code: try c.decodeIfPresent(Int.self, forKey: .code), sent: try c.decode(Bool.self, forKey: .sent), text: try c.decode(String.self, forKey: .text)))
        default: throw DecodingError.dataCorruptedError(forKey: .answer, in: c, debugDescription: "not an answer")
        }
    }
}
