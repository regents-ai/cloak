import CloakControl
import Foundation

public enum BridgeAsset: String, CaseIterable, Identifiable, Codable, Hashable, Sendable {
    case arcUSDC, baseUSDC, tempoUSDCe, ethereumETH

    public var id: Self { self }
    public var network: PaymentNetwork { PaymentNetwork.network(for: networkID) }
    public var chainID: UInt64 { network.chainID }
    public var isUSDStablecoin: Bool { self != .ethereumETH }
    public var networkID: PaymentNetwork.ID { spec.0 }
    public var symbol: String { spec.1 }
    public var displayName: String { spec.2 }
    public var shortLabel: String { spec.3 }
    public var relayDecimals: Int { spec.4 }
    public var gasSummary: String { spec.5 }
    public var defaultPresets: [String] { self == .ethereumETH ? ["0.005", "0.01", "0.02"] : ["5", "10", "20"] }

    private var spec: (PaymentNetwork.ID, String, String, String, Int, String) {
        switch self {
        case .arcUSDC: (.arc, "USDC", "Arc · USDC", "Arc USDC", 18, "Paid in Arc USDC (~$0.001, zero ETH needed)")
        case .baseUSDC: (.base, "USDC", "Venice · Base USDC", "Base USDC", 6, "Gasless EIP-3009 permit ($0.00 Base ETH needed)")
        case .tempoUSDCe: (.tempo, "USDC.e", "Boundless · Tempo USDC.e", "Tempo USDC.e", 6, "Paid in Tempo USDC.e (~$0.0001, zero ETH needed)")
        case .ethereumETH: (.ethereum, "ETH", "Anon Inference · Ethereum ETH", "Ethereum ETH", 18, "Paid in Ethereum ETH from the Anon Inference wallet over Tor")
        }
    }

    public func parseAtomicAmount(_ input: String) -> String? {
        var s = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if isUSDStablecoin, s.hasPrefix("$") { s.removeFirst() }
        s = s.replacingOccurrences(of: ",", with: "")
        guard !s.isEmpty, !s.hasPrefix("-") else { return nil }
        let parts = s.split(separator: ".", maxSplits: 2, omittingEmptySubsequences: false); guard parts.count <= 2 else { return nil }
        let wholeStr = parts[0].isEmpty ? "0" : String(parts[0]), fracStr = parts.count == 2 ? String(parts[1]) : ""
        guard wholeStr.allSatisfy(\.isNumber), fracStr.allSatisfy(\.isNumber), fracStr.count <= (isUSDStablecoin ? 6 : 18) else { return nil }
        let stripped = String((wholeStr + fracStr + String(repeating: "0", count: relayDecimals - fracStr.count)).drop { $0 == "0" })
        return stripped.isEmpty ? nil : stripped
    }

    public func parseStablecoinMicros(_ input: String) -> UInt64? { isUSDStablecoin ? ArcUSDC.parseUSD(input)?.microUnits : nil }
    public static func from(chainID: UInt64) -> BridgeAsset? { allCases.first { $0.chainID == chainID } }
}

public struct RelayBasePermitPayload: Codable, Equatable, Sendable {
    public let to: String, value: String, validAfter: UInt64, validBefore: UInt64, nonce: String, api: String
    public init(to: String, value: String, validAfter: UInt64, validBefore: UInt64, nonce: String, api: String) {
        self.to = to; self.value = value; self.validAfter = validAfter; self.validBefore = validBefore; self.nonce = nonce; self.api = api
    }
}

public struct RelayBridgeQuote: Codable, Equatable, Sendable {
    public enum ExecutionKind: String, Codable, Equatable, Sendable { case depositAddress, baseEip3009Permit }
    public let requestId: String, originChainId: UInt64, destinationChainId: UInt64, executionKind: ExecutionKind
    public let depositAddress: String?, basePermit: RelayBasePermitPayload?
    public let amountInAtomic: String, amountInFormatted: String, amountInSymbol: String, amountInUsd: String
    public let amountOutFormatted: String, amountOutSymbol: String, amountOutUsd: String
    public let relayerFeeUsd: String, gasFeeUsd: String, timeEstimateSeconds: UInt64

