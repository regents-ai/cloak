import CloakControl
import CloakFFI
import Foundation
import Security

/// Rust constructs and checks the exact transfer. Only the final signing call needs Keychain access.
package enum BoundlessPayment {
    /// Default per-request cap (1 USDC) when Spend Guard and per-app limits are not set.
    package static let defaultPerRequest: UInt64 = 1_000_000
    /// Protocol-level per-request sanity guard ($1,000), matching Rust `PROTOCOL_MAX_MICRO_USD`.
    /// User and app caps come from `SpendPolicy.perCallLimitMicroUSD` and per-app limits.
    package static let maxPerRequest: UInt64 = 1_000_000_000

    package struct Envelope: Codable, Sendable {
        package let attemptId, caller, model, payer, network, transport, policyRevision: String
        package let capMicroUsd: UInt64
        package let agent: Bool
        package init(attempt: UUID, caller: String, model: String, payer: String, network: String,
                     tor: Bool, policy: String, cap: UInt64, agent: Bool = false) {
            self.agent = agent
            attemptId = attempt.uuidString
            self.caller = caller
            self.model = model
            self.payer = payer
            self.network = network
            transport = tor ? "tor" : "direct"
            policyRevision = policy
            capMicroUsd = cap
        }
    }

    package struct Quote: Encodable, Sendable {
        let body: String
        package let envelope: Envelope
        let requestHash, required, challengeBody, reservationId: String
        let reservedMicroUsd: UInt64
    }

    package struct Approval: Codable, Sendable {
        package let amountMicroUsd: UInt64
        package let payTo, asset, nonce: String
        package let validAfter, validBefore: UInt64
        package let approvalHash: String
    }

    package struct Approved: Encodable, Sendable {
        package let quote: Quote
        package let approval: Approval

        package func revalidate() throws {
            let valid: Bool = try CloakFFI.invoke("boundless.validate", params: self)
            if !valid { throw Failure("The quote changed. Get a fresh quote to continue.") }
        }
    }

    package struct Response: Decodable, Sendable {
        package let transaction: String
        package let success: Bool
        package let amountMicroUsd: UInt64?
    }

    package struct Refund: Codable, Equatable, Sendable {
        package let transaction: String?
        package let amountMicroUsd, chargedMicroUsd: UInt64
    }

    package struct Failure: LocalizedError, Sendable {
        package let message: String
        package init(_ message: String) { self.message = message }
        package var errorDescription: String? { message }
    }

    package struct Prepared: Sendable {
        let body: String, requestHash: String
        let envelope: Envelope
        package init(_ bytes: Data, envelope: Envelope) throws {
            struct Input: Encodable {
                let body: String
                let envelope: Envelope
            }
            struct Result: Decodable { let body, requestHash: String }
            guard let text = String(data: bytes, encoding: .utf8) else { throw Failure("Check the message format.") }
            let result: Result = try CloakFFI.invoke("boundless.prepare", params: Input(body: text, envelope: envelope))
            guard result.body.utf8.elementsEqual(bytes) else { throw Failure("The message changed before review.") }
            self.body = result.body
            self.requestHash = result.requestHash
            self.envelope = envelope
        }

        package func review(header: String, challenge: Data, reservation: UUID, reserved: UInt64) throws -> Approved {
            guard let reply = String(data: challenge, encoding: .utf8) else { throw Failure("Couldn’t read the Boundless quote.") }
            let quote = Quote(body: body, envelope: envelope, requestHash: requestHash, required: header,
                              challengeBody: reply, reservationId: reservation.uuidString, reservedMicroUsd: reserved)
            return try Approved(quote: quote, approval: CloakFFI.invoke("boundless.quote", params: quote))
        }
    }

    package static func response(
        _ header: String,
        payer: String,
        network: String,
        amount: UInt64,
        cap: UInt64? = nil
    ) throws -> Response {
        struct Input: Encodable {
            let header, payer, network: String
            let amountMicroUsd: UInt64
            let capMicroUsd: UInt64?
        }
        return try CloakFFI.invoke("boundless.response", params: Input(
            header: header, payer: payer, network: network, amountMicroUsd: amount, capMicroUsd: cap
        ))
    }

    package static func refund(_ line: String, amount: UInt64, cap: UInt64? = nil) throws -> Refund {
        struct Input: Encodable {
            let line: String
            let amountMicroUsd: UInt64
            let capMicroUsd: UInt64?
        }
        return try CloakFFI.invoke("boundless.refund", params: Input(
            line: line, amountMicroUsd: amount, capMicroUsd: cap
        ))
    }

    @concurrent package static func address() async throws -> String? {
        return try await WalletKeychain.storage.address(interactive: false)
    }

    @concurrent package static func sign(_ reviewed: Approved, interactive: Bool = false) async throws -> String {
        try Task.checkCancellation()
        try reviewed.revalidate()
        var key: Data
        do { key = try WalletKeychain.storage.key(interactive: interactive) }
        catch { throw Failure(keychainMessage(for: error, interactive: interactive)) }
        defer { Places.zeroize(&key) }
        try Task.checkCancellation()
        return try CloakFFI.signBoundless(reviewed, key: key)
    }

    private static func keychainMessage(for error: Keychain.Failure, interactive: Bool) -> String {
        switch error.status {
        case errSecUserCanceled:
            return "Keychain access was cancelled. No payment sent."
        case errSecItemNotFound:
            return "Boundless wallet key not found in Keychain. Open Cloud → Boundless to check your wallet. No payment sent."
        case errSecInteractionNotAllowed, errSecAuthFailed:
            if interactive {
                return "macOS Keychain blocked wallet access for this app. Choose Always Allow when prompted, "
                    + "or allow access in Keychain Access. No payment sent."
            }
            return "This build needs Keychain permission for the wallet. Pay once in Cloak to allow access, "
                + "or open the Cloak app that created this wallet. No payment sent."
        default:
            return "Couldn’t read the Boundless wallet key from Keychain. Open Cloud → Boundless to check your wallet. No payment sent."
        }
    }
}
