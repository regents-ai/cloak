import CloakFFI
import Foundation

public struct SurplusX402Terms: Sendable, Equatable {
    public let scheme, network, asset: String; public let amount: Amount; public let payTo: String; public let maxTimeoutSeconds: Int
    public var tokenName: String = "USD Coin"; public var tokenVersion: String = "2"; public var facilitatorAddress: String?
    var acceptedJSON: Data = Data(), resourceJSON: Data?; public var signedNonce: String?
}

public struct SurplusPaymentResponse: Codable, Sendable, Equatable {
    public let success: Bool; public let transaction, network, payer, amount: String?
}

public struct SurplusPermit2Status: Codable, Sendable, Equatable {
    public let usdcBalance, permit2Allowance: Amount; public let ethBalanceWei: String; public let hasMinimumGas: Bool
    private enum CodingKeys: String, CodingKey { case usdcBalance, permit2Allowance, ethBalanceWei, hasMinimumGas }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        usdcBalance = try c.decode(Amount.self, forKey: .usdcBalance)
        guard let sat = Amount.parseSaturatedDecimal(try c.decode(String.self, forKey: .permit2Allowance)) else {
            throw DecodingError.dataCorruptedError(forKey: .permit2Allowance, in: c, debugDescription: "permit2Allowance is not a valid unsigned decimal integer")
        }
        permit2Allowance = sat; ethBalanceWei = try c.decode(String.self, forKey: .ethBalanceWei); hasMinimumGas = try c.decode(Bool.self, forKey: .hasMinimumGas)
    }
    public func isApproved(for required: Amount) -> Bool { permit2Allowance.units > 0 && permit2Allowance.units >= required.units }
}

public struct SurplusPermit2ApprovalResult: Codable, Sendable, Equatable {
    public let txHash: String; public let approvedAmount: Amount
}

public struct SurplusPermit2Transfer: Sendable, Equatable {
    public let from: String; public var token: String = SurplusWallet.usdcAsset; public let amount: Amount
    public var spender: String = SurplusWallet.uptoPermit2Proxy; public let nonce: String; public let deadline: Int
    public let to, facilitator: String; public var validAfter: Int = 0
}

public struct SurplusPaymentGuard: Codable, Equatable, Sendable {
    public let address: String?, amount: Amount, beforeUsdc: Amount?, expiresAt: Date
    public var checkedUnchanged: Bool; public let scheme, nonce: String?
    public static let expiryMargin: TimeInterval = 30, defaultTimeoutSeconds: Int = 120

    public init(address: String? = nil, amount: Amount, beforeUsdc: Amount?, submittedAt: Date, timeoutSeconds: Int?, scheme: String? = nil, nonce: String? = nil) {
        self.address = address; self.amount = amount; self.beforeUsdc = beforeUsdc
        self.expiresAt = submittedAt.addingTimeInterval(TimeInterval(max(timeoutSeconds ?? Self.defaultTimeoutSeconds, 60)) + Self.expiryMargin)
        self.checkedUnchanged = false; self.scheme = scheme; self.nonce = nonce
    }
    public enum Resolution: Equatable, Sendable { case settled, expiredUnchanged, stillPending }
    public func evaluate(usdc: Amount, nonceSettled: Bool?, now: Date) -> Resolution {
        if nonceSettled == true { return .settled }
        // Other requests can change this wallet's balance during the same interval.
        return now >= expiresAt && nonceSettled == false ? .expiredUnchanged : .stillPending
    }
    public func evaluate(usdc: Amount, now: Date) -> Resolution { evaluate(usdc: usdc, nonceSettled: nil, now: now) }
}

public enum SurplusWallet {
    public static let baseNetwork = "eip155:8453", usdcAsset = VeniceWallet.usdc
    public static let permit2Contract = "0x000000000022D473030F116dDEE9F6B43aC78BA3"
    public static let uptoPermit2Proxy = "0x4020A4f3b7b90ccA423B9fabCc0CE57C6C240002", defaultMaxTurnMicroUSD: UInt64 = 250_000

    public static func parseChallenge(headers: [String: String], body: Data, preferUpto: Bool = false) throws(SurplusStop) -> SurplusX402Terms {
        struct Req: Encodable { let headers: [String: String]; let bodyBase64: String?; let preferUpto: Bool }
        let raw: Data
        do { raw = try CloakFFI.invokeRawJSONData("surplus.parse_challenge", params: Req(headers: headers, bodyBase64: body.isEmpty ? nil : body.base64EncodedString(), preferUpto: preferUpto)) }
        catch let err as CloakFFIError {
            throw SurplusStop(err.message.lowercased().contains("could not be parsed") ? .failed : .notUSDC, sent: true, err.message)
        } catch { throw SurplusStop(.failed, sent: true, error.localizedDescription) }
        guard let obj = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
              let scheme = obj["scheme"] as? String, let network = obj["network"] as? String, let asset = obj["asset"] as? String,
              let amtNum = obj["amountMicroUsd"] as? NSNumber, let payTo = obj["payTo"] as? String,
              let timeout = obj["maxTimeoutSeconds"] as? Int, let tokenName = obj["tokenName"] as? String, let tokenVersion = obj["tokenVersion"] as? String else {
            throw SurplusStop(.failed, sent: true, "Surplus payment terms did not read")
        }
        let acceptedData = obj["acceptedJson"].flatMap { try? JSONSerialization.data(withJSONObject: $0, options: [.sortedKeys, .withoutEscapingSlashes]) } ?? Data()
        let resourceData = (obj["resourceJson"] as? [String: Any]).flatMap { try? JSONSerialization.data(withJSONObject: $0, options: [.sortedKeys, .withoutEscapingSlashes]) }
        return SurplusX402Terms(scheme: scheme, network: network, asset: asset, amount: Amount(units: amtNum.uint64Value), payTo: payTo,
                                maxTimeoutSeconds: timeout, tokenName: tokenName, tokenVersion: tokenVersion,
                                facilitatorAddress: obj["facilitatorAddress"] as? String, acceptedJSON: acceptedData, resourceJSON: resourceData)
    }

