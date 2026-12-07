import Foundation

/// Validated payment terms parsed from a Surplus Intelligence HTTP 402
/// `PAYMENT-REQUIRED` challenge (x402 v2 on Base mainnet USDC).
public struct SurplusX402Terms: Sendable, Equatable {
    public let scheme: String
    public let network: String
    public let asset: String
    /// Maximum USDC amount requested in atomic 6-decimal micro-units.
    public let amount: Amount
    /// Dynamic operator settlement address read from the 402 challenge (never hardcoded).
    public let payTo: String
    /// Authorization validity window in seconds (clamped to `30...600`).
    public let maxTimeoutSeconds: Int
    public let tokenName: String
    public let tokenVersion: String
    public let facilitatorAddress: String?
    /// Canonical JSON bytes of the selected `accepts[]` entry echoed in `PAYMENT-SIGNATURE`.
    let acceptedJSON: Data
    /// Canonical JSON bytes of `resource` from the 402 challenge, when present.
    let resourceJSON: Data?
    /// Exact EIP-3009 (`0x...`) or Permit2 (decimal uint256) nonce signed for this
    /// challenge, populated right before `onSigning` fires.
    public var signedNonce: String?

    public init(
        scheme: String,
        network: String,
        asset: String,
        amount: Amount,
        payTo: String,
        maxTimeoutSeconds: Int,
        tokenName: String = "USD Coin",
        tokenVersion: String = "2",
        facilitatorAddress: String? = nil,
        acceptedJSON: Data = Data(),
        resourceJSON: Data? = nil,
        signedNonce: String? = nil
    ) {
        self.scheme = scheme
        self.network = network
        self.asset = asset
        self.amount = amount
        self.payTo = payTo
        self.maxTimeoutSeconds = maxTimeoutSeconds
        self.tokenName = tokenName
        self.tokenVersion = tokenVersion
        self.facilitatorAddress = facilitatorAddress
        self.acceptedJSON = acceptedJSON
        self.resourceJSON = resourceJSON
        self.signedNonce = signedNonce
    }
}

/// Decoded settlement metadata from a `PAYMENT-RESPONSE` (or `x-payment-response`) header.
public struct SurplusPaymentResponse: Codable, Sendable, Equatable {
    public let success: Bool
    public let transaction: String?
    public let network: String?
    public let payer: String?
    /// Actual atomic USDC units settled (populated on x402 `upto` partial settlement).
    public let amount: String?

    public init(
        success: Bool,
        transaction: String?,
        network: String?,
        payer: String?,
        amount: String? = nil
    ) {
        self.success = success
        self.transaction = transaction
        self.network = network
        self.payer = payer
        self.amount = amount
    }
}

/// On-chain Base Mainnet readiness snapshot for Surplus x402 `upto` Permit2 billing.
public struct SurplusPermit2Status: Codable, Sendable, Equatable {
    public let usdcBalance: Amount
    public let permit2Allowance: Amount
    public let ethBalanceWei: String
    public let hasMinimumGas: Bool

    public init(
        usdcBalance: Amount,
        permit2Allowance: Amount,
        ethBalanceWei: String,
        hasMinimumGas: Bool
    ) {
        self.usdcBalance = usdcBalance
        self.permit2Allowance = permit2Allowance
        self.ethBalanceWei = ethBalanceWei
        self.hasMinimumGas = hasMinimumGas
    }

    private enum CodingKeys: String, CodingKey {
        case usdcBalance
        case permit2Allowance
        case ethBalanceWei
        case hasMinimumGas
    }

    /// Decodes `permit2Allowance` with unsigned-decimal saturation to `UInt64.max` so an
    /// external infinite ERC-20 approval (`uint256::MAX` / `u128::MAX`) never fails decoding.
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.usdcBalance = try c.decode(Amount.self, forKey: .usdcBalance)
        let rawAllowance = try c.decode(String.self, forKey: .permit2Allowance)
        guard let saturated = Amount.parseSaturatedDecimal(rawAllowance) else {
            throw DecodingError.dataCorruptedError(
                forKey: .permit2Allowance,
                in: c,
                debugDescription: "permit2Allowance is not a valid unsigned decimal integer")
        }
        self.permit2Allowance = saturated
        self.ethBalanceWei = try c.decode(String.self, forKey: .ethBalanceWei)
        self.hasMinimumGas = try c.decode(Bool.self, forKey: .hasMinimumGas)
    }

    public func isApproved(for required: Amount) -> Bool {
        permit2Allowance.units > 0 && permit2Allowance.units >= required.units
    }
}

