import CloakControl
import Foundation

/// The four self-custodial rail assets Cloak bridges across via Relay.link
/// (plus native Circle CCTP V2 / Gateway for Arc ↔ Base USDC).
public enum BridgeAsset: String, CaseIterable, Identifiable, Codable, Hashable, Sendable {
    case arcUSDC
    case baseUSDC
    case tempoUSDCe
    case ethereumETH

    public var id: Self { self }

    public var networkID: PaymentNetwork.ID {
        switch self {
        case .arcUSDC: .arc
        case .baseUSDC: .base
        case .tempoUSDCe: .tempo
        case .ethereumETH: .ethereum
        }
    }

    public var network: PaymentNetwork {
        PaymentNetwork.network(for: networkID)
    }

    public var chainID: UInt64 { network.chainID }

    public var symbol: String {
        switch self {
        case .arcUSDC: "USDC"
        case .baseUSDC: "USDC"
        case .tempoUSDCe: "USDC.e"
        case .ethereumETH: "ETH"
        }
    }

    public var displayName: String {
        switch self {
        case .arcUSDC: "Arc · USDC"
        case .baseUSDC: "Venice · Base USDC"
        case .tempoUSDCe: "Boundless · Tempo USDC.e"
        case .ethereumETH: "Anon Inference · Ethereum ETH"
        }
    }

    public var shortLabel: String {
        switch self {
        case .arcUSDC: "Arc USDC"
        case .baseUSDC: "Base USDC"
        case .tempoUSDCe: "Tempo USDC.e"
        case .ethereumETH: "Ethereum ETH"
        }
    }

    /// Decimals used by Relay `/quote/v2` for this pinned asset.
    public var relayDecimals: Int {
        switch self {
        case .arcUSDC, .ethereumETH: 18
        case .baseUSDC, .tempoUSDCe: 6
        }
    }

    public var isUSDStablecoin: Bool {
        self != .ethereumETH
    }

    public var gasSummary: String {
        switch self {
        case .arcUSDC: "Paid in Arc USDC (~$0.001, zero ETH needed)"
        case .baseUSDC: "Gasless EIP-3009 permit ($0.00 Base ETH needed)"
        case .tempoUSDCe: "Paid in Tempo USDC.e (~$0.0001, zero ETH needed)"
        case .ethereumETH: "Paid in Ethereum ETH from the Anon Inference wallet over Tor"
        }
    }

    public var defaultPresets: [String] {
        switch self {
        case .ethereumETH: ["0.005", "0.01", "0.02"]
        case .arcUSDC, .baseUSDC, .tempoUSDCe: ["5", "10", "20"]
        }
    }

    /// Parses a human amount (e.g. `"5.25"` USDC or `"0.005"` ETH) into exact
    /// base-10 integer atomic units for Relay `/quote/v2` without floating-point drift.
    public func parseAtomicAmount(_ input: String) -> String? {
        var s = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if isUSDStablecoin, s.hasPrefix("$") { s.removeFirst() }
        s = s.replacingOccurrences(of: ",", with: "")
        guard !s.isEmpty, !s.hasPrefix("-") else { return nil }
        let parts = s.split(separator: ".", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count <= 2 else { return nil }
        let wholeStr = parts[0].isEmpty ? "0" : String(parts[0])
        let fracStr = parts.count == 2 ? String(parts[1]) : ""
        let maxFrac = isUSDStablecoin ? 6 : 18
        guard wholeStr.allSatisfy(\.isNumber), fracStr.allSatisfy(\.isNumber), fracStr.count <= maxFrac else {
            return nil
        }
        let paddedFrac = fracStr + String(repeating: "0", count: relayDecimals - fracStr.count)
        let combined = wholeStr + paddedFrac
        let stripped = String(combined.drop(while: { $0 == "0" }))
        guard !stripped.isEmpty else { return nil }
        return stripped
    }

    /// Parses a USD stablecoin amount into exact 6-decimal micro-units (returns nil for ETH).
    public func parseStablecoinMicros(_ input: String) -> UInt64? {
        guard isUSDStablecoin else { return nil }
        return ArcUSDC.parseUSD(input)?.microUnits
    }

    public static func from(chainID: UInt64) -> BridgeAsset? {
        allCases.first { $0.chainID == chainID }
    }
}

/// Verified EIP-3009 gasless permit payload returned for Base USDC origin quotes.
public struct RelayBasePermitPayload: Codable, Equatable, Sendable {
    public let to: String
    public let value: String
    public let validAfter: UInt64
    public let validBefore: UInt64
    public let nonce: String
    public let api: String

