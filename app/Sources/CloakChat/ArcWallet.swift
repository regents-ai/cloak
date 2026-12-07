import CloakControl
import Foundation

/// Verified mainnet contract addresses for Arc (`chainID: 5042`, Circle domain `26`),
/// Base (`chainID: 8453`, Circle domain `6`), and Circle CCTP V2 / Gateway.
public enum CircleContracts {
    public static let arcUSDC = "0x3600000000000000000000000000000000000000"
    public static let baseUSDC = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"
    public static let ethereumUSDC = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"

    public static let tokenMessengerV2 = "0x28b5a0e9C621a5BadaA536219b3a228C8168cf5d"
    public static let messageTransmitterV2 = "0x81D40F21F12A8F0E3252Bccb954D722d4c464B64"
    public static let gatewayWallet = "0x77777777Dcc4d5A8B6E418Fd04D8997ef11000eE"
    public static let gatewayMinter = "0x2222222d7164433c4C09B0b0D809a9b52C04C205"

    public static let fastTransferFinalityThreshold: UInt32 = 1000
    public static let standardFinalityThreshold: UInt32 = 2000
}

/// Live on-chain status for an Arc Mainnet (`chainID: 5042`) wallet alongside
/// its Circle Gateway unified balances and CCTP V2 Arc → Base fee quote.
public struct ArcStatus: Sendable, Equatable, Decodable {
    public let chainId: UInt64
    public let blockNumber: UInt64
    /// 18-decimal Arc native USDC balance string from `eth_getBalance`.
    public let nativeWei: String
    /// 6-decimal Arc ERC-20 USDC balance (`0x3600...0000`).
    public let erc20Units: Amount
    /// Optional Base Mainnet (`8453`) 6-decimal USDC balance for the same address.
    public let baseUsdcUnits: Amount?
    /// Unified Circle Gateway balance deposited on Arc (domain 26).
    public let gatewayArcUnits: Amount
    /// Unified Circle Gateway balance deposited on Base (domain 6).
    public let gatewayBaseUnits: Amount
    /// Unified Circle Gateway balance deposited on Ethereum (domain 0).
    public let gatewayEthUnits: Amount
    /// Live Circle IRIS v2 Arc → Base fast-transfer fee in basis points (`0` when free).
    public let cctpArcToBaseFastFeeBps: UInt64?

    /// Exact 6-decimal `ArcUSDC` converted from the 18-decimal native balance.
    public var nativeUSDC: ArcUSDC {
        ArcUSDC.fromNativeWei(nativeWei) ?? .zero
    }

    /// Exact 6-decimal `ArcUSDC` from Arc's ERC-20 USDC contract.
    public var erc20USDC: ArcUSDC {
        ArcUSDC(microUnits: erc20Units.units)
    }

    /// Total unified Circle Gateway USDC across Arc, Base, and Ethereum.
    public var gatewayTotalUSDC: ArcUSDC {
        let ab = gatewayArcUnits.units.addingReportingOverflow(gatewayBaseUnits.units)
        let first = ab.overflow ? UInt64.max : ab.partialValue
        let abc = first.addingReportingOverflow(gatewayEthUnits.units)
        return ArcUSDC(microUnits: abc.overflow ? UInt64.max : abc.partialValue)
    }
}

/// Result of a live Arc ERC-20 USDC transfer (`chainID: 5042`).
public struct ArcTransferReceipt: Sendable, Equatable, Decodable {
    public let txHash: String
    public let blockNumber: UInt64?
    public let from: String
    public let to: String
    public let amount: Amount

    public init(txHash: String, blockNumber: UInt64?, from: String, to: String, amount: Amount) {
        self.txHash = txHash
        self.blockNumber = blockNumber
        self.from = from
        self.to = to
        self.amount = amount
    }

    /// Deduplication key preventing double-counting of Arc's mirror ERC-20 + native events.
    public var deduplicationKey: ArcTransferDeduplicator.TransferKey {
        ArcTransferDeduplicator.TransferKey(txHash: txHash, from: from, to: to, microUnits: amount.units)
    }
}

