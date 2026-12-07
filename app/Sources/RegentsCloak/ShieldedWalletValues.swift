#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import Foundation

/// A base-unit amount as the engine carries it: a string of decimal digits,
/// so no amount ever passes through a float.
struct ShieldedUnits: Codable, Hashable {
    let value: UInt128

    init(_ value: UInt128) {
        self.value = value
    }

    init(from decoder: any Decoder) throws {
        let text = try decoder.singleValueContainer().decode(String.self)
        // Digits alone: no sign, space or exponent.
        guard !text.isEmpty, text.utf8.allSatisfy({ (48...57).contains($0) }), let value = UInt128(text) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Not a base-unit amount."))
        }
        self.value = value
    }

    func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(String(value))
    }

    var isZero: Bool { value == 0 }
}

/// An amount of one token, for display and entry: exact base units with the
/// token's decimals and symbol.
struct ShieldedAmount {
    let units: ShieldedUnits
    let decimals: Int
    let symbol: String

    enum Entry {
        case amount(ShieldedUnits)
        case invalid
        case tooPrecise
    }

    /// At most six decimal places, cut rather than rounded so an amount never
    /// shows more than there is, with this Mac's separators. Positive dust below
    /// one millionth renders `"<0.000001 <SYMBOL>"` instead of `"0 <SYMBOL>"`.
    var formatted: String {
        let shown = number(places: 6, grouped: true)
        if !units.isZero && shown == "0" {
            return "<0\(Self.decimalSeparator)000001 \(symbol)"
        }
        return "\(shown) \(symbol)"
    }

    /// True when the amount is strictly positive but below the 6-decimal inline display floor.
    var isSubMicroDust: Bool {
        !units.isZero && number(places: 6, grouped: false) == "0"
    }

    /// A ceiling in at most six decimal places, rounded up rather than cut so
    /// it never shows less than the amount it bounds.
    var formattedCeiling: String {
        guard decimals > 6 else { return formatted }
        let digits = String(units.value)
        let cut = decimals - 6
        // No digits are left of the cut when the amount is under one millionth.
        let kept = UInt128(digits.dropLast(cut)) ?? 0
        let more = digits.suffix(cut).contains { $0 != "0" }
        return ShieldedAmount(units: ShieldedUnits(kept + (more ? 1 : 0)), decimals: 6, symbol: symbol).formatted
    }

    /// Every decimal place and no grouping, as Max puts it in the amount field.
    var entry: String { number(places: decimals, grouped: false) }

    /// A typed amount, read exactly into base units: digits with at most one
    /// decimal separator, benign grouping separators stripped, and no more
    /// decimal places than the token has.
    static func parse(_ text: String, decimals: Int) -> Entry {
        let grouping = Locale.current.groupingSeparator ?? ","
        var cleaned = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if grouping != decimalSeparator {
            cleaned = cleaned.replacingOccurrences(of: grouping, with: "")
        }
        guard !cleaned.isEmpty, cleaned.count <= 78 else { return .invalid }
        let parts = cleaned.components(separatedBy: decimalSeparator)
        guard parts.count <= 2, let whole = parts.first else { return .invalid }
        let fraction = parts.count == 2 ? parts[1] : ""
        guard !(whole.isEmpty && fraction.isEmpty), (whole + fraction).utf8.allSatisfy({ (48...57).contains($0) }) else {
            return .invalid
        }
        guard fraction.count <= decimals else { return .tooPrecise }
        guard let value = UInt128(whole + fraction + String(repeating: "0", count: decimals - fraction.count)) else {
            return .invalid
        }
        return .amount(ShieldedUnits(value))
    }

    private func number(places: Int, grouped: Bool) -> String {
        let digits = String(units.value)
        let padded = String(repeating: "0", count: max(0, decimals + 1 - digits.count)) + digits
        let whole = String(padded.dropLast(decimals))
        var fraction = padded.suffix(decimals).prefix(places)
        while fraction.last == "0" { fraction.removeLast() }
        let shown = grouped ? Self.group(whole) : whole
        return fraction.isEmpty ? shown : shown + Self.decimalSeparator + String(fraction)
    }

    private static var decimalSeparator: String { Locale.current.decimalSeparator ?? "." }

    private static func group(_ digits: String) -> String {
        var groups: [Substring] = []
        var end = digits.endIndex
        while end > digits.startIndex {
            let start = digits.index(end, offsetBy: -3, limitedBy: digits.startIndex) ?? digits.startIndex
            groups.insert(digits[start..<end], at: 0)
            end = start
        }
        return groups.joined(separator: Locale.current.groupingSeparator ?? ",")
    }
}

