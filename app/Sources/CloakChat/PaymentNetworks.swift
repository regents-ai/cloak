import Foundation

public enum PaymentProtocol: String, Codable, Hashable, Sendable, CaseIterable {
    case zkapiETHDeposit = "zkapi_eth_deposit"
    case x402, mpp
    case circleCCTP = "circle_cctp"
    case circleGateway = "circle_gateway"
    case relay

    public var label: String {
        switch self {
        case .zkapiETHDeposit: "zkAPI ETH Deposit"; case .x402: "x402"; case .mpp: "MPP"
        case .circleCCTP: "Circle CCTP"; case .circleGateway: "Circle Gateway"; case .relay: "Relay Protocol"
        }
    }
}

public struct PaymentNetwork: Codable, Equatable, Hashable, Identifiable, Sendable {
    public enum ID: String, Codable, CaseIterable, Hashable, Sendable { case ethereum, base, tempo, arc }

    public let id: ID
    public let name: String
    public let chainID: UInt64
    public let circleDomain: UInt32?
    public let rpcURL, nativeAsset: String
    public let nativeDecimals: Int
    public let stableAsset: String
    public let erc20StableDecimals: Int
    public let supportedProtocols: [PaymentProtocol]
    public let gatewayStandardDepositETA: String?
    public let supportsOnChainPrivacy: Bool
    public let roleSummary: String

    public static let arcTestnetChainID: UInt64 = 5_042_002

    public static let ethereum = PaymentNetwork(
        id: .ethereum, name: "Ethereum", chainID: 1, circleDomain: 0, rpcURL: "https://ethereum-rpc.publicnode.com",
        nativeAsset: "ETH", nativeDecimals: 18, stableAsset: "USDC", erc20StableDecimals: 6,
        supportedProtocols: [.zkapiETHDeposit, .circleCCTP, .circleGateway], gatewayStandardDepositETA: "~13–19 min",
        supportsOnChainPrivacy: false, roleSummary: "ETH deposits for unlinkable Anon Inference; USDC transfers via CCTP/Gateway.")

    public static let base = PaymentNetwork(
        id: .base, name: "Base", chainID: 8453, circleDomain: 6, rpcURL: "https://mainnet.base.org",
        nativeAsset: "ETH", nativeDecimals: 18, stableAsset: "USDC", erc20StableDecimals: 6,
        supportedProtocols: [.x402, .circleCCTP, .circleGateway], gatewayStandardDepositETA: "~13–19 min",
        supportsOnChainPrivacy: false, roleSummary: "Base USDC x402 payments (Venice & merchant services) and CCTP/Gateway funding.")

    public static let tempo = PaymentNetwork(
        id: .tempo, name: "Tempo", chainID: 4217, circleDomain: nil, rpcURL: "https://rpc.tempo.xyz",
        nativeAsset: "USDC.e", nativeDecimals: 6, stableAsset: "USDC.e", erc20StableDecimals: 6,
        supportedProtocols: [.mpp], gatewayStandardDepositETA: nil, supportsOnChainPrivacy: false,
        roleSummary: "Boundless MPP token inference adapter using Tempo USDC.e (dedicated adapter, outside Circle CCTP).")

    public static let arc = PaymentNetwork(
        id: .arc, name: "Arc", chainID: 5042, circleDomain: 26, rpcURL: "https://rpc.mainnet.arc.io",
        nativeAsset: "USDC", nativeDecimals: 18, stableAsset: "USDC", erc20StableDecimals: 6,
        supportedProtocols: [.x402, .circleCCTP, .circleGateway], gatewayStandardDepositETA: "~0.5 sec",
        supportsOnChainPrivacy: false,
        roleSummary: "USDC-gas operating balances, bounded agent purchases, and x402 service settlement (public ledger — not anonymous).")

    public static let all: [PaymentNetwork] = [.ethereum, .base, .tempo, .arc]

    public static func network(for id: ID) -> PaymentNetwork {
        switch id { case .ethereum: .ethereum; case .base: .base; case .tempo: .tempo; case .arc: .arc }
    }
    public static func network(chainID: UInt64) -> PaymentNetwork? { all.first { $0.chainID == chainID } }
    public static func network(circleDomain: UInt32) -> PaymentNetwork? { all.first { $0.circleDomain == circleDomain } }
}