    public static func decimalUint256(from bytes: [UInt8]) -> String {
        bigEndianDecimal(digits: bytes.lazy.map(Int.init), base: 256)
    }

    static func bigEndianDecimal(digits input: some Sequence<Int>, base: Int) -> String {
        var dec: [UInt8] = [0]
        for d in input {
            var carry = d
            for i in dec.indices { let v = Int(dec[i]) * base + carry; dec[i] = UInt8(v % 10); carry = v / 10 }
            while carry > 0 { dec.append(UInt8(carry % 10)); carry /= 10 }
        }
        while dec.count > 1 && dec.last == 0 { dec.removeLast() }
        return String(dec.reversed().map { Character(UnicodeScalar(48 + $0)) })
    }

    public static func permit2Authorization(_ transfer: SurplusPermit2Transfer) -> Data {
        let payload: [String: Any] = [
            "types": [
                "EIP712Domain": [["name": "name", "type": "string"], ["name": "chainId", "type": "uint256"], ["name": "verifyingContract", "type": "address"]],
                "PermitWitnessTransferFrom": [["name": "permitted", "type": "TokenPermissions"], ["name": "spender", "type": "address"], ["name": "nonce", "type": "uint256"], ["name": "deadline", "type": "uint256"], ["name": "witness", "type": "Witness"]],
                "TokenPermissions": [["name": "token", "type": "address"], ["name": "amount", "type": "uint256"]],
                "Witness": [["name": "to", "type": "address"], ["name": "facilitator", "type": "address"], ["name": "validAfter", "type": "uint256"]],
            ],
            "primaryType": "PermitWitnessTransferFrom", "domain": ["name": "Permit2", "chainId": 8453, "verifyingContract": permit2Contract],
            "message": ["permitted": ["token": transfer.token, "amount": String(transfer.amount.units)], "spender": transfer.spender, "nonce": transfer.nonce,
                        "deadline": String(transfer.deadline), "witness": ["to": transfer.to, "facilitator": transfer.facilitator, "validAfter": String(transfer.validAfter)]],
        ]
        return (try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data()
    }

    public static func permit2PaymentSignatureHeader(_ transfer: SurplusPermit2Transfer, signature: String, terms: SurplusX402Terms) throws(SurplusStop) -> String {
        try encodePaymentSignatureHeader(payload: ["signature": signature, "permit2Authorization": [
            "from": transfer.from, "permitted": ["token": transfer.token, "amount": String(transfer.amount.units)], "spender": transfer.spender,
            "nonce": transfer.nonce, "deadline": String(transfer.deadline), "witness": ["to": transfer.to, "facilitator": transfer.facilitator, "validAfter": String(transfer.validAfter)],
        ]], terms: terms, includeFacilitatorFallback: true, errorDetail: "could not encode x402 Permit2 payment signature")
    }

    static func authorization(_ transfer: VeniceTransfer, terms: SurplusX402Terms) -> Data {
        VeniceWallet.authorization(transfer, terms: VeniceTopUpTerms(payTo: terms.payTo, least: terms.amount, timeout: terms.maxTimeoutSeconds, name: terms.tokenName, version: terms.tokenVersion))
    }

    static func paymentSignatureHeader(_ transfer: VeniceTransfer, signature: String, terms: SurplusX402Terms) throws(SurplusStop) -> String {
        try encodePaymentSignatureHeader(payload: ["signature": signature, "authorization": [
            "from": transfer.from, "to": transfer.to, "value": String(transfer.value.units),
            "validAfter": String(transfer.validAfter), "validBefore": String(transfer.validBefore), "nonce": transfer.nonce,
        ]], terms: terms, includeFacilitatorFallback: false, errorDetail: "could not encode x402 payment signature")
    }

    private static func encodePaymentSignatureHeader(payload: [String: Any], terms: SurplusX402Terms, includeFacilitatorFallback: Bool, errorDetail: String) throws(SurplusStop) -> String {
        var root: [String: Any] = ["x402Version": 2, "payload": payload]
        if let acceptedObj = try? JSONSerialization.jsonObject(with: terms.acceptedJSON) { root["accepted"] = acceptedObj } else {
            var extra: [String: Any] = ["name": terms.tokenName, "version": terms.tokenVersion]
            if includeFacilitatorFallback, let fac = terms.facilitatorAddress { extra["facilitatorAddress"] = fac }
            root["accepted"] = ["scheme": terms.scheme, "network": terms.network, "asset": terms.asset, "amount": String(terms.amount.units),
                                "payTo": terms.payTo, "maxTimeoutSeconds": terms.maxTimeoutSeconds, "extra": extra]
        }
        if let resourceJSON = terms.resourceJSON, let obj = try? JSONSerialization.jsonObject(with: resourceJSON) { root["resource"] = obj }
        guard let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes]) else { throw SurplusStop(.signing, sent: false, errorDetail) }
        return encoded.base64EncodedString()
    }

    public static func parsePaymentResponse(headers: [String: String]) -> SurplusPaymentResponse? {
        struct Req: Encodable { let headers: [String: String] }
        return (try? CloakFFI.invoke("surplus.parse_payment_response", params: Req(headers: headers)) as SurplusPaymentResponse?) ?? nil
    }
}
