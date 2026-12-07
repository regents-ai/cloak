import Foundation

public struct VeniceSigner: Sendable {
    public let address: String
    public let personal: @Sendable (_ message: String) async throws -> String
    public let typed: @Sendable (_ typedData: Data) async throws -> String

    public init(
        address: String,
        personal: @escaping @Sendable (_ message: String) async throws -> String,
        typed: @escaping @Sendable (_ typedData: Data) async throws -> String
    ) {
        self.address = address; self.personal = personal; self.typed = typed
    }
}

public struct VeniceTopUpTerms: Sendable, Equatable {
    public let payTo: String
    public let least: Amount
    public let timeout: Int
    let name, version: String
}

public struct VeniceTopUp: Sendable, Equatable {
    public let credited, balance: Decimal
}

public struct VeniceTopUpGuard: Codable, Equatable, Sendable {
    public let address: String?
    public let amount: Amount
    public let beforeUsdc: Amount?
    public let beforeCredit: Decimal?
    public let expiresAt: Date
    public var checkedUnchanged: Bool

    public static let expiryMargin: TimeInterval = 30
    public static let defaultTimeoutSeconds: Int = 600

    public init(address: String? = nil, amount: Amount, beforeUsdc: Amount?, beforeCredit: Decimal?, submittedAt: Date, timeoutSeconds: Int?) {
        self.address = address; self.amount = amount; self.beforeUsdc = beforeUsdc; self.beforeCredit = beforeCredit
        self.expiresAt = submittedAt.addingTimeInterval(TimeInterval(max(timeoutSeconds ?? Self.defaultTimeoutSeconds, 60)) + Self.expiryMargin)
        self.checkedUnchanged = false
    }

    public enum Resolution: Equatable, Sendable { case settled, expiredUnchanged, stillPending }

    public func evaluate(usdc: Amount, credit: Decimal?, now: Date) -> Resolution {
        let usdcDropped = beforeUsdc.map { $0.units >= usdc.units && ($0.units - usdc.units) >= amount.units } ?? false
        let creditIncreased = (credit != nil && beforeCredit != nil) ? ((credit! - beforeCredit!) >= amount.dollars) : false
        if usdcDropped || creditIncreased { return .settled }
        return now >= expiresAt ? .expiredUnchanged : .stillPending
    }
}

struct VeniceTransfer: Sendable, Equatable {
    let from, to: String
    let value: Amount
    let validAfter, validBefore: Int
    let nonce: String

    fileprivate var fields: JSON {
        .object([
            ("from", .text(from)), ("to", .text(to)), ("value", .text(String(value.units))),
            ("validAfter", .text(String(validAfter))), ("validBefore", .text(String(validBefore))), ("nonce", .text(nonce)),
        ])
    }
}

enum VeniceWallet {
    static let domain = "api.venice.ai"
    static let statement = "Sign in to Venice AI"
    static let usdc = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"
    static let usdcName = "USD Coin"
    static let usdcVersion = "2"

    static func message(address: String, uri: String, nonce: String, issued: String, expires: String) -> String {
        """
        \(domain) wants you to sign in with your Ethereum account:
        \(address)

        \(statement)

        URI: \(uri)
        Version: 1
        Chain ID: 8453
        Nonce: \(nonce)
        Issued At: \(issued)
        Expiration Time: \(expires)
        """
    }

    static func header(address: String, uri: String, nonce: String, issued: String, expires: String, signature: String) -> String {
        let fields: JSON = .object([
            ("domain", .text(domain)), ("address", .text(address)), ("statement", .text(statement)), ("uri", .text(uri)),
            ("version", .text("1")), ("nonce", .text(nonce)), ("issuedAt", .text(issued)), ("expirationTime", .text(expires)),
            ("chainId", .text("eip155:8453")), ("type", .text("eip191")), ("signature", .text(signature)),
        ])
        return Data(fields.encoded.utf8).base64EncodedString()
    }

    static func signIn(for url: URL, signer: VeniceSigner, now: Date, nonce: String) async throws(VeniceStop) -> String {
        let time = Date.ISO8601FormatStyle(includingFractionalSeconds: true)
        let issued = time.format(now), expires = time.format(now.addingTimeInterval(300)), uri = url.absoluteString
        let signature: String
        do { signature = try await signer.personal(message(address: signer.address, uri: uri, nonce: nonce, issued: issued, expires: expires)) }
        catch { throw VeniceStop(.signing, sent: false, "the signer did not sign the sign-in") }
        return header(address: signer.address, uri: uri, nonce: nonce, issued: issued, expires: expires, signature: signature)
    }

    static func authorization(_ transfer: VeniceTransfer, terms: VeniceTopUpTerms) -> Data {
        func field(_ name: String, _ type: String) -> JSON { .object([("name", .text(name)), ("type", .text(type))]) }
        let data: JSON = .object([
            ("types", .object([
                ("EIP712Domain", .list([field("name", "string"), field("version", "string"), field("chainId", "uint256"), field("verifyingContract", "address")])),
                ("TransferWithAuthorization", .list([
                    field("from", "address"), field("to", "address"), field("value", "uint256"),
                    field("validAfter", "uint256"), field("validBefore", "uint256"), field("nonce", "bytes32"),
                ])),
            ])),
            ("primaryType", .text("TransferWithAuthorization")),
            ("domain", .object([("name", .text(terms.name)), ("version", .text(terms.version)), ("chainId", .number(8453)), ("verifyingContract", .text(usdc))])),
            ("message", transfer.fields),
        ])
        return Data(data.encoded.utf8)
    }