/// Result of a Circle CCTP V2 `TokenMessengerV2.depositForBurn` transaction.
public struct CircleCCTPBurnReceipt: Sendable, Equatable, Decodable {
    public let burnTxHash: String
    public let sourceDomain: UInt32
    public let destinationDomain: UInt32
    public let recipient: String
    public let amount: Amount
    /// `false` if broadcast succeeded and `burnTxHash` was captured, but receipt lookup
    /// timed out over RPC (safe to journal and poll IRIS v2 directly).
    public let confirmed: Bool?

    public init(
        burnTxHash: String,
        sourceDomain: UInt32,
        destinationDomain: UInt32,
        recipient: String,
        amount: Amount,
        confirmed: Bool? = true
    ) {
        self.burnTxHash = burnTxHash
        self.sourceDomain = sourceDomain
        self.destinationDomain = destinationDomain
        self.recipient = recipient
        self.amount = amount
        self.confirmed = confirmed
    }
}

/// Circle IRIS v2 attestation polling response for a CCTP V2 burn.
public struct CircleCCTPAttestation: Sendable, Equatable, Decodable {
    public let status: String
    public let message: String?
    public let attestation: String?
    /// `true` when `MessageTransmitterV2.usedNonces(nonce)` on the destination chain
    /// is already non-zero (e.g., completed by a relayer or prior session).
    public let alreadyMinted: Bool?

    public init(status: String, message: String?, attestation: String?, alreadyMinted: Bool? = nil) {
        self.status = status
        self.message = message
        self.attestation = attestation
        self.alreadyMinted = alreadyMinted
    }

    public var isAlreadyMinted: Bool {
        alreadyMinted == true
    }

    public var isReady: Bool {
        guard !isAlreadyMinted,
            status.lowercased() == "complete",
            let message, message.hasPrefix("0x"), message.count > 2,
            let attestation, attestation.hasPrefix("0x"), attestation.count > 2
        else { return false }
        return true
    }
}

/// Result of a Circle CCTP V2 `MessageTransmitterV2.receiveMessage` mint.
public struct CircleCCTPMintReceipt: Sendable, Equatable, Decodable {
    public let mintTxHash: String
    public let destinationDomain: UInt32
    public let alreadyMinted: Bool?

    public init(mintTxHash: String, destinationDomain: UInt32, alreadyMinted: Bool? = nil) {
        self.mintTxHash = mintTxHash
        self.destinationDomain = destinationDomain
        self.alreadyMinted = alreadyMinted
    }
}

/// Result of a Circle `GatewayWallet.deposit(token, value)` transaction.
public struct CircleGatewayDepositReceipt: Sendable, Equatable, Decodable {
    public let depositTxHash: String
    public let sourceDomain: UInt32
    public let amount: Amount
}

/// Result of a signed Circle Gateway EIP-712 `BurnIntent` transfer (`/v1/transfer`
/// and optional `GatewayMinter.gatewayMint` destination execution).
///
/// Note: When `enableForwarder == true`, Circle's Forwarding Service handles
/// destination minting automatically and may omit top-level `attestation` and
/// `operatorSignature`, returning `transferId` and `totalFeeUSDC`.
public struct CircleGatewayTransferReceipt: Sendable, Equatable, Decodable {
    public let transferId: String?
    public let attestation: String?
    public let operatorSignature: String?
    public let totalFeeUSDC: String?
    public let mintTxHash: String?
    public let sourceDomain: UInt32
    public let destinationDomain: UInt32
    public let amount: Amount
}

/// Live Circle Gateway fee quote from `POST /v1/estimate`.
public struct CircleGatewayEstimate: Sendable, Equatable, Decodable {
    public let baseFeeUSDC: String
    public let forwardingFeeUSDC: String?
    public let totalFeeUSDC: String
    public let totalFeeMicros: Amount
    public let maxBlockHeight: String

    public init(
        baseFeeUSDC: String,
        forwardingFeeUSDC: String?,
        totalFeeUSDC: String,
        totalFeeMicros: Amount,
        maxBlockHeight: String
    ) {
        self.baseFeeUSDC = baseFeeUSDC
        self.forwardingFeeUSDC = forwardingFeeUSDC
        self.totalFeeUSDC = totalFeeUSDC
        self.totalFeeMicros = totalFeeMicros
        self.maxBlockHeight = maxBlockHeight
    }