public struct ArcUSDC: Codable, Equatable, Hashable, Comparable, Sendable {
    public let microUnits: UInt64
    public static let zero = ArcUSDC(microUnits: 0)
    public static let oneDollar = ArcUSDC(microUnits: 1_000_000)

    public init(microUnits: UInt64) { self.microUnits = microUnits }
    public var erc20Units: UInt64 { microUnits }
    public var nativeWeiDecimalString: String { microUnits > 0 ? "\(microUnits)000000000000" : "0" }

    public static func fromNativeWei(_ decimalString: String) -> ArcUSDC? {
        let trimmed = decimalString.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.allSatisfy(\.isASCII), trimmed.allSatisfy(\.isNumber) else { return nil }
        let stripped = String(trimmed.drop { $0 == "0" })
        if stripped.count <= 12 { return .zero }
        return UInt64(stripped.dropLast(12)).map(ArcUSDC.init(microUnits:))
    }

    public static func parseUSD(_ input: String) -> ArcUSDC? {
        var s = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.hasPrefix("$") { s.removeFirst(); s = s.trimmingCharacters(in: .whitespaces) }
        guard !s.isEmpty, !s.hasPrefix("-") else { return nil }
        let parts = s.split(separator: ".", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count <= 2 else { return nil }
        let rawWhole = String(parts[0]), fracStr = parts.count == 2 ? String(parts[1]) : ""
        let wholeStr: String
        if rawWhole.contains(",") {
            let groups = rawWhole.split(separator: ",", omittingEmptySubsequences: false)
            guard groups.count >= 2, (1...3).contains(groups[0].count), groups[0].allSatisfy({ $0.isASCII && $0.isNumber }),
                  groups.dropFirst().allSatisfy({ $0.count == 3 && $0.allSatisfy({ $0.isASCII && $0.isNumber }) }) else { return nil }
            wholeStr = groups.joined()
        } else {
            wholeStr = rawWhole.isEmpty ? "0" : rawWhole
        }
        guard !(rawWhole.isEmpty && fracStr.isEmpty),
              wholeStr.allSatisfy({ $0.isASCII && $0.isNumber }), fracStr.allSatisfy({ $0.isASCII && $0.isNumber }), fracStr.count <= 6,
              let whole = UInt64(wholeStr),
              let frac = UInt64(fracStr + String(repeating: "0", count: 6 - fracStr.count)) else { return nil }
        let (scaled, ov1) = whole.multipliedReportingOverflow(by: 1_000_000)
        guard !ov1 else { return nil }
        let (total, ov2) = scaled.addingReportingOverflow(frac)
        return ov2 ? nil : ArcUSDC(microUnits: total)
    }

    /// Plain numeric USD representation without currency symbol or commas, preserving up to 6 fractional digits.
    public var plainUSDString: String {
        let dollars = microUnits / 1_000_000, rem = microUnits % 1_000_000
        if rem % 10_000 == 0 { return "\(dollars).\(String(format: "%02llu", rem / 10_000))" }
        var frac = String(format: "%06llu", rem)
        while frac.count > 2 && frac.last == "0" { frac.removeLast() }
        return "\(dollars).\(frac)"
    }

    public var formattedUSD: String {
        let dollars = microUnits / 1_000_000, rem = microUnits % 1_000_000
        let whole = dollars.formatted(.number.grouping(.automatic).locale(Locale(identifier: "en_US")))
        if rem % 10_000 == 0 { return "$\(whole).\(String(format: "%02llu", rem / 10_000))" }
        var frac = String(format: "%06llu", rem)
        while frac.count > 2 && frac.last == "0" { frac.removeLast() }
        return "$\(whole).\(frac)"
    }

    public static func < (lhs: ArcUSDC, rhs: ArcUSDC) -> Bool { lhs.microUnits < rhs.microUnits }
}

public struct ArcTransferDeduplicator: Sendable {
    public struct TransferKey: Hashable, Sendable {
        public let txHash, from, to: String
        public let microUnits: UInt64
        public init(txHash: String, from: String, to: String, microUnits: UInt64) {
            self.txHash = txHash.lowercased(); self.from = from.lowercased(); self.to = to.lowercased(); self.microUnits = microUnits
        }
    }

    private var seen: Set<TransferKey> = []
    public init() {}
    public mutating func recordIfNew(_ key: TransferKey) -> Bool { seen.insert(key).inserted }
}