    public var originAsset: BridgeAsset? { BridgeAsset.from(chainID: originChainId) }
    public var destinationAsset: BridgeAsset? { BridgeAsset.from(chainID: destinationChainId) }
    public var totalFeeUSD: Decimal { max(0, Self.dec(relayerFeeUsd)) + max(0, Self.dec(gasFeeUsd)) }
    public var inputUSD: Decimal { Self.dec(amountInUsd) }
    public var outputAmountDecimal: Decimal { Self.dec(amountOutFormatted) }
    public var formattedETA: String { timeEstimateSeconds <= 1 ? "~1 sec" : "~\(timeEstimateSeconds) sec" }
    public var formattedTotalFeeUSD: String { let n = NSDecimalNumber(decimal: totalFeeUSD).doubleValue; return String(format: (n < 0.01 && n > 0) ? "$%.4f" : "$%.2f", n) }
    private static func dec(_ s: String) -> Decimal { Decimal(string: s, locale: Locale(identifier: "en_US_POSIX")) ?? 0 }
}

public struct RelayIntentStatus: Codable, Equatable, Sendable {
    public let requestId: String, status: String, inTxHashes: [String], txHashes: [String], details: String?
    public var isTerminalSuccess: Bool { status.lowercased() == "success" }
    public var isTerminalFailure: Bool { ["failure", "failed", "refund", "refunded"].contains(status.lowercased()) }
}

public struct RelayDepositReceipt: Codable, Equatable, Sendable { public let txHash: String, chainId: UInt64, from: String, to: String, amountMicros: Amount }
public struct RelayPermitReceipt: Codable, Equatable, Sendable { public let requestId: String, status: String, chainId: UInt64, from: String, to: String, amountMicros: Amount }

public enum CrossRailBridgePolicy {
    public static let hardMaxFeeUSD: Decimal = 25, maxStandardFeeRatio: Decimal = Decimal(string: "0.15")!, maxMicroFeeRatio: Decimal = Decimal(string: "0.40")!

    public enum Violation: Error, Equatable, Sendable {
        case profileDisabled(SecurityProfile), sameNetwork, networkDisallowed(PaymentNetwork.ID), zeroOutput
        case feeExceedsHardCap(feeUSD: Decimal, capUSD: Decimal), feeRatioTooHigh(feeUSD: Decimal, inputUSD: Decimal), malformedExecutionTarget(String)

        public var message: String {
            switch self {
            case .profileDisabled(let p): "Bridging is off under \(p.title). Choose \(SecurityProfile.privateCloud.title) in Settings → General → Connections to bridge."
            case .sameNetwork: "Choose two different networks to bridge between."
            case .networkDisallowed(let id): "Blocked by Spend Guardrails: \(PaymentNetwork.network(for: id).name) is disabled under Allowed networks."
            case .zeroOutput: "Blocked bridge quote: Relay returned zero output amount."
            case .feeExceedsHardCap(let fee, let cap): "Blocked bridge quote: estimated bridge fee ($\(fee)) exceeds Cloak's safety cap of $\(cap)."
            case .feeRatioTooHigh(let fee, let input): "Blocked bridge quote: estimated fee ($\(fee)) is disproportionately high for a $\(input) transfer. Try a larger amount or Circle Gateway."
            case .malformedExecutionTarget(let detail): "Blocked bridge quote: \(detail)"
            }
        }
    }