    /// Safe `maxFee` ceiling with 50% gas headroom above Circle's live quote
    /// (minimum `$0.25`, hard-capped at `$50.00` so a corrupt quote can never drain Gateway).
    public static let hardMaxFeeCeilingMicros: UInt64 = 50_000_000

    public var recommendedMaxFee: ArcUSDC {
        let (tripled, overflow) = totalFeeMicros.units.multipliedReportingOverflow(by: 3)
        let withHeadroom = overflow ? Self.hardMaxFeeCeilingMicros : (tripled / 2)
        return ArcUSDC(microUnits: min(Self.hardMaxFeeCeilingMicros, max(250_000, withHeadroom)))
    }
}

/// Live Circle Gateway transfer forwarding/settlement status from `GET /v1/transfer/{id}`.
public struct CircleGatewayTransferStatus: Sendable, Equatable, Decodable {
    public let transferId: String
    public let status: String
    public let mintTxHash: String?
    public let hasAttestation: Bool
}

/// Crash-safe, owner-only (`0o600`) local journal for in-flight Arc/Circle cross-chain
/// operations (`PAY04`): persists pending CCTP V2 burn hashes and recent Circle Gateway
/// forwarder transfer IDs so quitting or restarting macOS never strands funds mid-bridge.
/// Stores strictly public settlement hashes/amounts — never keys or prompt text.
public struct ArcBridgeJournal: Sendable {
    public struct PendingCCTPBurn: Codable, Equatable, Identifiable, Sendable {
        public let burnTxHash: String
        public let sourceDomain: UInt32
        public let destinationDomain: UInt32
        public let recipient: String
        public let amountMicroUnits: UInt64
        public let createdAt: Date

        public var id: String { burnTxHash.lowercased() }
        public var amount: ArcUSDC { ArcUSDC(microUnits: amountMicroUnits) }

        public init(
            burnTxHash: String,
            sourceDomain: UInt32 = PaymentNetwork.arc.circleDomain ?? 26,
            destinationDomain: UInt32 = PaymentNetwork.base.circleDomain ?? 6,
            recipient: String,
            amountMicroUnits: UInt64,
            createdAt: Date = .now
        ) {
            self.burnTxHash = burnTxHash
            self.sourceDomain = sourceDomain
            self.destinationDomain = destinationDomain
            self.recipient = recipient
            self.amountMicroUnits = amountMicroUnits
            self.createdAt = createdAt
        }
    }

    public struct GatewayTransferRecord: Codable, Equatable, Identifiable, Sendable {
        public let transferId: String
        public let sourceDomain: UInt32
        public let destinationDomain: UInt32
        public let recipient: String
        public let amountMicroUnits: UInt64
        public var feeUSDC: String?
        public var status: String
        public var mintTxHash: String?
        public let createdAt: Date

        public var id: String { transferId }
        public var amount: ArcUSDC { ArcUSDC(microUnits: amountMicroUnits) }

        public init(
            transferId: String,
            sourceDomain: UInt32 = PaymentNetwork.arc.circleDomain ?? 26,
            destinationDomain: UInt32 = PaymentNetwork.base.circleDomain ?? 6,
            recipient: String,
            amountMicroUnits: UInt64,
            feeUSDC: String? = nil,
            status: String = "submitted",
            mintTxHash: String? = nil,
            createdAt: Date = .now
        ) {
            self.transferId = transferId
            self.sourceDomain = sourceDomain
            self.destinationDomain = destinationDomain
            self.recipient = recipient
            self.amountMicroUnits = amountMicroUnits
            self.feeUSDC = feeUSDC
            self.status = status
            self.mintTxHash = mintTxHash
            self.createdAt = createdAt
        }
    }

    public struct Snapshot: Codable, Equatable, Sendable {
        public var pendingCCTPBurns: [PendingCCTPBurn]
        public var recentGatewayTransfers: [GatewayTransferRecord]

