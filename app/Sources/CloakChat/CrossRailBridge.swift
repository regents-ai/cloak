import CloakControl
import CloakFFI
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
        struct Req: Encodable { let asset: BridgeAsset; let input: String }
        struct Res: Decodable { let atomic: String? }
        return (try? CloakFFI.invoke("bridge.parse_atomic_amount", params: Req(asset: self, input: input)) as Res)?.atomic
    }

    public func parseStablecoinMicros(_ input: String) -> UInt64? {
        struct Req: Encodable { let asset: BridgeAsset; let input: String }; struct Res: Decodable { let micros: UInt64? }
        return (try? CloakFFI.invoke("bridge.parse_stablecoin_micros", params: Req(asset: self, input: input)) as Res)?.micros
    }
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
    public var formattedETA: String {
        if timeEstimateSeconds <= 1 { return "~1 sec" }
        if timeEstimateSeconds < 60 { return "~\(timeEstimateSeconds.formatted()) sec" }
        let totalMins = timeEstimateSeconds / 60 + (timeEstimateSeconds % 60 >= 30 ? 1 : 0)
        if totalMins < 60 { return "~\(totalMins.formatted()) min" }
        let hours = totalMins / 60, remMins = totalMins % 60
        return remMins == 0 ? "~\(hours.formatted()) hr" : "~\(hours.formatted()) hr \(remMins.formatted()) min"
    }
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
        struct Req: Encodable { let origin, destination: BridgeAsset }; struct Res: Decodable { let notice: String }
        return (try? CloakFFI.invoke("bridge.privacy_notice", params: Req(origin: origin, destination: destination)) as Res)?.notice ?? ""
    }

    public static func circleAlternativeNote(from origin: BridgeAsset, to destination: BridgeAsset) -> String? {
        struct Req: Encodable { let origin, destination: BridgeAsset }; struct Res: Decodable { let note: String? }
        return (try? CloakFFI.invoke("bridge.circle_alternative_note", params: Req(origin: origin, destination: destination)) as Res)?.note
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

public struct CrossRailQuoteParams: Equatable, Sendable {
    public let origin: BridgeAsset
    public let destination: BridgeAsset
    public let amountText: String
    public let recipient: String

    public init(origin: BridgeAsset, destination: BridgeAsset, amountText: String, recipient: String) {
        self.origin = origin; self.destination = destination; self.amountText = amountText; self.recipient = recipient
    }
}

public enum CrossRailQuoteState: Equatable, Sendable {
    case idle
    case quoting(id: UUID, params: CrossRailQuoteParams)
    case quoted(id: UUID, params: CrossRailQuoteParams, quote: RelayBridgeQuote, fetchedAt: Date)
    case executing(id: UUID, params: CrossRailQuoteParams, quote: RelayBridgeQuote)

    public static let maxQuoteAgeSeconds: TimeInterval = 60

    public var isQuoting: Bool { if case .quoting = self { true } else { false } }
    public var isExecuting: Bool { if case .executing = self { true } else { false } }
    public var activeQuote: (params: CrossRailQuoteParams, quote: RelayBridgeQuote)? {
        switch self {
        case .quoted(_, let params, let quote, _), .executing(_, let params, let quote): (params, quote)
        case .idle, .quoting: nil
        }
    }

    @discardableResult
    public mutating func beginQuoting(_ params: CrossRailQuoteParams) -> UUID {
        let id = UUID()
        self = .quoting(id: id, params: params)
        return id
    }

    @discardableResult
    public mutating func acceptQuote(_ quote: RelayBridgeQuote, id: UUID, params: CrossRailQuoteParams, now: Date = .now) -> Bool {
        guard case .quoting(let activeID, let activeParams) = self, activeID == id, activeParams == params else { return false }
        self = .quoted(id: id, params: params, quote: quote, fetchedAt: now)
        return true
    }

    public mutating func failQuoting(id: UUID) -> Bool {
        guard case .quoting(let activeID, _) = self, activeID == id else { return false }
        self = .idle
        return true
    }

    public mutating func invalidateIfInputsChanged(currentParams: CrossRailQuoteParams) {
        switch self {
        case .idle, .executing: break
        case .quoting(_, let params) where params != currentParams: self = .idle
        case .quoted(_, let params, _, _) where params != currentParams: self = .idle
        default: break
        }
    }

    public enum ExecutionRejection: Error, Equatable, Sendable {
        case notQuoted
        case inputsChanged
        case expired
        case permitExpired

        public var message: String {
            switch self {
            case .notQuoted: "Request a fresh live quote before bridging."
            case .inputsChanged: "Bridge route, amount, or recipient changed after quoting. Fetch a fresh quote before confirming."
            case .expired: "This bridge quote has expired. Fetch a fresh quote before confirming."
            case .permitExpired: "The Base USDC permit on this quote has expired. Fetch a fresh quote before confirming."
            }
        }
    }

    public func validateReadyToExecute(currentParams: CrossRailQuoteParams, now: Date = .now) -> Result<(id: UUID, params: CrossRailQuoteParams, quote: RelayBridgeQuote), ExecutionRejection> {
        guard case .quoted(let id, let boundParams, let quote, let fetchedAt) = self else {
            return .failure(.notQuoted)
        }
        guard boundParams == currentParams else {
            return .failure(.inputsChanged)
        }
        if now.timeIntervalSince(fetchedAt) > Self.maxQuoteAgeSeconds {
            return .failure(.expired)
        }
        if let permit = quote.basePermit, Int64(now.timeIntervalSince1970) >= Int64(permit.validBefore) {
            return .failure(.permitExpired)
        }
        return .success((id, boundParams, quote))
    }

    public mutating func beginExecuting(currentParams: CrossRailQuoteParams, now: Date = .now) -> Result<(id: UUID, params: CrossRailQuoteParams, quote: RelayBridgeQuote), ExecutionRejection> {
        switch validateReadyToExecute(currentParams: currentParams, now: now) {
        case .success(let bound):
            self = .executing(id: bound.id, params: bound.params, quote: bound.quote)
            return .success(bound)
        case .failure(let rejection):
            if case .quoted = self { self = .idle }
            return .failure(rejection)
        }
    }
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