    public static func validate(quote: RelayBridgeQuote, origin: BridgeAsset, destination: BridgeAsset, profile: SecurityProfile, spendPolicy: SpendPolicy) -> Result<Void, Violation> {
        guard profile == .privateCloud else { return .failure(.profileDisabled(profile)) }
        guard origin != destination else { return .failure(.sameNetwork) }
        if spendPolicy.enabled {
            if !spendPolicy.allowedNetworks.contains(origin.networkID) { return .failure(.networkDisallowed(origin.networkID)) }
            if !spendPolicy.allowedNetworks.contains(destination.networkID) { return .failure(.networkDisallowed(destination.networkID)) }
        }
        guard quote.originChainId == origin.chainID, quote.destinationChainId == destination.chainID else { return .failure(.malformedExecutionTarget("Quote chain IDs do not match selected networks.")) }
        guard quote.outputAmountDecimal > 0 else { return .failure(.zeroOutput) }
        let feeUSD = quote.totalFeeUSD, inputUSD = quote.inputUSD
        if feeUSD > hardMaxFeeUSD { return .failure(.feeExceedsHardCap(feeUSD: feeUSD, capUSD: hardMaxFeeUSD)) }
        if inputUSD > 0, feeUSD > inputUSD * (inputUSD >= 5 ? maxStandardFeeRatio : maxMicroFeeRatio) { return .failure(.feeRatioTooHigh(feeUSD: feeUSD, inputUSD: inputUSD)) }
        switch quote.executionKind {
        case .depositAddress:
            guard origin != .baseUSDC else { return .failure(.malformedExecutionTarget("Base USDC bridges must use gasless EIP-3009 permits.")) }
            guard let addr = quote.depositAddress, ArcClient.isValidEVMAddress(addr) else { return .failure(.malformedExecutionTarget("Missing or invalid Relay deposit address.")) }
        case .baseEip3009Permit:
            guard origin == .baseUSDC else { return .failure(.malformedExecutionTarget("EIP-3009 permit execution is valid for Base USDC only.")) }
            guard let p = quote.basePermit, ArcClient.isValidEVMAddress(p.to), p.value == quote.amountInAtomic, ArcClient.isValidTxHash(p.nonce) else {
                return .failure(.malformedExecutionTarget("Incomplete or mismatched Base EIP-3009 permit."))
            }
        }
        return .success(())
    }

    public static func privacyNotice(from origin: BridgeAsset, to destination: BridgeAsset) -> String {
        if destination == .ethereumETH { return "Public on-chain bridge via Relay.link: links your \(origin.shortLabel) address to your Anon Inference funding address on-chain. Unlinkable privacy starts after you deposit ETH into Anon Inference." }
        if origin == .ethereumETH { return "Public on-chain bridge via Relay.link: sends ETH from your Anon Inference funding wallet over Tor to a Relay deposit address and delivers \(destination.shortLabel). On-chain addresses are publicly linkable." }
        return "Public on-chain bridge via Relay.link: connects your \(origin.shortLabel) and \(destination.shortLabel) addresses publicly on-chain. Private keys never leave this Mac and Cloak never signs arbitrary calldata."
    }

    public static func circleAlternativeNote(from origin: BridgeAsset, to destination: BridgeAsset) -> String? {
        ((origin == .arcUSDC && destination == .baseUSDC) || (origin == .baseUSDC && destination == .arcUSDC))
            ? "Tip: For Arc ↔ Base USDC without a solver, Circle Gateway (~0.5s) and CCTP V2 are also available under Funds → Arc Bridge." : nil
    }
}

public struct CrossRailBridgeJournal: Sendable {
    public struct Record: Codable, Equatable, Identifiable, Sendable {
        public var id: String { requestId }
        public let requestId: String, origin: BridgeAsset, destination: BridgeAsset, recipient: String, amountInDisplay: String, amountOutDisplay: String, feeUSD: String
        public var status: String, originTxHash: String?, destinationTxHash: String?; public let createdAt: Date