        public static let empty = Snapshot(pendingCCTPBurns: [], recentGatewayTransfers: [])

        public init(
            pendingCCTPBurns: [PendingCCTPBurn] = [],
            recentGatewayTransfers: [GatewayTransferRecord] = []
        ) {
            self.pendingCCTPBurns = pendingCCTPBurns
            self.recentGatewayTransfers = recentGatewayTransfers
        }
    }

    public let file: URL

    public init(file: URL) {
        self.file = file
    }

    /// Loads the persisted Arc bridge journal, quarantining unreadable/corrupt
    /// JSON bytes into a `0o600` sibling `.corrupt-*` file without clobbering
    /// the original file on disk.
    public func loadChecked() -> (snapshot: Snapshot, corruption: CorruptLedgerState?) {
        guard FileManager.default.fileExists(atPath: file.path) else {
            return (.empty, nil)
        }
        let data: Data
        do {
            data = try Data(contentsOf: file)
        } catch {
            return (
                .empty,
                CorruptLedgerState(
                    quarantinedFile: nil,
                    detectedAt: .now,
                    reason: "unreadable Arc bridge journal: \(error.localizedDescription)")
            )
        }
        if let decoded = try? JSONDecoder().decode(Snapshot.self, from: data) {
            return (decoded, nil)
        }
        let backupURL = Self.ensureQuarantinedCorruptBytes(data, beside: file)
        return (
            .empty,
            CorruptLedgerState(
                quarantinedFile: backupURL,
                detectedAt: .now,
                reason: "corrupt JSON Arc bridge journal (\(data.count) bytes)")
        )
    }

    public func load() -> Snapshot {
        loadChecked().snapshot
    }

    /// Persists `snapshot` atomically with `0o600` permissions.
    ///
    /// - Never truncates active unminted `pendingCCTPBurns` (each represents
    ///   burned USDC on Arc awaiting mint on Base).
    /// - Fails closed if the existing on-disk file is unreadable or corrupt JSON:
    ///   quarantines raw bytes at `0o600` and refuses to overwrite until explicit
    ///   recovery via `acknowledgeAndResetCorruptJournal()`.
    public func save(_ snapshot: Snapshot) {
        if FileManager.default.fileExists(atPath: file.path) {
            guard let existing = try? Data(contentsOf: file),
                (try? JSONDecoder().decode(Snapshot.self, from: existing)) != nil
            else {
                if let corruptBytes = try? Data(contentsOf: file) {
                    _ = Self.ensureQuarantinedCorruptBytes(corruptBytes, beside: file)
                }
                return
            }
        }
        var bounded = snapshot
        // Active unminted CCTP burns must NEVER be silently evicted.
        if bounded.recentGatewayTransfers.count > 10 {
            bounded.recentGatewayTransfers = Array(bounded.recentGatewayTransfers.prefix(10))
        }
        try? Places.makeOwnerOnly(file.deletingLastPathComponent())
        guard let data = try? JSONEncoder().encode(bounded) else { return }
        try? Places.writeOwnerOnlyAtomically(data, to: file)
    }