    public init(to: String, value: String, validAfter: UInt64, validBefore: UInt64, nonce: String, api: String) {
        self.to = to
        self.value = value
        self.validAfter = validAfter
        self.validBefore = validBefore
        self.nonce = nonce
        self.api = api
    }
}

/// Normalized, security-checked Relay.link cross-rail bridge quote.
public struct RelayBridgeQuote: Codable, Equatable, Sendable {
    public enum ExecutionKind: String, Codable, Equatable, Sendable {
        case depositAddress
        case baseEip3009Permit
    }

    public let requestId: String
    public let originChainId: UInt64
    public let destinationChainId: UInt64
    public let executionKind: ExecutionKind
    public let depositAddress: String?
    public let basePermit: RelayBasePermitPayload?
    public let amountInAtomic: String
    public let amountInFormatted: String
    public let amountInSymbol: String
    public let amountInUsd: String
    public let amountOutFormatted: String
    public let amountOutSymbol: String
    public let amountOutUsd: String
    public let relayerFeeUsd: String
    public let gasFeeUsd: String
    public let timeEstimateSeconds: UInt64

    public var originAsset: BridgeAsset? { BridgeAsset.from(chainID: originChainId) }
    public var destinationAsset: BridgeAsset? { BridgeAsset.from(chainID: destinationChainId) }

    public var totalFeeUSD: Decimal {
        let relayer = Decimal(string: relayerFeeUsd, locale: Locale(identifier: "en_US_POSIX")) ?? 0
        let gas = Decimal(string: gasFeeUsd, locale: Locale(identifier: "en_US_POSIX")) ?? 0
        return max(0, relayer) + max(0, gas)
    }

    public var inputUSD: Decimal {
        Decimal(string: amountInUsd, locale: Locale(identifier: "en_US_POSIX")) ?? 0
    }

    public var outputAmountDecimal: Decimal {
        Decimal(string: amountOutFormatted, locale: Locale(identifier: "en_US_POSIX")) ?? 0
    }

    public var formattedETA: String {
        timeEstimateSeconds <= 1 ? "~1 sec" : "~\(timeEstimateSeconds) sec"
    }

    public var formattedTotalFeeUSD: String {
        let num = NSDecimalNumber(decimal: totalFeeUSD).doubleValue
        if num < 0.01 && num > 0 {
            return String(format: "$%.4f", num)
        }
        return String(format: "$%.2f", num)
    }
}

/// Live settlement status returned by `GET https://api.relay.link/intents/status/v3`.
public struct RelayIntentStatus: Codable, Equatable, Sendable {
    public let requestId: String
    public let status: String
    public let inTxHashes: [String]
    public let txHashes: [String]
    public let details: String?

    public var isTerminalSuccess: Bool {
        status.lowercased() == "success"
    }

    public var isTerminalFailure: Bool {
        let lower = status.lowercased()
        return lower == "failure" || lower == "failed" || lower == "refund" || lower == "refunded"
    }
}

public struct RelayDepositReceipt: Codable, Equatable, Sendable {
    public let txHash: String
    public let chainId: UInt64
    public let from: String
    public let to: String
    public let amountMicros: Amount
}

public struct RelayPermitReceipt: Codable, Equatable, Sendable {
    public let requestId: String
    public let status: String
    public let chainId: UInt64
    public let from: String
    public let to: String
    public let amountMicros: Amount
}

/// Deterministic, fail-closed safety guardrails for Cross-Rail Bridge quotes.
public enum CrossRailBridgePolicy {
    /// Absolute maximum fee Cloak allows on a single bridge quote ($25 USD).
    public static let hardMaxFeeUSD: Decimal = 25
    /// Max fee ratio for transfers >= $5 (15%).
    public static let maxStandardFeeRatio: Decimal = Decimal(string: "0.15")!
    /// Max fee ratio for micro transfers < $5 (40%, e.g. $2 transfer paying $0.30 L1 ETH gas).
    public static let maxMicroFeeRatio: Decimal = Decimal(string: "0.40")!

    public enum Violation: Error, Equatable, Sendable {
        case profileDisabled(SecurityProfile)
        case sameNetwork
        case networkDisallowed(PaymentNetwork.ID)
        case zeroOutput
        case feeExceedsHardCap(feeUSD: Decimal, capUSD: Decimal)
        case feeRatioTooHigh(feeUSD: Decimal, inputUSD: Decimal)
        case malformedExecutionTarget(String)