    static func payment(_ transfer: VeniceTransfer, signature: String) -> String {
        let payment: JSON = .object([
            ("x402Version", .number(2)), ("scheme", .text("exact")), ("network", .text("base")),
            ("payload", .object([("signature", .text(signature)), ("authorization", transfer.fields)])),
        ])
        return Data(payment.encoded.utf8).base64EncodedString()
    }

    static func hex(_ bytes: [UInt8]) -> String { bytes.map { String(format: "%02x", $0) }.joined() }
}

extension Venice {
    public func topUpTerms() async throws(VeniceStop) -> VeniceTopUpTerms {
        let request = VeniceRequest(method: "POST", url: URL(string: Self.base + "x402/top-up")!, headers: [:], body: nil)
        let response = try await Self.carry(request, transport)
        let body = try await Self.whole(response)
        guard response.status == 402 else { throw VeniceStop.answered(response.status, body, auth: nil) }
        struct Entry: Decodable {
            struct Extra: Decodable { let name, version: String }
            let amount: Amount; let payTo: String; let maxTimeoutSeconds: Int; let extra: Extra
        }
        guard let challenge = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
              let accepts = challenge["accepts"] as? [[String: Any]]
        else { throw VeniceStop(.failed, sent: true, "Venice's terms did not read") }
        guard let base = accepts.first(where: {
                $0["scheme"] as? String == "exact" && $0["network"] as? String == "eip155:8453"
                    && ($0["asset"] as? String)?.lowercased() == VeniceWallet.usdc.lowercased()
            }),
            let entry = try? JSONDecoder().decode(Entry.self, from: JSONSerialization.data(withJSONObject: base)),
            entry.extra.name == VeniceWallet.usdcName, entry.extra.version == VeniceWallet.usdcVersion,
            ArcClient.isValidEVMAddress(entry.payTo), (30...86_400).contains(entry.maxTimeoutSeconds)
        else { throw VeniceStop(.notUSDC, sent: true, "Venice's terms name no valid Base USDC top-up") }
        return VeniceTopUpTerms(payTo: entry.payTo, least: entry.amount, timeout: entry.maxTimeoutSeconds, name: entry.extra.name, version: entry.extra.version)
    }

    public func add(_ amount: Amount, by signer: VeniceSigner) async throws(VeniceStop) -> VeniceTopUp {
        let terms: VeniceTopUpTerms
        do { terms = try await topUpTerms() } catch { throw VeniceStop(error.kind, sent: false, "the terms stopped: \(error.text)") }
        return try await topUp(amount, on: terms, by: signer)
    }

    public func topUp(
        _ amount: Amount, on terms: VeniceTopUpTerms, by signer: VeniceSigner,
        onSigning: (@Sendable () async -> Void)? = nil
    ) async throws(VeniceStop) -> VeniceTopUp {
        guard amount >= terms.least else { throw VeniceStop(.belowLeast, sent: false, "below Venice's least") }
        let now = Int(self.now().timeIntervalSince1970)
        let transfer = VeniceTransfer(
            from: signer.address, to: terms.payTo, value: amount, validAfter: now - 600, validBefore: now + terms.timeout,
            nonce: "0x" + VeniceWallet.hex(random(32)))
        let signature: String
        do { signature = try await signer.typed(VeniceWallet.authorization(transfer, terms: terms)) }
        catch { throw VeniceStop(.signing, sent: false, "the signer did not sign the payment") }
        if let onSigning { await onSigning() }
        let request = VeniceRequest(
            method: "POST", url: URL(string: Self.base + "x402/top-up")!,
            headers: ["payment-signature": VeniceWallet.payment(transfer, signature: signature)], body: nil)
        let response = try await Self.carry(request, transport)
        let body = try await Self.whole(response)
        guard response.status == 200 else {
            throw VeniceStop([400, 401, 402].contains(response.status) ? .paymentRefused : .failed, sent: true, "status \(response.status) to the top-up")
        }
        struct Taken: Decodable { struct Credit: Decodable { let amountCredited, newBalance: Decimal }; let data: Credit }
        guard let credit = try? JSONDecoder().decode(Taken.self, from: body).data else {
            throw VeniceStop(.failed, sent: true, "the top-up's answer did not read")
        }
        return VeniceTopUp(credited: credit.amountCredited, balance: credit.newBalance)
    }
}

indirect enum JSON {
    case text(String), number(Int), list([JSON]), object([(String, JSON)])

    var encoded: String {
        switch self {
        case .text(let text): Self.quoted(text)
        case .number(let number): String(number)
        case .list(let items): "[" + items.map(\.encoded).joined(separator: ",") + "]"
        case .object(let fields): "{" + fields.map { Self.quoted($0.0) + ":" + $0.1.encoded }.joined(separator: ",") + "}"
        }
    }

    private static func quoted(_ text: String) -> String {
        var out = "\""
        for scalar in text.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""; case "\\": out += "\\\\"; case "\u{8}": out += "\\b"; case "\u{C}": out += "\\f"
            case "\n": out += "\\n"; case "\r": out += "\\r"; case "\t": out += "\\t"
            case _ where scalar.value < 0x20: out += String(format: "\\u%04x", scalar.value)
            default: out.unicodeScalars.append(scalar)
            }
        }
        return out + "\""
    }
}