/// Broadcast privacy mode matching the shared macOS + Windows Phase 2 contract.
enum ShieldedWalletBroadcastMode: String, Codable, CaseIterable, Identifiable, Sendable {
    case relayAdapt7702 = "relay_adapt_7702"
    case publicBroadcaster = "public_broadcaster"
    case selfEoa = "self_eoa"

    var id: Self { self }

    var title: String {
        switch self {
        case .relayAdapt7702: "Sponsored EIP-7702"
        case .publicBroadcaster: "Gasless broadcaster"
        case .selfEoa: "Self-broadcast"
        }
    }
}

struct ShieldedBroadcasterFallback: Codable, Equatable, Sendable {
    let url: String
    let railgunAddress: String
}

struct ShieldedBroadcasterSpec: Codable, Equatable, Sendable {
    let url: String
    let railgunAddress: String
    let feeToken: String
    let feeAmount: String
    let maxFeeCap: String
    let fallbackBroadcasters: [ShieldedBroadcasterFallback]?

    init(
        url: String,
        railgunAddress: String,
        feeToken: String,
        feeAmount: String,
        maxFeeCap: String,
        fallbackBroadcasters: [ShieldedBroadcasterFallback]? = nil
    ) {
        self.url = url
        self.railgunAddress = railgunAddress
        self.feeToken = feeToken
        self.feeAmount = feeAmount
        self.maxFeeCap = maxFeeCap
        self.fallbackBroadcasters = fallbackBroadcasters?.isEmpty == true ? nil : fallbackBroadcasters
    }
}

struct ShieldedRelayAdapt7702Spec: Codable, Equatable, Sendable {
    let contract: String
    let builderRpc: String
    let maxCoinbaseTip: String
}

struct ShieldedBroadcastOptions: Codable, Equatable, Sendable {
    let mode: ShieldedWalletBroadcastMode
    let broadcaster: ShieldedBroadcasterSpec?
    let relayAdapt7702: ShieldedRelayAdapt7702Spec?
    let retryRecoveryKey: String?

    static let selfEoa = ShieldedBroadcastOptions(
        mode: .selfEoa, broadcaster: nil, relayAdapt7702: nil, retryRecoveryKey: nil)
}

struct ShieldedOracleSanity: Decodable, Equatable, Sendable {
    let source: String
    let fairGasFee: String
    let maxAllowedFee: String
    let verified: Bool
}

struct ShieldedArtifactStatus: Decodable, Equatable, Sendable {
    let ready: Bool
    let cachedCircuits: [String]
    let missingCircuits: [String]
    let pinnedCommit: String
}

struct ShieldedArtifactProgress: Decodable, Equatable, Sendable {
    let circuit: String
    let done: UInt64
    let total: UInt64
}

/// What the engine's `open` answers.
struct ShieldedWalletOpened: Decodable {
    let walletID: String
    let privateAddress: String
    /// None for a viewing-key wallet.
    let publicAddress: String?
    let canSend: Bool
    /// The last saved snapshot; none when this wallet never synced here.
    let snapshot: ShieldedWalletSnapshot?
    let artifacts: ShieldedArtifactStatus
    let poiPosture: String
    let rpcQuorumCount: Int
    let pendingRecoveryKeys: [String]?
}

/// What the wallet holds, as of `block`.
struct ShieldedWalletSnapshot: Decodable {
    let block: UInt64
    /// USDC first, then every other token held.
    let privateTokens: [Private]
    /// ETH, then USDC; empty for a viewing-key wallet.
    let publicTokens: [Public]

    enum CodingKeys: String, CodingKey {
        case block
        case privateTokens = "private"
        case publicTokens = "public"
    }

    struct Private: Decodable {
        let token: String
        let symbol: String
        let decimals: Int
        /// Spendable now.
        let available: ShieldedUnits
        /// Held, but waiting for its innocence check.
        let pending: ShieldedUnits
    }

    struct Public: Decodable {
        /// None for ETH itself.
        let token: String?
        let symbol: String
        let decimals: Int
        let amount: ShieldedUnits
    }
}

struct ShieldedWalletAction: Codable {
    enum Kind: String, Codable, Identifiable {
        case deposit, send, withdraw

        var id: Self { self }
    }