        public var message: String {
            switch self {
            case .profileDisabled(let profile):
                "Bridging is off under \(profile.title). Choose \(SecurityProfile.privateCloud.title) in Settings → General → Connections to bridge."
            case .sameNetwork:
                "Choose two different networks to bridge between."
            case .networkDisallowed(let id):
                "Blocked by Spend Guardrails: \(PaymentNetwork.network(for: id).name) is disabled under Allowed networks."
            case .zeroOutput:
                "Blocked bridge quote: Relay returned zero output amount."
            case .feeExceedsHardCap(let fee, let cap):
                "Blocked bridge quote: estimated bridge fee ($\(fee)) exceeds Cloak's safety cap of $\(cap)."
            case .feeRatioTooHigh(let fee, let input):
                "Blocked bridge quote: estimated fee ($\(fee)) is disproportionately high for a $\(input) transfer. Try a larger amount or Circle Gateway."
            case .malformedExecutionTarget(let detail):
                "Blocked bridge quote: \(detail)"
            }
        }
    }

    /// Validates a live Relay quote against Security Profile, Spend Guardrails,
    /// execution target integrity, and fee ceilings BEFORE any signing occurs.
    public static func validate(
        quote: RelayBridgeQuote,
        origin: BridgeAsset,
        destination: BridgeAsset,
        profile: SecurityProfile,
        spendPolicy: SpendPolicy
    ) -> Result<Void, Violation> {
        guard profile == .privateCloud else {
            return .failure(.profileDisabled(profile))
        }
        guard origin != destination else {
            return .failure(.sameNetwork)
        }
        if spendPolicy.enabled {
            if !spendPolicy.allowedNetworks.contains(origin.networkID) {
                return .failure(.networkDisallowed(origin.networkID))
            }
            if !spendPolicy.allowedNetworks.contains(destination.networkID) {
                return .failure(.networkDisallowed(destination.networkID))
            }
        }
        guard quote.originChainId == origin.chainID, quote.destinationChainId == destination.chainID else {
            return .failure(.malformedExecutionTarget("Quote chain IDs do not match selected networks."))
        }
        guard quote.outputAmountDecimal > 0 else {
            return .failure(.zeroOutput)
        }
        let feeUSD = quote.totalFeeUSD
        if feeUSD > hardMaxFeeUSD {
            return .failure(.feeExceedsHardCap(feeUSD: feeUSD, capUSD: hardMaxFeeUSD))
        }
        let inputUSD = quote.inputUSD
        if inputUSD > 0 {
            let maxRatio = inputUSD >= 5 ? maxStandardFeeRatio : maxMicroFeeRatio
            if feeUSD > inputUSD * maxRatio {
                return .failure(.feeRatioTooHigh(feeUSD: feeUSD, inputUSD: inputUSD))
            }
        }
        switch quote.executionKind {
        case .depositAddress:
            guard origin != .baseUSDC else {
                return .failure(.malformedExecutionTarget("Base USDC bridges must use gasless EIP-3009 permits."))
            }
            guard let addr = quote.depositAddress, ArcClient.isValidEVMAddress(addr) else {
                return .failure(.malformedExecutionTarget("Missing or invalid Relay deposit address."))
            }
        case .baseEip3009Permit:
            guard origin == .baseUSDC else {
                return .failure(.malformedExecutionTarget("EIP-3009 permit execution is valid for Base USDC only."))
            }
            guard let permit = quote.basePermit,
                ArcClient.isValidEVMAddress(permit.to),
                permit.value == quote.amountInAtomic,
                ArcClient.isValidTxHash(permit.nonce)
            else {
                return .failure(.malformedExecutionTarget("Incomplete or mismatched Base EIP-3009 permit."))
            }
        }
        return .success(())
    }

    /// Honest privacy disclosure tailored to the exact origin → destination pair.
    public static func privacyNotice(from origin: BridgeAsset, to destination: BridgeAsset) -> String {
        if destination == .ethereumETH {
            return "Public on-chain bridge via Relay.link: links your \(origin.shortLabel) address to your Anon Inference funding address on-chain. Unlinkable privacy starts after you deposit ETH into Anon Inference."
        }
        if origin == .ethereumETH {
            return "Public on-chain bridge via Relay.link: sends ETH from your Anon Inference funding wallet over Tor to a Relay deposit address and delivers \(destination.shortLabel). On-chain addresses are publicly linkable."
        }
        return "Public on-chain bridge via Relay.link: connects your \(origin.shortLabel) and \(destination.shortLabel) addresses publicly on-chain. Private keys never leave this Mac and Cloak never signs arbitrary calldata."
    }

