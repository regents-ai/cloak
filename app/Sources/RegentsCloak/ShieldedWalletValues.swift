import CloakChat
import Foundation

struct ShieldedUnits: Codable, Hashable {
    let value: UInt128
    init(_ value: UInt128) { self.value = value }
    init(from decoder: any Decoder) throws {
        let text = try decoder.singleValueContainer().decode(String.self)
        guard !text.isEmpty, text.utf8.allSatisfy({ (48...57).contains($0) }), let value = UInt128(text) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Not a base-unit amount."))
        }
        self.value = value
    }
    func encode(to encoder: any Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(String(value)) }
    var isZero: Bool { value == 0 }
}

struct ShieldedAmount {
    let units: ShieldedUnits; let decimals: Int; let symbol: String
    enum Entry { case amount(ShieldedUnits), invalid, tooPrecise }

    var formatted: String {
        let shown = number(places: 6, grouped: true)
        return (!units.isZero && shown == "0") ? "<0\(Self.decimalSeparator)000001 \(symbol)" : "\(shown) \(symbol)"
    }
    var isSubMicroDust: Bool { !units.isZero && number(places: 6, grouped: false) == "0" }
    var formattedCeiling: String {
        guard decimals > 6 else { return formatted }
        let digits = String(units.value), cut = decimals - 6
        let kept = UInt128(digits.dropLast(cut)) ?? 0, more = digits.suffix(cut).contains { $0 != "0" }
        return ShieldedAmount(units: ShieldedUnits(kept + (more ? 1 : 0)), decimals: 6, symbol: symbol).formatted
    }
    var entry: String { number(places: decimals, grouped: false) }
    var posixEntry: String { number(places: decimals, grouped: false, decimalSep: ".") }

    static func parse(_ text: String, decimals: Int) -> Entry {
        let grouping = Locale.current.groupingSeparator ?? ","
        var cleaned = text.trimmingCharacters(in: .whitespacesAndNewlines)
        var decSep = decimalSeparator
        if decSep != ".", !cleaned.contains(decSep), cleaned.contains(".") {
            let dotParts = cleaned.components(separatedBy: ".")
            let isStrictGrouping = dotParts.count >= 2 && (1...3).contains(dotParts[0].count) && dotParts[0] != "0" && dotParts.dropFirst().allSatisfy { $0.count == 3 }
            if !isStrictGrouping { decSep = "." }
        }
        if grouping != decSep, !grouping.isEmpty, cleaned.contains(grouping) {
            let gParts = cleaned.components(separatedBy: decSep)[0].components(separatedBy: grouping)
            let isStrictGrouping = gParts.count >= 2 && (1...3).contains(gParts[0].count) && gParts[0] != "0" && gParts.dropFirst().allSatisfy { $0.count == 3 }
            if isStrictGrouping { cleaned = cleaned.replacingOccurrences(of: grouping, with: "") }
        }
        guard !cleaned.isEmpty, cleaned.count <= 78 else { return .invalid }
        let parts = cleaned.components(separatedBy: decSep)
        guard parts.count <= 2, let whole = parts.first else { return .invalid }
        let frac = parts.count == 2 ? parts[1] : ""
        guard !(whole.isEmpty && frac.isEmpty), (whole + frac).utf8.allSatisfy({ (48...57).contains($0) }) else { return .invalid }
        guard frac.count <= decimals else { return .tooPrecise }
        guard let v = UInt128(whole + frac + String(repeating: "0", count: decimals - frac.count)) else { return .invalid }
        return .amount(ShieldedUnits(v))
    }

    private func number(places: Int, grouped: Bool, decimalSep: String? = nil) -> String {
        let digits = String(units.value), padded = String(repeating: "0", count: max(0, decimals + 1 - digits.count)) + digits
        let whole = String(padded.dropLast(decimals))
        var frac = padded.suffix(decimals).prefix(places)
        while frac.last == "0" { frac.removeLast() }
        let shown = grouped ? Self.group(whole) : whole
        return frac.isEmpty ? shown : shown + (decimalSep ?? Self.decimalSeparator) + String(frac)
    }
    private static var decimalSeparator: String { Locale.current.decimalSeparator ?? "." }
    private static func group(_ digits: String) -> String {
        var groups: [Substring] = [], end = digits.endIndex
        while end > digits.startIndex {
            let start = digits.index(end, offsetBy: -3, limitedBy: digits.startIndex) ?? digits.startIndex
            groups.insert(digits[start..<end], at: 0); end = start
        }
        return groups.joined(separator: Locale.current.groupingSeparator ?? ",")
    }
}