/// Result of an explicit on-chain `BASE_USDC.approve(PERMIT2, amount)` transaction.
public struct SurplusPermit2ApprovalResult: Codable, Sendable, Equatable {
    public let txHash: String
    public let approvedAmount: Amount

    public init(txHash: String, approvedAmount: Amount) {
        self.txHash = txHash
        self.approvedAmount = approvedAmount
    }
}

/// Parameters for one x402 v2 `upto` Permit2 `PermitWitnessTransferFrom` authorization.
public struct SurplusPermit2Transfer: Sendable, Equatable {
    public let from: String
    public let token: String
    public let amount: Amount
    public let spender: String
    /// Canonical base-10 uint256 string (matching `@x402/evm`'s `createPermit2Nonce`).
    public let nonce: String
    public let deadline: Int
    public let to: String
    public let facilitator: String
    public let validAfter: Int

    public init(
        from: String,
        token: String = SurplusWallet.usdcAsset,
        amount: Amount,
        spender: String = SurplusWallet.uptoPermit2Proxy,
        nonce: String,
        deadline: Int,
        to: String,
        facilitator: String,
        validAfter: Int = 0
    ) {
        self.from = from
        self.token = token
        self.amount = amount
        self.spender = spender
        self.nonce = nonce
        self.deadline = deadline
        self.to = to
        self.facilitator = facilitator
        self.validAfter = validAfter
    }
}

/// Tracks an ambiguously submitted Surplus x402 EIP-3009 authorization whose
/// on-chain settlement is not yet confirmed (for example, after a Tor circuit
/// drop mid-request). Persisted across app restarts so Cloak never double-signs
/// a second Base USDC nonce while the earlier authorization can still settle.
public struct SurplusPaymentGuard: Codable, Equatable, Sendable {
    public let address: String?
    public let amount: Amount
    public let beforeUsdc: Amount?
    public let expiresAt: Date
    public var checkedUnchanged: Bool
    /// x402 settlement scheme (`"exact"` or `"upto"`), when recorded at signing time.
    public let scheme: String?
    /// Signed authorization nonce (`0x...` bytes32 for EIP-3009 `exact`, or base-10 uint256 for Permit2 `upto`).
    public let nonce: String?

    /// Extra margin beyond EIP-3009 `validBefore` to account for Base block time
    /// and local clock skew before declaring an authorization expired.
    public static let expiryMargin: TimeInterval = 30
    /// Conservative fallback timeout if a challenge omitted a valid timeout.
    public static let defaultTimeoutSeconds: Int = 120

    public init(
        address: String? = nil,
        amount: Amount,
        beforeUsdc: Amount?,
        submittedAt: Date,
        timeoutSeconds: Int?,
        scheme: String? = nil,
        nonce: String? = nil
    ) {
        self.address = address
        self.amount = amount
        self.beforeUsdc = beforeUsdc
        let window = TimeInterval(max(timeoutSeconds ?? Self.defaultTimeoutSeconds, 60)) + Self.expiryMargin
        self.expiresAt = submittedAt.addingTimeInterval(window)
        self.checkedUnchanged = false
        self.scheme = scheme
        self.nonce = nonce
    }

    public enum Resolution: Equatable, Sendable {
        /// On-chain nonce consumption or balance drop proved the earlier authorization settled.
        case settled
        /// Signed authorization expired without settling — safe to retry.
        case expiredUnchanged
        /// Earlier authorization has not been proven settled and can still land.
        case stillPending
    }

    /// Evaluates settlement using authoritative on-chain nonce status when available
    /// (`PERMIT2.nonceBitmap` for `upto`, `BASE_USDC.authorizationState` for `exact`),
    /// avoiding false deadlocks on partial `upto` settlements or concurrent USDC deposits.
    public func evaluate(usdc: Amount, nonceSettled: Bool?, now: Date) -> Resolution {
        if nonceSettled == true {
            return .settled
        }
        if scheme == "upto" {
            // For `upto` partial settlement without an on-chain nonce check (e.g. older
            // guest sender), any non-zero USDC deduction indicates settlement occurred.
            if nonceSettled == nil, let before = beforeUsdc, before.units > usdc.units {
                return .settled
            }
        } else if let before = beforeUsdc, before.units >= usdc.units, (before.units - usdc.units) >= amount.units {
            return .settled
        }
        if now >= expiresAt {
            return .expiredUnchanged
        }
        return .stillPending
    }