        public init(requestId: String, origin: BridgeAsset, destination: BridgeAsset, recipient: String, amountInDisplay: String, amountOutDisplay: String,
                    feeUSD: String, status: String, originTxHash: String? = nil, destinationTxHash: String? = nil, createdAt: Date = .now) {
            self.requestId = requestId; self.origin = origin; self.destination = destination; self.recipient = recipient; self.amountInDisplay = amountInDisplay
            self.amountOutDisplay = amountOutDisplay; self.feeUSD = feeUSD; self.status = status; self.originTxHash = originTxHash; self.destinationTxHash = destinationTxHash; self.createdAt = createdAt
        }
    }

    public let file: URL
    public init(file: URL) { self.file = file }
    private var store: QuarantinedJSONJournal<[Record]> { QuarantinedJSONJournal(file: file, label: "cross-rail bridge journal", empty: []) { Array($0.prefix(15)) } }
    public func loadChecked() -> (records: [Record], corruption: CorruptLedgerState?) { let r = store.loadChecked(); return (r.payload, r.corruption) }
    public func load() -> [Record] { loadChecked().records }
    public func save(_ records: [Record]) { store.save(records) }
    @discardableResult public func acknowledgeAndResetCorruptJournal() -> URL? { store.acknowledgeAndResetCorruptJournal() }
}

public enum CrossRailBridgeClient {
    public static func quote(from origin: BridgeAsset, to destination: BridgeAsset, user: String, recipient: String, amountAtomic: String, exchange: Exchange) async throws(RemoteStop) -> RelayBridgeQuote {
        guard origin != destination else { throw RemoteStop(code: .failed, detail: "Origin and destination networks must be different.") }
        guard ArcClient.isValidEVMAddress(user), ArcClient.isValidEVMAddress(recipient) else { throw RemoteStop(code: .failed, detail: "Sender and recipient must be valid 0x EVM addresses.") }
        return try await Remote.run(exchange) {
            ["op": "relay_quote", "originChainId": origin.chainID, "destinationChainId": destination.chainID,
             "user": user.trimmingCharacters(in: .whitespacesAndNewlines), "recipient": recipient.trimmingCharacters(in: .whitespacesAndNewlines), "amountAtomic": amountAtomic]
        }
    }

    public static func status(requestId: String, exchange: Exchange) async throws(RemoteStop) -> RelayIntentStatus {
        try await Remote.run(exchange) { ["op": "relay_status", "requestId": requestId.trimmingCharacters(in: .whitespacesAndNewlines)] }
    }

    public static func executeArcDeposit(to depositAddress: String, amountMicros: UInt64, key: @escaping Remote.Key, exchange: Exchange) async throws(RemoteStop) -> RelayDepositReceipt {
        try await Remote.run(exchange) { ["op": "relay_arc_deposit", "key": try Remote.hexKey(key), "to": depositAddress.trimmingCharacters(in: .whitespacesAndNewlines), "amount": String(amountMicros)] }
    }

    public static func executeTempoDeposit(to depositAddress: String, amountMicros: UInt64, key: @escaping Remote.Key, exchange: @escaping Exchange) async throws(RemoteStop) -> RelayDepositReceipt {
        try await TempoGate.shared.run { () async throws(RemoteStop) -> RelayDepositReceipt in
            try await Remote.run(exchange) { ["op": "relay_tempo_deposit", "key": try Remote.hexKey(key), "to": depositAddress.trimmingCharacters(in: .whitespacesAndNewlines), "amount": String(amountMicros)] }
        }
    }

    public static func executeBasePermit(requestId: String, permit: RelayBasePermitPayload, amountMicros: UInt64, key: @escaping Remote.Key, exchange: Exchange) async throws(RemoteStop) -> RelayPermitReceipt {
        try await Remote.run(exchange) {
            ["op": "relay_base_permit", "key": try Remote.hexKey(key), "requestId": requestId, "permitApi": permit.api, "to": permit.to,
             "amount": String(amountMicros), "validAfter": permit.validAfter, "validBefore": permit.validBefore, "nonce": permit.nonce]
        }
    }
}