enum ShieldedWalletBroadcastMode: String, Codable, CaseIterable, Identifiable, Sendable {
    case relayAdapt7702 = "relay_adapt_7702", publicBroadcaster = "public_broadcaster", selfEoa = "self_eoa"
    var id: Self { self }
    var title: String { switch self { case .relayAdapt7702: "Sponsored EIP-7702"; case .publicBroadcaster: "Gasless broadcaster"; case .selfEoa: "Self-broadcast" } }
}

struct ShieldedBroadcasterFallback: Codable, Equatable, Sendable { let url, railgunAddress: String }
struct ShieldedBroadcasterSpec: Codable, Equatable, Sendable {
    let url, railgunAddress, feeToken, feeAmount, maxFeeCap: String; let fallbackBroadcasters: [ShieldedBroadcasterFallback]?
    init(url: String, railgunAddress: String, feeToken: String, feeAmount: String, maxFeeCap: String, fallbackBroadcasters: [ShieldedBroadcasterFallback]? = nil) {
        self.url = url; self.railgunAddress = railgunAddress; self.feeToken = feeToken; self.feeAmount = feeAmount; self.maxFeeCap = maxFeeCap
        self.fallbackBroadcasters = fallbackBroadcasters?.isEmpty == true ? nil : fallbackBroadcasters
    }
}
struct ShieldedRelayAdapt7702Spec: Codable, Equatable, Sendable { let contract, builderRpc, maxCoinbaseTip: String }
struct ShieldedBroadcastOptions: Codable, Equatable, Sendable {
    let mode: ShieldedWalletBroadcastMode; let broadcaster: ShieldedBroadcasterSpec?; let relayAdapt7702: ShieldedRelayAdapt7702Spec?; let retryRecoveryKey: String?
    static let selfEoa = ShieldedBroadcastOptions(mode: .selfEoa, broadcaster: nil, relayAdapt7702: nil, retryRecoveryKey: nil)
}
struct ShieldedOracleSanity: Decodable, Equatable, Sendable { let source, fairGasFee, maxAllowedFee: String; let verified: Bool }
struct ShieldedArtifactStatus: Decodable, Equatable, Sendable { let ready: Bool; let cachedCircuits, missingCircuits: [String]; let pinnedCommit: String }
struct ShieldedArtifactProgress: Decodable, Equatable, Sendable { let circuit: String; let done, total: UInt64 }

struct ShieldedWalletOpened: Decodable {
    let walletID, privateAddress: String; let publicAddress: String?; let canSend: Bool; let snapshot: ShieldedWalletSnapshot?
    let artifacts: ShieldedArtifactStatus; let poiPosture: String; let rpcQuorumCount: Int; let syncedBlock: UInt64?; let pendingRecoveryKeys: [String]?
}

struct ShieldedWalletSnapshot: Decodable {
    let block: UInt64; let privateTokens: [Private]; let publicTokens: [Public]
    enum CodingKeys: String, CodingKey { case block; case privateTokens = "private"; case publicTokens = "public" }
    struct Private: Decodable { let token, symbol: String; let decimals: Int; let available, pending: ShieldedUnits }
    struct Public: Decodable { let token: String?; let symbol: String; let decimals: Int; let amount: ShieldedUnits }
}

struct ShieldedWalletAction: Codable {
    enum Kind: String, Codable, Identifiable { case deposit, send, withdraw; var id: Self { self } }
    let kind: Kind; let token: String?; let amount: ShieldedUnits; let to: String?
    enum CodingKeys: CodingKey { case kind, token, amount, to }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(kind, forKey: .kind); try c.encode(token, forKey: .token); try c.encode(amount, forKey: .amount); try c.encodeIfPresent(to, forKey: .to)
    }
    func matches(_ other: Self) -> Bool {
        kind == other.kind && amount == other.amount && token?.lowercased() == other.token?.lowercased() && to?.lowercased() == other.to?.lowercased()
    }
}