    public func evaluate(usdc: Amount, now: Date) -> Resolution {
        evaluate(usdc: usdc, nonceSettled: nil, now: now)
    }
}

/// x402 v2 Base USDC payment encoding, strict challenge validation, and receipt decoding
/// for Surplus Intelligence (`https://api.surplusintelligence.ai`).
public enum SurplusWallet {
    public static let baseNetwork = "eip155:8453"
    public static let usdcAsset = VeniceWallet.usdc
    public static let permit2Contract = "0x000000000022D473030F116dDEE9F6B43aC78BA3"
    public static let uptoPermit2Proxy = "0x4020A4f3b7b90ccA423B9fabCc0CE57C6C240002"
    public static let defaultMaxTurnMicroUSD: UInt64 = 250_000 // $0.25 per turn

    /// Parses and strictly validates an x402 v2 `402 Payment Required` challenge from
    /// Surplus Intelligence. When `preferUpto` is true and a valid Base USDC Permit2
    /// `upto` option with a valid `facilitatorAddress` is advertised, selects `upto`
    /// (exact-usage settlement); otherwise selects gasless EIP-3009 `exact`.
    public static func parseChallenge(
        headers: [String: String],
        body: Data,
        preferUpto: Bool = false
    ) throws(SurplusStop) -> SurplusX402Terms {
        let rawChallengeData: Data
        if let encoded = headers["payment-required"] ?? headers["x-payment-required"],
           let decoded = decodeBase64Flexible(encoded) {
            rawChallengeData = decoded
        } else {
            rawChallengeData = body
        }

        guard let root = try? JSONSerialization.jsonObject(with: rawChallengeData) as? [String: Any],
              let accepts = root["accepts"] as? [[String: Any]] else {
            throw SurplusStop(.failed, sent: true, "Surplus payment terms did not read")
        }

        let resourceJSON: Data? = (root["resource"] as? [String: Any]).flatMap {
            try? JSONSerialization.data(withJSONObject: $0, options: [.sortedKeys, .withoutEscapingSlashes])
        }

        let candidateSchemes = preferUpto ? ["upto", "exact"] : ["exact"]
        for desiredScheme in candidateSchemes {
            guard let entryDict = accepts.first(where: {
                ($0["scheme"] as? String) == desiredScheme
                    && ($0["network"] as? String) == baseNetwork
                    && ($0["asset"] as? String)?.lowercased() == usdcAsset.lowercased()
            }) else {
                continue
            }

            struct RawEntry: Decodable {
                let scheme: String
                let network: String
                let asset: String
                let amount: Amount
                let payTo: String
                let maxTimeoutSeconds: Int
                let extra: Extra

                struct Extra: Decodable {
                    let name: String
                    let version: String
                    let facilitatorAddress: String?
                }
            }

            guard let acceptedJSON = try? JSONSerialization.data(withJSONObject: entryDict, options: [.sortedKeys, .withoutEscapingSlashes]),
                  let entry = try? JSONDecoder().decode(RawEntry.self, from: acceptedJSON),
                  entry.extra.name == VeniceWallet.usdcName,
                  entry.extra.version == VeniceWallet.usdcVersion,
                  ArcClient.isValidEVMAddress(entry.payTo),
                  entry.amount.units > 0,
                  (30...600).contains(entry.maxTimeoutSeconds) else {
                // If an upto arm failed strict validation, fall through only if another scheme is eligible;
                // if exact fails strict validation, reject the challenge outright.
                if desiredScheme == "exact" {
                    throw SurplusStop(.notUSDC, sent: true, "Surplus 402 terms failed strict Base USDC validation")
                }
                continue
            }

            if desiredScheme == "upto" {
                guard let facilitator = entry.extra.facilitatorAddress,
                      ArcClient.isValidEVMAddress(facilitator) else {
                    continue
                }
            }

            return SurplusX402Terms(
                scheme: entry.scheme,
                network: entry.network,
                asset: entry.asset,
                amount: entry.amount,
                payTo: entry.payTo,
                maxTimeoutSeconds: entry.maxTimeoutSeconds,
                tokenName: entry.extra.name,
                tokenVersion: entry.extra.version,
                facilitatorAddress: entry.extra.facilitatorAddress,
                acceptedJSON: acceptedJSON,
                resourceJSON: resourceJSON
            )
        }

        throw SurplusStop(.notUSDC, sent: true, "Surplus 402 challenge offered no valid Base USDC payment option")
    }