    /// Notes when Circle CCTP V2 / Gateway is also available as a native zero-solver USDC option.
    public static func circleAlternativeNote(from origin: BridgeAsset, to destination: BridgeAsset) -> String? {
        if (origin == .arcUSDC && destination == .baseUSDC) || (origin == .baseUSDC && destination == .arcUSDC) {
            return "Tip: For Arc ↔ Base USDC without a solver, Circle Gateway (~0.5s) and CCTP V2 are also available under Funds → Arc Bridge."
        }
        return nil
    }
}

/// Persistent owner-only journal of cross-rail Relay.link transfers so users can
/// inspect and re-check settlement status across app restarts.
public struct CrossRailBridgeJournal: Sendable {
    public struct Record: Codable, Equatable, Identifiable, Sendable {
        public var id: String { requestId }
        public let requestId: String
        public let origin: BridgeAsset
        public let destination: BridgeAsset
        public let recipient: String
        public let amountInDisplay: String
        public let amountOutDisplay: String
        public let feeUSD: String
        public var status: String
        public var originTxHash: String?
        public var destinationTxHash: String?
        public let createdAt: Date

        public init(
            requestId: String,
            origin: BridgeAsset,
            destination: BridgeAsset,
            recipient: String,
            amountInDisplay: String,
            amountOutDisplay: String,
            feeUSD: String,
            status: String,
            originTxHash: String? = nil,
            destinationTxHash: String? = nil,
            createdAt: Date = .now
        ) {
            self.requestId = requestId
            self.origin = origin
            self.destination = destination
            self.recipient = recipient
            self.amountInDisplay = amountInDisplay
            self.amountOutDisplay = amountOutDisplay
            self.feeUSD = feeUSD
            self.status = status
            self.originTxHash = originTxHash
            self.destinationTxHash = destinationTxHash
            self.createdAt = createdAt
        }
    }

    public let file: URL

    public init(file: URL) {
        self.file = file
    }

    /// Loads the persisted cross-rail bridge journal, quarantining unreadable/corrupt
    /// JSON bytes into a `0o600` sibling `.corrupt-*` file without clobbering the
    /// original file on disk.
    public func loadChecked() -> (records: [Record], corruption: CorruptLedgerState?) {
        guard FileManager.default.fileExists(atPath: file.path) else {
            return ([], nil)
        }
        let data: Data
        do {
            data = try Data(contentsOf: file)
        } catch {
            return (
                [],
                CorruptLedgerState(
                    quarantinedFile: nil,
                    detectedAt: .now,
                    reason: "unreadable cross-rail bridge journal: \(error.localizedDescription)")
            )
        }
        if let decoded = try? JSONDecoder().decode([Record].self, from: data) {
            return (decoded, nil)
        }
        let backupURL = Self.ensureQuarantinedCorruptBytes(data, beside: file)
        return (
            [],
            CorruptLedgerState(
                quarantinedFile: backupURL,
                detectedAt: .now,
                reason: "corrupt JSON cross-rail bridge journal (\(data.count) bytes)")
        )
    }

    public func load() -> [Record] {
        loadChecked().records
    }

    /// Persists `records` atomically at `0o600`. Refuses to overwrite an unreadable
    /// or corrupt journal on disk until explicit recovery via `acknowledgeAndResetCorruptJournal()`.
    public func save(_ records: [Record]) {
        if FileManager.default.fileExists(atPath: file.path) {
            guard let existing = try? Data(contentsOf: file),
                (try? JSONDecoder().decode([Record].self, from: existing)) != nil
            else {
                if let corruptBytes = try? Data(contentsOf: file) {
                    _ = Self.ensureQuarantinedCorruptBytes(corruptBytes, beside: file)
                }
                return
            }
        }
        let bounded = Array(records.prefix(15))
        try? Places.makeOwnerOnly(file.deletingLastPathComponent())
        guard let data = try? JSONEncoder().encode(bounded) else { return }
        try? Places.writeOwnerOnlyAtomically(data, to: file)
    }

    /// Explicit recovery path after a corrupt journal has been quarantined.
    @discardableResult
    public func acknowledgeAndResetCorruptJournal() -> URL? {
        var backupURL: URL?
        if let corruptBytes = try? Data(contentsOf: file),
            (try? JSONDecoder().decode([Record].self, from: corruptBytes)) == nil
        {
            backupURL = Self.ensureQuarantinedCorruptBytes(corruptBytes, beside: file)
        } else {
            backupURL = Self.existingQuarantineFile(beside: file)
        }
        try? Places.makeOwnerOnly(file.deletingLastPathComponent())
        if let data = try? JSONEncoder().encode([Record]()) {
            try? Places.writeOwnerOnlyAtomically(data, to: file)
        }
        return backupURL
    }

