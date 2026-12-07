import CloakHost
import Foundation

public enum PayLimit {
    public static let hold = Duration.seconds(180)
    public static let answer = Duration.seconds(600)
    public static let read = Duration.seconds(60)
    public static let approve = Duration.seconds(660)
}

public enum Payment: Sendable, Equatable { case zkapi, tempo, venice }

public typealias PayLine = @Sendable (Pay.Ask, Data) async throws -> AsyncThrowingStream<Pay.Event, any Error>

public enum PayFrame {
    public struct Request: Codable, Sendable, Equatable { public let identity, body: String }
    public struct Call: Codable, Sendable, Equatable { public let method, path, body: String }
    public struct View: Codable, Sendable, Equatable { public let chain: Bool }
    public struct Held: Codable, Sendable, Equatable { public let held: Bool }
    public struct Answer: Codable, Sendable, Equatable { public let status: Int; public let body: String }
}

public struct PayStop: Error, Sendable, Equatable {
    public enum Code: String, Sendable {
        case unreachable, noDeposit, withdrawing, busy, modelUnavailable, depositTooLow, torDown
        case refused, providerFailed, answerRefused, heldTooLong, timedOut, ended, cancelled, failed
    }

    public let code: Code
    public let detail: String

    public init(_ code: Code, _ detail: String) { self.code = code; self.detail = detail }

    init(status: Int, body: String) {
        struct Wrapped: Decodable { struct Inner: Decodable { let code: String? }; let error: Inner }
        let code = (try? JSONDecoder().decode(Wrapped.self, from: Data(body.utf8)))?.error.code ?? ""
        let mapped: Code = switch code {
        case "funding_required": .noDeposit
        case "withdrawal_pending": .withdrawing
        case "busy", "wallet_conflict": .busy
        case "invalid_model": .modelUnavailable
        case "model_budget_unavailable": .depositTooLow
        case "anonymous_access_failed", "model_policy_unavailable": .torDown
        case "invalid_request_error", "invalid_body", "invalid_frame": .refused
        case "upstream_error", "invalid_upstream_response", "stream_unavailable": .providerFailed
        case "request_cancelled": .cancelled
        default: .failed
        }
        self.init(mapped, "status \(status), code \(code.isEmpty ? "none" : code)")
    }
}

public struct DepositView: Decodable, Sendable, Equatable {
    public let wallet: Wallet
    public let chain: Chain?

    public struct Wallet: Decodable, Sendable, Equatable {
        public let hasNote, pendingRequest: Bool
        public let note: Note?
        public struct Note: Decodable, Sendable, Equatable { public let noteId: UInt32; public let expiryTs: UInt64 }
    }

    public struct Chain: Decodable, Sendable, Equatable {
        public let block, time: UInt64
        public let paused: Bool
        public let balanceWei: String
        public let note: Note?
        public struct Note: Decodable, Sendable, Equatable { public let status: String; public let expiryTs: UInt64 }
    }
}

public struct FundingStatus: Decodable, Sendable, Equatable {
    public let address: String
    public let chainId: UInt64
    public let ethBalance: String
    public let amount: UInt64?
    public let phase: String
    public let depositStage, transactionHash: String?
}

public struct WithdrawalStatus: Decodable, Sendable, Equatable {
    public let ethBalance: String
    public let privateBalance: UInt64
    public let destination: String?
    public let noteId: UInt64?
    public let phase: String
    public let transactionHash: String?
}

public struct WithdrawalFeeEstimate: Decodable, Sendable, Equatable {
    public let balanceWei: String
    public let gasLimit: UInt64
    public let expectedFeeWei, requiredFeeWei, feeReserveWei, shortfallWei: String
}

public struct ReturnStatus: Decodable, Sendable, Equatable {
    public let ethBalance, phase: String
    public let destination, transactionHash: String?
}

public struct PayQuote: Decodable, Sendable, Equatable {
    public let inputMicroUsd: UInt64?
    public let id, kind: String
    public let amount: UInt64
    public let destination: String?
    public let noteId: UInt64?
    public let principalWei, requiredFeeWei, requiredTotalWei, shortfallWei: String
    public let expiresAt: Int64

    public var expires: Date { Date(timeIntervalSince1970: Double(expiresAt) / 1000) }
    public func expired(at now: Date) -> Bool { expires <= now }

    public func dollars(wei: String) -> Decimal? {
        let plain = Locale(identifier: "en_US_POSIX")
        guard let asked = inputMicroUsd, let principal = Decimal(string: principalWei, locale: plain),
              principal > 0, let wei = Decimal(string: wei, locale: plain) else { return nil }
        return Decimal(asked) / 1_000_000 * wei / principal
    }
}

public struct PayModel: Decodable, Sendable, Equatable, Identifiable {
    public let id: String
    public let cap: UInt64
    enum CodingKeys: String, CodingKey { case id; case cap = "oaRequestLimitMicroUsd" }
}

public struct PayPrice: Decodable, Sendable, Equatable {
    public let id, prompt, completion: String
    public var perMillion: (input: Decimal, output: Decimal)? {
        let plain = Locale(identifier: "en_US_POSIX")
        guard let input = Decimal(string: prompt, locale: plain), input >= 0,
              let output = Decimal(string: completion, locale: plain), output >= 0 else { return nil }
        return (input * 1_000_000, output * 1_000_000)
    }
}

extension JSONDecoder {
    static let pay: JSONDecoder = {
        let decoder = JSONDecoder(); decoder.keyDecodingStrategy = .convertFromSnakeCase; return decoder
    }()
}