    /// Explicit recovery path after a corrupt journal has been quarantined.
    /// Preserves the `0o600` quarantine copy and writes a fresh valid `0o600` journal.
    @discardableResult
    public func acknowledgeAndResetCorruptJournal() -> URL? {
        var backupURL: URL?
        if let corruptBytes = try? Data(contentsOf: file),
            (try? JSONDecoder().decode(Snapshot.self, from: corruptBytes)) == nil
        {
            backupURL = Self.ensureQuarantinedCorruptBytes(corruptBytes, beside: file)
        } else {
            backupURL = Self.existingQuarantineFile(beside: file)
        }
        try? Places.makeOwnerOnly(file.deletingLastPathComponent())
        if let data = try? JSONEncoder().encode(Snapshot.empty) {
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

/// Live Arc Mainnet (`chainID: 5042`) & Circle CCTP V2 / Gateway execution client
/// backed by `cloak-sender`'s audited Rust `alloy` signer and RPC transport.
public enum ArcClient {
    /// Strict validation for non-zero 20-byte EVM hex addresses (`0x` + 40 hex chars).
    public static func isValidEVMAddress(_ address: String) -> Bool {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("0x"), trimmed.count == 42 else { return false }
        let hexBody = trimmed.dropFirst(2)
        guard hexBody.allSatisfy({ $0.isHexDigit }) else { return false }
        return hexBody.contains(where: { $0 != "0" })
    }

    /// Strict validation for 32-byte EVM transaction hashes (`0x` + 64 hex chars).
    public static func isValidTxHash(_ hash: String) -> Bool {
        let trimmed = hash.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("0x"), trimmed.count == 66 else { return false }
        return trimmed.dropFirst(2).allSatisfy { $0.isHexDigit }
    }

    /// Reads live Arc (`5042`) native & ERC-20 USDC balances, Base USDC, Circle Gateway
    /// unified balances, and CCTP V2 Arc → Base fee quote.
    public static func status(address: String, exchange: Exchange) async throws(RemoteStop) -> ArcStatus {
        try await run(exchange) {
            ["op": "arc_status", "address": address]
        }
    }

    /// Transfers 6-decimal ERC-20 USDC on Arc Mainnet (`chainID: 5042`), paying gas in Arc USDC.
    public static func transfer(
        to recipient: String,
        amount: ArcUSDC,
        key: @escaping Remote.Key,
        exchange: Exchange
    ) async throws(RemoteStop) -> ArcTransferReceipt {
        guard isValidEVMAddress(recipient) else {
            throw RemoteStop(code: .failed, detail: "Recipient must be a valid 0x EVM address.")
        }
        guard amount.microUnits > 0 else {
            throw RemoteStop(code: .failed, detail: "Transfer amount must be greater than $0.00.")
        }
        return try await run(exchange) {
            [
                "op": "arc_transfer",
                "key": try hexKey(key),
                "to": recipient.trimmingCharacters(in: .whitespacesAndNewlines),
                "amount": String(amount.erc20Units),
            ]
        }
    }

    /// Computes a safe dynamic CCTP V2 `maxFee` from the live IRIS fast-transfer fee
    /// quote (`fastFeeBps`), guaranteed strictly `< amount.microUnits` so micro-burns
    /// (`<= $0.10`) never fail validation and large fast burns (`> $1,000`) are never
    /// under-quoted by a hardcoded `$0.10` cap.
    public static func recommendedCCTPMaxFee(
        amount: ArcUSDC,
        fastFeeBps: UInt64?,
        fastTransfer: Bool = true
    ) -> ArcUSDC {
        guard fastTransfer, amount.microUnits > 1 else {
            return .zero
        }
        // Use at least 2 bps baseline + 2x safety buffer for fee ticks during confirmation,
        // floored at $0.01 (10,000 micro-USDC) when the burn amount permits, and strictly
        // clamped below `amount.microUnits`.
        let effectiveBps = max(fastFeeBps ?? 2, 2)
        let (scaled, overflow) = amount.microUnits.multipliedReportingOverflow(by: effectiveBps)
        let quotedFee: UInt64 = overflow ? amount.microUnits - 1 : (scaled + 9_999) / 10_000
        let buffered = quotedFee.multipliedReportingOverflow(by: 2).overflow ? amount.microUnits - 1 : quotedFee * 2
        let candidate = max(buffered, 10_000)
        return ArcUSDC(microUnits: min(candidate, amount.microUnits - 1))
    }

    /// Burns USDC via Circle CCTP V2 (`TokenMessengerV2.depositForBurn`) on `source` domain
    /// (e.g. Arc domain `26` → Base domain `6` to fund Venice AI).
    public static func cctpBurn(
        source: PaymentNetwork = .arc,
        destination: PaymentNetwork = .base,
        recipient: String,
        amount: ArcUSDC,
        maxFee: ArcUSDC? = nil,
        fastFeeBps: UInt64? = nil,
        fastTransfer: Bool = true,
        key: @escaping Remote.Key,
        exchange: Exchange
    ) async throws(RemoteStop) -> CircleCCTPBurnReceipt {
        guard let srcDomain = source.circleDomain, let dstDomain = destination.circleDomain, srcDomain != dstDomain else {
            throw RemoteStop(code: .failed, detail: "Both source and destination must be distinct Circle domains.")
        }
        guard isValidEVMAddress(recipient) else {
            throw RemoteStop(code: .failed, detail: "Recipient must be a valid 0x EVM address.")
        }
        guard amount.microUnits > 0 else {
            throw RemoteStop(code: .failed, detail: "Bridge amount must be greater than $0.00.")
        }
        let resolvedMaxFee = maxFee ?? recommendedCCTPMaxFee(amount: amount, fastFeeBps: fastFeeBps, fastTransfer: fastTransfer)
        guard resolvedMaxFee.microUnits < amount.microUnits else {
            throw RemoteStop(code: .failed, detail: "CCTP maxFee must be strictly less than burn amount.")
        }
        return try await run(exchange) {
            [
                "op": "circle_cctp_burn",
                "key": try hexKey(key),
                "sourceDomain": srcDomain,
                "destinationDomain": dstDomain,
                "recipient": recipient.trimmingCharacters(in: .whitespacesAndNewlines),
                "amount": String(amount.erc20Units),
                "maxFee": String(resolvedMaxFee.erc20Units),
                "minFinalityThreshold": fastTransfer
                    ? CircleContracts.fastTransferFinalityThreshold
                    : CircleContracts.standardFinalityThreshold,
            ]
        }
    }

    /// Queries Circle IRIS v2 for a CCTP V2 burn attestation (`GET /v2/messages/{domain}?transactionHash=...`).
    public static func cctpAttestation(
        source: PaymentNetwork = .arc,
        burnTxHash: String,
        exchange: Exchange
    ) async throws(RemoteStop) -> CircleCCTPAttestation {
        guard let srcDomain = source.circleDomain else {
            throw RemoteStop(code: .failed, detail: "Source network has no Circle domain ID.")
        }
        let cleaned = burnTxHash.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isValidTxHash(cleaned) else {
            throw RemoteStop(code: .failed, detail: "Burn transaction hash must be a valid 32-byte 0x hex hash.")
        }
        return try await run(exchange) {
            [
                "op": "circle_cctp_attestation",
                "sourceDomain": srcDomain,
                "txHash": cleaned,
            ]
        }
    }

    /// Mints native USDC on `destination` via `MessageTransmitterV2.receiveMessage(message, attestation)`.
    public static func cctpMint(
        destination: PaymentNetwork = .base,
        message: String,
        attestation: String,
        key: @escaping Remote.Key,
        exchange: Exchange
    ) async throws(RemoteStop) -> CircleCCTPMintReceipt {
        guard let dstDomain = destination.circleDomain else {
            throw RemoteStop(code: .failed, detail: "Destination network has no Circle domain ID.")
        }
        return try await run(exchange) {
            [
                "op": "circle_cctp_mint",
                "key": try hexKey(key),
                "destinationDomain": dstDomain,
                "message": message,
                "attestation": attestation,
            ]
        }
    }

    /// Deposits USDC into Circle's non-custodial `GatewayWallet` on `source` (Arc or Base)
    /// to establish a unified balance spendable across domains in ~0.5 seconds.
    public static func gatewayDeposit(
        source: PaymentNetwork = .arc,
        amount: ArcUSDC,
        key: @escaping Remote.Key,
        exchange: Exchange
    ) async throws(RemoteStop) -> CircleGatewayDepositReceipt {
        guard let srcDomain = source.circleDomain else {
            throw RemoteStop(code: .failed, detail: "Network does not support Circle Gateway.")
        }
        guard amount.microUnits > 0 else {
            throw RemoteStop(code: .failed, detail: "Deposit amount must be greater than $0.00.")
        }
        return try await run(exchange) {
            [
                "op": "circle_gateway_deposit",
                "key": try hexKey(key),
                "sourceDomain": srcDomain,
                "amount": String(amount.erc20Units),
            ]
        }
    }

    /// Signs a Circle Gateway EIP-712 `BurnIntent`, requests attestation from
    /// `https://gateway-api.circle.com/v1/transfer`, and either uses Circle's Forwarding
    /// Service (`enableForwarder: true`) or executes `GatewayMinter.gatewayMint` directly.
    public static func gatewayTransfer(
        source: PaymentNetwork = .arc,
        destination: PaymentNetwork = .base,
        recipient: String,
        amount: ArcUSDC,
        maxFee: ArcUSDC = ArcUSDC(microUnits: 250_000),
        enableForwarder: Bool = true,
        executeMint: Bool = false,
        key: @escaping Remote.Key,
        exchange: Exchange
    ) async throws(RemoteStop) -> CircleGatewayTransferReceipt {
        guard let srcDomain = source.circleDomain, let dstDomain = destination.circleDomain, srcDomain != dstDomain else {
            throw RemoteStop(code: .failed, detail: "Both source and destination must be distinct Circle domains.")
        }
        guard isValidEVMAddress(recipient) else {
            throw RemoteStop(code: .failed, detail: "Recipient must be a valid 0x EVM address.")
        }
        guard amount.microUnits > 0 else {
            throw RemoteStop(code: .failed, detail: "Transfer amount must be greater than $0.00.")
        }
        return try await run(exchange) {
            [
                "op": "circle_gateway_transfer",
                "key": try hexKey(key),
                "sourceDomain": srcDomain,
                "destinationDomain": dstDomain,
                "recipient": recipient.trimmingCharacters(in: .whitespacesAndNewlines),
                "amount": String(amount.erc20Units),
                "maxFee": String(maxFee.erc20Units),
                "enableForwarder": enableForwarder,
                "executeMint": executeMint,
            ]
        }
    }

    /// Quotes live Circle Gateway fees (`POST /v1/estimate`) without accessing any private key.
    public static func gatewayEstimate(
        source: PaymentNetwork = .arc,
        destination: PaymentNetwork = .base,
        depositor: String,
        recipient: String,
        amount: ArcUSDC,
        maxFee: ArcUSDC = ArcUSDC(microUnits: 1_000_000),
        enableForwarder: Bool = true,
        exchange: Exchange
    ) async throws(RemoteStop) -> CircleGatewayEstimate {
        guard let srcDomain = source.circleDomain, let dstDomain = destination.circleDomain, srcDomain != dstDomain else {
            throw RemoteStop(code: .failed, detail: "Both source and destination must be distinct Circle domains.")
        }
        guard isValidEVMAddress(depositor), isValidEVMAddress(recipient) else {
            throw RemoteStop(code: .failed, detail: "Depositor and recipient must be valid 0x EVM addresses.")
        }
        guard amount.microUnits > 0 else {
            throw RemoteStop(code: .failed, detail: "Estimate amount must be greater than $0.00.")
        }
        return try await run(exchange) {
            [
                "op": "circle_gateway_estimate",
                "sourceDomain": srcDomain,
                "destinationDomain": dstDomain,
                "depositor": depositor.trimmingCharacters(in: .whitespacesAndNewlines),
                "recipient": recipient.trimmingCharacters(in: .whitespacesAndNewlines),
                "amount": String(amount.erc20Units),
                "maxFee": String(maxFee.erc20Units),
                "enableForwarder": enableForwarder,
            ]
        }
    }

    /// Polls live Circle Gateway forwarding/settlement status (`GET /v1/transfer/{transferId}`).
    public static func gatewayStatus(
        transferId: String,
        exchange: Exchange
    ) async throws(RemoteStop) -> CircleGatewayTransferStatus {
        let trimmed = transferId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 128,
            trimmed.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
        else {
            throw RemoteStop(code: .failed, detail: "Invalid Circle Gateway transfer ID.")
        }
        return try await run(exchange) {
            [
                "op": "circle_gateway_status",
                "transferId": trimmed,
            ]
        }
    }

    // MARK: - Sender JSON framing helpers (shared with `Remote`)

    private static func hexKey(_ key: Remote.Key) throws -> String {
        try Remote.hexKey(key)
    }

    private static func run<T: Decodable>(
        _ exchange: Exchange,
        build: @escaping @Sendable () throws -> [String: Any]
    ) async throws(RemoteStop) -> T {
        try await Remote.run(exchange, build: build)
    }
}