struct ShieldedQuote {
    let raw: Data; let terms: Terms
    struct Terms: Decodable {
        let action: ShieldedWalletAction; let protocolFee, arrives, networkFee: ShieldedUnits
        let broadcastMode: ShieldedWalletBroadcastMode?; let broadcaster: ShieldedBroadcasterSpec?
        let relayAdapt7702: ShieldedRelayAdapt7702Spec?; let oracleSanity: ShieldedOracleSanity?
    }
}

struct ShieldedWalletSent: Decodable {
    let transactions: [String]; let snapshot: ShieldedWalletSnapshot; let broadcastMode: ShieldedWalletBroadcastMode?
    let recoveryKey, broadcasterUsedUrl: String?; let broadcasterFailoverAttempts: Int?
}
struct ShieldedWalletSyncProgress: Decodable { let block, target: UInt64 }
enum ShieldedWalletSendStep: String, Decodable { case proving, sending, confirming }
struct ShieldedWalletSendProgress: Decodable { let step: ShieldedWalletSendStep }
struct ShieldedWalletFailure: Error, Decodable { let code, message: String }

struct AllocatedEphemeralRecipient: Decodable, Sendable { let addressIndex: UInt32; let address, purpose: String; static func decodeRPC(_ d: Data) throws -> Self { try JSONDecoder().decode(Self.self, from: d) } }
struct PrivacyPoolsPhase2PlanRequest: Encodable, Sendable {
    let opId, target, scheme, mainEoaAddress, freshEphemeralAddress: String; let ephemeralIndex: UInt32; let usedEphemeralAddresses: [String]; let payToAddress: String; let facilitatorAddress: String?
    let ppUsdcSharesRaw, liveExchangeRateMicroUsdcPerShare: UInt64; let maxSlippageBps: UInt32; let x402AmountMicroUsdc, maxTurnCapMicroUsdc, timeoutSeconds: UInt64; let hasUnsettledX402Guard, baseProductionCeremonyVerified: Bool
    func encodeRPC() throws -> Data { try JSONEncoder().encode(self) }
}
struct PrivacyPoolsPhase2PlanReply: Decodable, Sendable {
    let opId: String; let chainId: UInt64; let target, scheme, ppRouterAddress, freshEphemeralAddress: String; let ephemeralIndex: UInt32; let payToAddress: String
    let expectedUnderlyingMicroUsdc, minUnderlyingOutMicroUsdc, x402AmountMicroUsdc: UInt64; let requiresEphemeralEth: Bool; let planSha256, honestScopeNote: String
    static func decodeRPC(_ d: Data) throws -> Self { try JSONDecoder().decode(Self.self, from: d) }
}

enum ShieldedWalletJSON {
    static func object(_ fields: [(key: String, value: Data)]) -> Data {
        var line = Data("{".utf8)
        for (i, f) in fields.enumerated() {
            if i > 0 { line.append(UInt8(ascii: ",")) }
            line.append(contentsOf: "\"\(f.key)\":".utf8); line.append(f.value)
        }
        line.append(UInt8(ascii: "}")); return line
    }
    static func value(_ value: some Encodable) throws -> Data { try JSONEncoder().encode(value) }
    static func split(_ line: Data) -> (key: String, value: Data)? {
        guard let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any], obj.count == 1, let key = obj.keys.first else { return nil }
        let bytes = [UInt8](line), quoted = Array("\"\(key)\"".utf8)
        guard let open = bytes.firstIndex(of: UInt8(ascii: "{")), let close = bytes.lastIndex(of: UInt8(ascii: "}")) else { return nil }
        func skipSpace(from idx: Int) -> Int { var i = idx; while i < close, [0x20, 0x09, 0x0a, 0x0d].contains(bytes[i]) { i += 1 }; return i }
        var i = skipSpace(from: open + 1)
        guard bytes[i..<close].starts(with: quoted) else { return nil }
        i = skipSpace(from: i + quoted.count)
        guard i < close, bytes[i] == UInt8(ascii: ":") else { return nil }
        return (key, Data(bytes[(i + 1)..<close]))
    }
}