    private static func existingQuarantineFile(beside file: URL, matching data: Data? = nil) -> URL? {
        let dir = file.deletingLastPathComponent()
        let stem = file.deletingPathExtension().lastPathComponent
        let prefix = "\(stem).corrupt-"
        guard let items = try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil) else {
            return nil
        }
        for item in items.sorted(by: { $0.lastPathComponent > $1.lastPathComponent })
            where item.lastPathComponent.hasPrefix(prefix)
        {
            if let data {
                if (try? Data(contentsOf: item)) == data { return item }
            } else {
                return item
            }
        }
        return nil
    }

    private static func ensureQuarantinedCorruptBytes(_ data: Data, beside file: URL) -> URL? {
        if let existing = existingQuarantineFile(beside: file, matching: data) {
            return existing
        }
        let dir = file.deletingLastPathComponent()
        try? Places.makeOwnerOnly(dir)
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withFullDate, .withTime, .withDashSeparatorInDate]
        let stamp = formatter.string(from: .now).replacingOccurrences(of: ":", with: "-")
        let stem = file.deletingPathExtension().lastPathComponent
        let ext = file.pathExtension.isEmpty ? "json" : file.pathExtension
        let suffix = UUID().uuidString.prefix(8).lowercased()
        let backupURL = dir.appending(path: "\(stem).corrupt-\(stamp)-\(suffix).\(ext)")
        do {
            try Places.writeOwnerOnlyAtomically(data, to: backupURL)
            return backupURL
        } catch {
            return nil
        }
    }
}

/// Live Relay.link cross-rail client backed by Cloak's audited Rust `cloak-sender`.
public enum CrossRailBridgeClient {
    public static func quote(
        from origin: BridgeAsset,
        to destination: BridgeAsset,
        user: String,
        recipient: String,
        amountAtomic: String,
        exchange: Exchange
    ) async throws(RemoteStop) -> RelayBridgeQuote {
        guard origin != destination else {
            throw RemoteStop(code: .failed, detail: "Origin and destination networks must be different.")
        }
        guard ArcClient.isValidEVMAddress(user), ArcClient.isValidEVMAddress(recipient) else {
            throw RemoteStop(code: .failed, detail: "Sender and recipient must be valid 0x EVM addresses.")
        }
        return try await Remote.run(exchange) {
            [
                "op": "relay_quote",
                "originChainId": origin.chainID,
                "destinationChainId": destination.chainID,
                "user": user.trimmingCharacters(in: .whitespacesAndNewlines),
                "recipient": recipient.trimmingCharacters(in: .whitespacesAndNewlines),
                "amountAtomic": amountAtomic,
            ]
        }
    }

    public static func status(
        requestId: String,
        exchange: Exchange
    ) async throws(RemoteStop) -> RelayIntentStatus {
        try await Remote.run(exchange) {
            [
                "op": "relay_status",
                "requestId": requestId.trimmingCharacters(in: .whitespacesAndNewlines),
            ]
        }
    }

    public static func executeArcDeposit(
        to depositAddress: String,
        amountMicros: UInt64,
        key: @escaping Remote.Key,
        exchange: Exchange
    ) async throws(RemoteStop) -> RelayDepositReceipt {
        try await Remote.run(exchange) {
            [
                "op": "relay_arc_deposit",
                "key": try Remote.hexKey(key),
                "to": depositAddress.trimmingCharacters(in: .whitespacesAndNewlines),
                "amount": String(amountMicros),
            ]
        }
    }

    public static func executeTempoDeposit(
        to depositAddress: String,
        amountMicros: UInt64,
        key: @escaping Remote.Key,
        exchange: @escaping Exchange
    ) async throws(RemoteStop) -> RelayDepositReceipt {
        try await TempoGate.shared.run { () async throws(RemoteStop) -> RelayDepositReceipt in
            try await Remote.run(exchange) {
                [
                    "op": "relay_tempo_deposit",
                    "key": try Remote.hexKey(key),
                    "to": depositAddress.trimmingCharacters(in: .whitespacesAndNewlines),
                    "amount": String(amountMicros),
                ]
            }
        }
    }

    public static func executeBasePermit(
        requestId: String,
        permit: RelayBasePermitPayload,
        amountMicros: UInt64,
        key: @escaping Remote.Key,
        exchange: Exchange
    ) async throws(RemoteStop) -> RelayPermitReceipt {
        try await Remote.run(exchange) {
            [
                "op": "relay_base_permit",
                "key": try Remote.hexKey(key),
                "requestId": requestId,
                "permitApi": permit.api,
                "to": permit.to,
                "amount": String(amountMicros),
                "validAfter": permit.validAfter,
                "validBefore": permit.validBefore,
                "nonce": permit.nonce,
            ]
        }
    }
}