    /// Converts big-endian random bytes into a canonical base-10 uint256 decimal string
    /// matching `@x402/evm`'s `createPermit2Nonce()`.
    public static func decimalUint256(from bytes: [UInt8]) -> String {
        var digits: [UInt8] = [0]
        for byte in bytes {
            var carry = Int(byte)
            for i in 0..<digits.count {
                let value = Int(digits[i]) * 256 + carry
                digits[i] = UInt8(value % 10)
                carry = value / 10
            }
            while carry > 0 {
                digits.append(UInt8(carry % 10))
                carry /= 10
            }
        }
        return String(digits.reversed().map { Character(UnicodeScalar(48 + $0)) })
    }

    /// Builds canonical EIP-712 `PermitWitnessTransferFrom` typed data for Uniswap Permit2
    /// on Base (chain 8453; intentionally omits `version` to match Permit2's on-chain
    /// `DOMAIN_SEPARATOR`) targeting `x402UptoPermit2Proxy`.
    public static func permit2Authorization(_ transfer: SurplusPermit2Transfer) -> Data {
        let payload: [String: Any] = [
            "types": [
                "EIP712Domain": [
                    ["name": "name", "type": "string"],
                    ["name": "chainId", "type": "uint256"],
                    ["name": "verifyingContract", "type": "address"],
                ],
                "PermitWitnessTransferFrom": [
                    ["name": "permitted", "type": "TokenPermissions"],
                    ["name": "spender", "type": "address"],
                    ["name": "nonce", "type": "uint256"],
                    ["name": "deadline", "type": "uint256"],
                    ["name": "witness", "type": "Witness"],
                ],
                "TokenPermissions": [
                    ["name": "token", "type": "address"],
                    ["name": "amount", "type": "uint256"],
                ],
                "Witness": [
                    ["name": "to", "type": "address"],
                    ["name": "facilitator", "type": "address"],
                    ["name": "validAfter", "type": "uint256"],
                ],
            ],
            "primaryType": "PermitWitnessTransferFrom",
            "domain": [
                "name": "Permit2",
                "chainId": 8453,
                "verifyingContract": permit2Contract,
            ],
            "message": [
                "permitted": [
                    "token": transfer.token,
                    "amount": String(transfer.amount.units),
                ],
                "spender": transfer.spender,
                "nonce": transfer.nonce,
                "deadline": String(transfer.deadline),
                "witness": [
                    "to": transfer.to,
                    "facilitator": transfer.facilitator,
                    "validAfter": String(transfer.validAfter),
                ],
            ],
        ]
        return (try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data()
    }

    /// Encodes the canonical x402 v2 `PAYMENT-SIGNATURE` header (base64 JSON)
    /// for Permit2 `upto` exact-usage billing (`payload.permit2Authorization`).
    public static func permit2PaymentSignatureHeader(
        _ transfer: SurplusPermit2Transfer,
        signature: String,
        terms: SurplusX402Terms
    ) throws(SurplusStop) -> String {
        var root: [String: Any] = [
            "x402Version": 2,
            "payload": [
                "signature": signature,
                "permit2Authorization": [
                    "from": transfer.from,
                    "permitted": [
                        "token": transfer.token,
                        "amount": String(transfer.amount.units),
                    ],
                    "spender": transfer.spender,
                    "nonce": transfer.nonce,
                    "deadline": String(transfer.deadline),
                    "witness": [
                        "to": transfer.to,
                        "facilitator": transfer.facilitator,
                        "validAfter": String(transfer.validAfter),
                    ],
                ],
            ],
        ]
        if let acceptedObj = try? JSONSerialization.jsonObject(with: terms.acceptedJSON) {
            root["accepted"] = acceptedObj
        } else {
            var extra: [String: Any] = ["name": terms.tokenName, "version": terms.tokenVersion]
            if let fac = terms.facilitatorAddress {
                extra["facilitatorAddress"] = fac
            }
            root["accepted"] = [
                "scheme": terms.scheme,
                "network": terms.network,
                "asset": terms.asset,
                "amount": String(terms.amount.units),
                "payTo": terms.payTo,
                "maxTimeoutSeconds": terms.maxTimeoutSeconds,
                "extra": extra,
            ]
        }
        if let resourceJSON = terms.resourceJSON,
           let resourceObj = try? JSONSerialization.jsonObject(with: resourceJSON) {
            root["resource"] = resourceObj
        }
        guard let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes]) else {
            throw SurplusStop(.signing, sent: false, "could not encode x402 Permit2 payment signature")
        }
        return encoded.base64EncodedString()
    }

    /// Builds the EIP-712 `TransferWithAuthorization` typed data for Base USDC
    /// (compatible with `guest/sender`'s strict `venice_typed` verifier).
    static func authorization(_ transfer: VeniceTransfer, terms: SurplusX402Terms) -> Data {
        let veniceTerms = VeniceTopUpTerms(
            payTo: terms.payTo,
            least: terms.amount,
            timeout: terms.maxTimeoutSeconds,
            name: terms.tokenName,
            version: terms.tokenVersion
        )
        return VeniceWallet.authorization(transfer, terms: veniceTerms)
    }

    /// Encodes the canonical x402 v2 `PAYMENT-SIGNATURE` header (base64 JSON)
    /// echoing `accepted` (and `resource` when present) alongside the EIP-3009
    /// signature and authorization fields.
    static func paymentSignatureHeader(
        _ transfer: VeniceTransfer,
        signature: String,
        terms: SurplusX402Terms
    ) throws(SurplusStop) -> String {
        var root: [String: Any] = [
            "x402Version": 2,
            "payload": [
                "signature": signature,
                "authorization": [
                    "from": transfer.from,
                    "to": transfer.to,
                    "value": String(transfer.value.units),
                    "validAfter": String(transfer.validAfter),
                    "validBefore": String(transfer.validBefore),
                    "nonce": transfer.nonce,
                ],
            ],
        ]
        if let acceptedObj = try? JSONSerialization.jsonObject(with: terms.acceptedJSON) {
            root["accepted"] = acceptedObj
        } else {
            root["accepted"] = [
                "scheme": terms.scheme,
                "network": terms.network,
                "asset": terms.asset,
                "amount": String(terms.amount.units),
                "payTo": terms.payTo,
                "maxTimeoutSeconds": terms.maxTimeoutSeconds,
                "extra": ["name": terms.tokenName, "version": terms.tokenVersion],
            ]
        }
        if let resourceJSON = terms.resourceJSON,
           let resourceObj = try? JSONSerialization.jsonObject(with: resourceJSON) {
            root["resource"] = resourceObj
        }
        guard let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes]) else {
            throw SurplusStop(.signing, sent: false, "could not encode x402 payment signature")
        }
        return encoded.base64EncodedString()
    }

    /// Decodes a `PAYMENT-RESPONSE` (or `x-payment-response`) header from a settled x402 reply.
    public static func parsePaymentResponse(headers: [String: String]) -> SurplusPaymentResponse? {
        guard let raw = headers["payment-response"] ?? headers["x-payment-response"],
              let data = decodeBase64Flexible(raw),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        let success = (json["success"] as? Bool) ?? true
        let tx = (json["transaction"] as? String)
            ?? (json["txHash"] as? String)
            ?? (json["tx_hash"] as? String)
        let network = json["network"] as? String
        let payer = json["payer"] as? String
        let amount: String? = {
            if let str = json["amount"] as? String { return str }
            if let num = json["amount"] as? NSNumber { return num.stringValue }
            return nil
        }()
        return SurplusPaymentResponse(success: success, transaction: tx, network: network, payer: payer, amount: amount)
    }

    static func decodeBase64Flexible(_ value: String) -> Data? {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if let direct = Data(base64Encoded: trimmed) { return direct }
        var normalized = trimmed
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let remainder = normalized.count % 4
        if remainder != 0 {
            normalized += String(repeating: "=", count: 4 - remainder)
        }
        return Data(base64Encoded: normalized)
    }
}