    let kind: Kind
    /// The token's contract; none is ETH itself, for a deposit only.
    let token: String?
    /// What leaves the balance for a deposit or withdrawal, and what the
    /// recipient receives for a send.
    let amount: ShieldedUnits
    /// A private address for a send, a public one for a withdrawal, none for a deposit.
    let to: String?

    enum CodingKeys: CodingKey {
        case kind, token, amount, to
    }

    /// Writes `token` even when it is none: the contract's null is ETH.
    func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(kind, forKey: .kind)
        try container.encode(token, forKey: .token)
        try container.encode(amount, forKey: .amount)
        try container.encodeIfPresent(to, forKey: .to)
    }

    /// The same action. Letter case in an address carries only a checksum,
    /// so the engine may hand back an address in another case.
    func matches(_ other: Self) -> Bool {
        kind == other.kind && amount == other.amount
            && token?.lowercased() == other.token?.lowercased() && to?.lowercased() == other.to?.lowercased()
    }
}

/// The engine's answer to `quote`. Its own bytes go back with `send` exactly
/// as they came: Cloak never writes a quote from its own types.
struct ShieldedQuote {
    let raw: Data
    let terms: Terms

    /// What the review screen shows.
    struct Terms: Decodable {
        let action: ShieldedWalletAction
        /// Taken by the RAILGUN contract, in the action's token.
        let protocolFee: ShieldedUnits
        /// What lands at the destination, in the action's token.
        let arrives: ShieldedUnits
        /// The most the transactions can cost, in wei.
        let networkFee: ShieldedUnits
        let broadcastMode: ShieldedWalletBroadcastMode?
        let broadcaster: ShieldedBroadcasterSpec?
        let relayAdapt7702: ShieldedRelayAdapt7702Spec?
        let oracleSanity: ShieldedOracleSanity?
    }
}

/// What the engine's `send` answers.
struct ShieldedWalletSent: Decodable {
    let transactions: [String]
    let snapshot: ShieldedWalletSnapshot
    let broadcastMode: ShieldedWalletBroadcastMode?
    let recoveryKey: String?
    let broadcasterUsedUrl: String?
    let broadcasterFailoverAttempts: Int?
}

struct ShieldedWalletSyncProgress: Decodable {
    let block: UInt64
    let target: UInt64
}

enum ShieldedWalletSendStep: String, Decodable {
    case proving, sending, confirming
}

struct ShieldedWalletSendProgress: Decodable {
    let step: ShieldedWalletSendStep
}

/// The engine's refusal: `message` is one plain sentence for the screen.
struct ShieldedWalletFailure: Error, Decodable {
    let code: String
    let message: String
}

/// Writes the engine's request lines and reads its answer lines. A value
/// that is the engine's own bytes (a quote, the saved secret, the test-chain
/// file) goes into a request unchanged.
enum ShieldedWalletJSON {
    static func object(_ fields: [(key: String, value: Data)]) -> Data {
        var line = Data("{".utf8)
        for (index, field) in fields.enumerated() {
            if index > 0 { line.append(UInt8(ascii: ",")) }
            line.append(contentsOf: "\"\(field.key)\":".utf8)
            line.append(field.value)
        }
        line.append(UInt8(ascii: "}"))
        return line
    }

    static func value(_ value: some Encodable) throws -> Data {
        try JSONEncoder().encode(value)
    }

    /// The key of a line `{"key": value}`, the one shape every answer line
    /// has, and the value's own bytes.
    static func split(_ line: Data) -> (key: String, value: Data)? {
        guard let object = try? JSONSerialization.jsonObject(with: line) as? [String: Any], object.count == 1,
              let key = object.keys.first else { return nil }
        let bytes = [UInt8](line)
        let quoted = Array("\"\(key)\"".utf8)
        // A valid object opens at its first brace and closes at its last; the
        // key and a colon come first, and the value runs to the closing brace.
        guard let open = bytes.firstIndex(of: UInt8(ascii: "{")), let close = bytes.lastIndex(of: UInt8(ascii: "}")) else {
            return nil
        }
        func skipSpace(from index: Int) -> Int {
            var index = index
            while index < close, [0x20, 0x09, 0x0a, 0x0d].contains(bytes[index]) { index += 1 }
            return index
        }
        var index = skipSpace(from: open + 1)
        guard bytes[index..<close].starts(with: quoted) else { return nil }
        index = skipSpace(from: index + quoted.count)
        guard index < close, bytes[index] == UInt8(ascii: ":") else { return nil }
        return (key, Data(bytes[(index + 1)..<close]))
    }
}
#endif
