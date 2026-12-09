import CloakControl
import Foundation

public enum CircleContracts {
    public static let arcUSDC = "0x3600000000000000000000000000000000000000"
    public static let baseUSDC = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"
    public static let ethereumUSDC = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"
    public static let tokenMessengerV2 = "0x28b5a0e9C621a5BadaA536219b3a228C8168cf5d"
    public static let messageTransmitterV2 = "0x81D40F21F12A8F0E3252Bccb954D722d4c464B64"
    public static let gatewayWallet = "0x77777777Dcc4d5A8B6E418Fd04D8997ef11000eE"
    public static let gatewayMinter = "0x2222222d7164433c4C09B0b0D809a9b52C04C205"
    public static let fastTransferFinalityThreshold: UInt32 = 1000, standardFinalityThreshold: UInt32 = 2000
}

public struct ArcStatus: Sendable, Equatable, Decodable {
    public let chainId: UInt64, blockNumber: UInt64, nativeWei: String, erc20Units: Amount, baseUsdcUnits: Amount?
    public let gatewayArcUnits: Amount?, gatewayBaseUnits: Amount?, gatewayEthUnits: Amount?, cctpArcToBaseFastFeeBps: UInt64?
    public let gatewayBalancesAvailable: Bool?, gatewayError: String?
    public var nativeUSDC: ArcUSDC { ArcUSDC.fromNativeWei(nativeWei) ?? .zero }
    public var erc20USDC: ArcUSDC { ArcUSDC(microUnits: erc20Units.units) }
    public var hasGatewayBalances: Bool { gatewayBalancesAvailable ?? (gatewayArcUnits != nil && gatewayBaseUnits != nil && gatewayEthUnits != nil) }
    public var gatewayTotalUSDC: ArcUSDC? {
        guard hasGatewayBalances else { return nil }
        return ArcUSDC(microUnits: (gatewayArcUnits?.units ?? 0).saturatingAdd(gatewayBaseUnits?.units ?? 0).saturatingAdd(gatewayEthUnits?.units ?? 0))
    }
}

public struct ArcTransferReceipt: Sendable, Equatable, Decodable {
    public let txHash: String, blockNumber: UInt64?, from: String, to: String, amount: Amount
    public init(txHash: String, blockNumber: UInt64?, from: String, to: String, amount: Amount) {
        self.txHash = txHash; self.blockNumber = blockNumber; self.from = from; self.to = to; self.amount = amount
    }
    public var deduplicationKey: ArcTransferDeduplicator.TransferKey { ArcTransferDeduplicator.TransferKey(txHash: txHash, from: from, to: to, microUnits: amount.units) }
}

public struct CircleCCTPBurnReceipt: Sendable, Equatable, Decodable {
    public let burnTxHash: String, sourceDomain: UInt32, destinationDomain: UInt32, recipient: String, amount: Amount, confirmed: Bool?
    public init(burnTxHash: String, sourceDomain: UInt32, destinationDomain: UInt32, recipient: String, amount: Amount, confirmed: Bool? = true) {
        self.burnTxHash = burnTxHash; self.sourceDomain = sourceDomain; self.destinationDomain = destinationDomain; self.recipient = recipient; self.amount = amount; self.confirmed = confirmed
    }
}

public struct CircleCCTPAttestation: Sendable, Equatable, Decodable {
    public let status: String, message: String?, attestation: String?, alreadyMinted: Bool?
    public init(status: String, message: String?, attestation: String?, alreadyMinted: Bool? = nil) {
        self.status = status; self.message = message; self.attestation = attestation; self.alreadyMinted = alreadyMinted
    }
    public var isAlreadyMinted: Bool { alreadyMinted == true }
    public var isReady: Bool {
        !isAlreadyMinted && status.lowercased() == "complete"
            && (message?.hasPrefix("0x") == true && (message?.count ?? 0) > 2)
            && (attestation?.hasPrefix("0x") == true && (attestation?.count ?? 0) > 2)
    }
}

public struct CircleCCTPMintReceipt: Sendable, Equatable, Decodable {
    public let mintTxHash: String, destinationDomain: UInt32, alreadyMinted: Bool?
    public init(mintTxHash: String, destinationDomain: UInt32, alreadyMinted: Bool? = nil) { self.mintTxHash = mintTxHash; self.destinationDomain = destinationDomain; self.alreadyMinted = alreadyMinted }
}

public struct CircleGatewayDepositReceipt: Sendable, Equatable, Decodable { public let depositTxHash: String, sourceDomain: UInt32, amount: Amount }

public struct CircleGatewayTransferReceipt: Sendable, Equatable, Decodable {
    public let transferId: String?, attestation: String?, operatorSignature: String?, totalFeeUSDC: String?, mintTxHash: String?
    public let sourceDomain: UInt32, destinationDomain: UInt32, amount: Amount
}

public struct CircleGatewayEstimate: Sendable, Equatable, Decodable {
    public let baseFeeUSDC: String, forwardingFeeUSDC: String?, totalFeeUSDC: String, totalFeeMicros: Amount, maxBlockHeight: String
    public init(baseFeeUSDC: String, forwardingFeeUSDC: String?, totalFeeUSDC: String, totalFeeMicros: Amount, maxBlockHeight: String) {
        self.baseFeeUSDC = baseFeeUSDC; self.forwardingFeeUSDC = forwardingFeeUSDC; self.totalFeeUSDC = totalFeeUSDC; self.totalFeeMicros = totalFeeMicros; self.maxBlockHeight = maxBlockHeight
    }
    public static let hardMaxFeeCeilingMicros: UInt64 = 50_000_000
    public var recommendedMaxFee: ArcUSDC {
        let (tripled, overflow) = totalFeeMicros.units.multipliedReportingOverflow(by: 3)
        return ArcUSDC(microUnits: min(Self.hardMaxFeeCeilingMicros, max(250_000, overflow ? Self.hardMaxFeeCeilingMicros : (tripled / 2))))
    }
}

public struct CircleGatewayTransferStatus: Sendable, Equatable, Decodable { public let transferId: String, status: String, mintTxHash: String?, hasAttestation: Bool }

/// Shared owner-only corrupt-file quarantine helper used by `SpendLedger`, `PermissionCenter`, and `QuarantinedJSONJournal`.
public enum CorruptFileQuarantine {
    public static func existing(beside file: URL, matching data: Data? = nil) -> URL? {
        let dir = file.deletingLastPathComponent(), prefix = "\(file.deletingPathExtension().lastPathComponent).corrupt-"
        guard let items = try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil) else { return nil }
        for item in items.sorted(by: { $0.lastPathComponent > $1.lastPathComponent }) where item.lastPathComponent.hasPrefix(prefix) {
            if let data { if (try? Data(contentsOf: item)) == data { return item } } else { return item }
        }
        return nil
    }

    public static func save(_ data: Data, beside file: URL, deduplicate: Bool = true) -> URL? {
        if deduplicate, let found = existing(beside: file, matching: data) { return found }
        let dir = file.deletingLastPathComponent(); try? Places.makeOwnerOnly(dir)
        let f = ISO8601DateFormatter(); f.formatOptions = [.withFullDate, .withTime, .withDashSeparatorInDate]
        let stamp = f.string(from: .now).replacingOccurrences(of: ":", with: "-")
        let stem = file.deletingPathExtension().lastPathComponent, ext = file.pathExtension.isEmpty ? "json" : file.pathExtension
        let url = dir.appending(path: "\(stem).corrupt-\(stamp)-\(UUID().uuidString.prefix(8).lowercased()).\(ext)")
        do { try Places.writeOwnerOnlyAtomically(data, to: url); return url } catch { return nil }
    }
}

/// Shared fail-closed `0o600` JSON journal engine used by `ArcBridgeJournal` and `CrossRailBridgeJournal`.
struct QuarantinedJSONJournal<Payload: Codable & Sendable>: Sendable {
    let file: URL, label: String, empty: Payload, bound: @Sendable (Payload) -> Payload

    func loadChecked() -> (payload: Payload, corruption: CorruptLedgerState?) {
        guard FileManager.default.fileExists(atPath: file.path) else { return (empty, nil) }
        let data: Data
        do { data = try Data(contentsOf: file) } catch {
            return (empty, CorruptLedgerState(quarantinedFile: nil, detectedAt: .now, reason: "unreadable \(label): \(error.localizedDescription)"))
        }
        if let decoded = try? JSONDecoder().decode(Payload.self, from: data) { return (decoded, nil) }
        return (empty, CorruptLedgerState(quarantinedFile: CorruptFileQuarantine.save(data, beside: file), detectedAt: .now, reason: "corrupt JSON \(label) (\(data.count) bytes)"))
    }

    func save(_ payload: Payload) {
        _ = try? saveChecked(payload)
    }

    func saveChecked(_ payload: Payload) throws {
        if FileManager.default.fileExists(atPath: file.path) {
            let existing = try Data(contentsOf: file)
            if (try? JSONDecoder().decode(Payload.self, from: existing)) == nil {
                _ = CorruptFileQuarantine.save(existing, beside: file)
                throw NSError(domain: "sh.regents.cloak.journal", code: 1, userInfo: [NSLocalizedDescriptionKey: "Refused to overwrite corrupt \(label); original bytes quarantined."])
            }
        }
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        let data = try JSONEncoder().encode(bound(payload))
        try Places.writeOwnerOnlyAtomically(data, to: file)
    }

    func acknowledgeAndResetCorruptJournal() -> URL? {
        let backupURL: URL? = if let bytes = try? Data(contentsOf: file), (try? JSONDecoder().decode(Payload.self, from: bytes)) == nil {
            CorruptFileQuarantine.save(bytes, beside: file)
        } else { CorruptFileQuarantine.existing(beside: file) }
        try? Places.makeOwnerOnly(file.deletingLastPathComponent())
        if let data = try? JSONEncoder().encode(empty) { try? Places.writeOwnerOnlyAtomically(data, to: file) }
        return backupURL
    }
}

public struct ArcClaimedBurnsJournal: Sendable {
    public let file: URL
    public init(file: URL) { self.file = file }
    private var store: QuarantinedJSONJournal<[String]> {
        QuarantinedJSONJournal(file: file, label: "Arc claimed burns journal", empty: []) { Array(Set($0.map { $0.lowercased() })).sorted() }
    }
    public func loadChecked() -> (hashes: Set<String>, corruption: CorruptLedgerState?) {
        let loaded = store.loadChecked()
        return (Set(loaded.payload.map { $0.lowercased() }), loaded.corruption)
    }
    public func save(_ hashes: Set<String>) throws { try store.saveChecked(Array(hashes).sorted()) }
    @discardableResult public func acknowledgeAndResetCorruptJournal() -> URL? { store.acknowledgeAndResetCorruptJournal() }
}

public struct ArcBridgeJournal: Sendable {
    public struct PendingCCTPBurn: Codable, Equatable, Identifiable, Sendable {
        public let burnTxHash: String, sourceDomain: UInt32, destinationDomain: UInt32, recipient: String, amountMicroUnits: UInt64, createdAt: Date
        public var id: String { burnTxHash.lowercased() }
        public var amount: ArcUSDC { ArcUSDC(microUnits: amountMicroUnits) }
        public init(burnTxHash: String, sourceDomain: UInt32 = PaymentNetwork.arc.circleDomain ?? 26, destinationDomain: UInt32 = PaymentNetwork.base.circleDomain ?? 6,
                    recipient: String, amountMicroUnits: UInt64, createdAt: Date = .now) {
            self.burnTxHash = burnTxHash; self.sourceDomain = sourceDomain; self.destinationDomain = destinationDomain
            self.recipient = recipient; self.amountMicroUnits = amountMicroUnits; self.createdAt = createdAt
        }
    }

    public struct GatewayTransferRecord: Codable, Equatable, Identifiable, Sendable {
        public let transferId: String, sourceDomain: UInt32, destinationDomain: UInt32, recipient: String, amountMicroUnits: UInt64
        public var feeUSDC: String?, status: String, mintTxHash: String?
        public let createdAt: Date
        public var id: String { transferId }
        public var amount: ArcUSDC { ArcUSDC(microUnits: amountMicroUnits) }
        public init(transferId: String, sourceDomain: UInt32 = PaymentNetwork.arc.circleDomain ?? 26, destinationDomain: UInt32 = PaymentNetwork.base.circleDomain ?? 6,
                    recipient: String, amountMicroUnits: UInt64, feeUSDC: String? = nil, status: String = "submitted", mintTxHash: String? = nil, createdAt: Date = .now) {
            self.transferId = transferId; self.sourceDomain = sourceDomain; self.destinationDomain = destinationDomain; self.recipient = recipient
            self.amountMicroUnits = amountMicroUnits; self.feeUSDC = feeUSDC; self.status = status; self.mintTxHash = mintTxHash; self.createdAt = createdAt
        }
    }

    public struct Snapshot: Codable, Equatable, Sendable {
        public var pendingCCTPBurns: [PendingCCTPBurn], recentGatewayTransfers: [GatewayTransferRecord]
        public static let empty = Snapshot(pendingCCTPBurns: [], recentGatewayTransfers: [])
        public init(pendingCCTPBurns: [PendingCCTPBurn] = [], recentGatewayTransfers: [GatewayTransferRecord] = []) {
            self.pendingCCTPBurns = pendingCCTPBurns; self.recentGatewayTransfers = recentGatewayTransfers
        }
    }

    public let file: URL
    public init(file: URL) { self.file = file }

    private var store: QuarantinedJSONJournal<Snapshot> {
        QuarantinedJSONJournal(file: file, label: "Arc bridge journal", empty: .empty) { s in
            var b = s; if b.recentGatewayTransfers.count > 10 { b.recentGatewayTransfers = Array(b.recentGatewayTransfers.prefix(10)) }; return b
        }
    }

    public func loadChecked() -> (snapshot: Snapshot, corruption: CorruptLedgerState?) { let r = store.loadChecked(); return (r.payload, r.corruption) }
    public func load() -> Snapshot { loadChecked().snapshot }
    public func save(_ snapshot: Snapshot) { store.save(snapshot) }
    @discardableResult public func acknowledgeAndResetCorruptJournal() -> URL? { store.acknowledgeAndResetCorruptJournal() }
}

public enum ArcClient {
    public static func isValidEVMAddress(_ address: String) -> Bool {
        let t = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard t.hasPrefix("0x"), t.count == 42 else { return false }
        let hex = t.dropFirst(2); return hex.allSatisfy(\.isHexDigit) && hex.contains { $0 != "0" }
    }

    public static func isValidTxHash(_ hash: String) -> Bool {
        let t = hash.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.hasPrefix("0x") && t.count == 66 && t.dropFirst(2).allSatisfy(\.isHexDigit)
    }

    public static func status(address: String, exchange: Exchange) async throws(RemoteStop) -> ArcStatus {
        try await Remote.run(exchange) { ["op": "arc_status", "address": address] }
    }

    public static func transfer(to recipient: String, amount: ArcUSDC, key: @escaping Remote.Key, exchange: Exchange) async throws(RemoteStop) -> ArcTransferReceipt {
        let to = try requireAddress(recipient); try requirePositive(amount, label: "Transfer")
        return try await Remote.run(exchange) { ["op": "arc_transfer", "key": try Remote.hexKey(key), "to": to, "amount": String(amount.erc20Units)] }
    }

    public static func recommendedCCTPMaxFee(amount: ArcUSDC, fastFeeBps: UInt64?, fastTransfer: Bool = true) -> ArcUSDC {
        guard fastTransfer, amount.microUnits > 1 else { return .zero }
        let (scaled, overflow) = amount.microUnits.multipliedReportingOverflow(by: max(fastFeeBps ?? 2, 2))
        let quoted: UInt64 = overflow ? amount.microUnits - 1 : (scaled + 9_999) / 10_000
        let buffered = quoted.multipliedReportingOverflow(by: 2).overflow ? amount.microUnits - 1 : quoted * 2
        return ArcUSDC(microUnits: min(max(buffered, 10_000), amount.microUnits - 1))
    }

    public static func cctpBurn(
        source: PaymentNetwork = .arc, destination: PaymentNetwork = .base, recipient: String, amount: ArcUSDC,
        maxFee: ArcUSDC? = nil, fastFeeBps: UInt64? = nil, fastTransfer: Bool = true, key: @escaping Remote.Key, exchange: Exchange
    ) async throws(RemoteStop) -> CircleCCTPBurnReceipt {
        let (srcDomain, dstDomain) = try distinctDomains(source, destination), to = try requireAddress(recipient)
        try requirePositive(amount, label: "Bridge")
        let resolvedMaxFee = maxFee ?? recommendedCCTPMaxFee(amount: amount, fastFeeBps: fastFeeBps, fastTransfer: fastTransfer)
        guard resolvedMaxFee.microUnits < amount.microUnits else { throw RemoteStop(code: .failed, detail: "CCTP maxFee must be strictly less than burn amount.") }
        return try await Remote.run(exchange) {
            ["op": "circle_cctp_burn", "key": try Remote.hexKey(key), "sourceDomain": srcDomain, "destinationDomain": dstDomain,
             "recipient": to, "amount": String(amount.erc20Units), "maxFee": String(resolvedMaxFee.erc20Units),
             "minFinalityThreshold": fastTransfer ? CircleContracts.fastTransferFinalityThreshold : CircleContracts.standardFinalityThreshold]
        }
    }

    public static func cctpAttestation(source: PaymentNetwork = .arc, burnTxHash: String, exchange: Exchange) async throws(RemoteStop) -> CircleCCTPAttestation {
        guard let srcDomain = source.circleDomain else { throw RemoteStop(code: .failed, detail: "Source network has no Circle domain ID.") }
        let cleaned = burnTxHash.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isValidTxHash(cleaned) else { throw RemoteStop(code: .failed, detail: "Burn transaction hash must be a valid 32-byte 0x hex hash.") }
        return try await Remote.run(exchange) { ["op": "circle_cctp_attestation", "sourceDomain": srcDomain, "txHash": cleaned] }
    }

    public static func cctpMint(destination: PaymentNetwork = .base, message: String, attestation: String, key: @escaping Remote.Key, exchange: Exchange) async throws(RemoteStop) -> CircleCCTPMintReceipt {
        guard let dstDomain = destination.circleDomain else { throw RemoteStop(code: .failed, detail: "Destination network has no Circle domain ID.") }
        return try await Remote.run(exchange) { ["op": "circle_cctp_mint", "key": try Remote.hexKey(key), "destinationDomain": dstDomain, "message": message, "attestation": attestation] }
    }

    public static func gatewayDeposit(source: PaymentNetwork = .arc, amount: ArcUSDC, key: @escaping Remote.Key, exchange: Exchange) async throws(RemoteStop) -> CircleGatewayDepositReceipt {
        guard let srcDomain = source.circleDomain else { throw RemoteStop(code: .failed, detail: "Network does not support Circle Gateway.") }
        try requirePositive(amount, label: "Deposit")
        return try await Remote.run(exchange) { ["op": "circle_gateway_deposit", "key": try Remote.hexKey(key), "sourceDomain": srcDomain, "amount": String(amount.erc20Units)] }
    }

    public static func gatewayTransfer(
        source: PaymentNetwork = .arc, destination: PaymentNetwork = .base, recipient: String, amount: ArcUSDC,
        maxFee: ArcUSDC = ArcUSDC(microUnits: 250_000), enableForwarder: Bool = true, executeMint: Bool = false,
        key: @escaping Remote.Key, exchange: Exchange
    ) async throws(RemoteStop) -> CircleGatewayTransferReceipt {
        let (srcDomain, dstDomain) = try distinctDomains(source, destination), to = try requireAddress(recipient)
        try requirePositive(amount, label: "Transfer")
        return try await Remote.run(exchange) {
            ["op": "circle_gateway_transfer", "key": try Remote.hexKey(key), "sourceDomain": srcDomain, "destinationDomain": dstDomain,
             "recipient": to, "amount": String(amount.erc20Units), "maxFee": String(maxFee.erc20Units), "enableForwarder": enableForwarder, "executeMint": executeMint]
        }
    }

    public static func gatewayEstimate(
        source: PaymentNetwork = .arc, destination: PaymentNetwork = .base, depositor: String, recipient: String,
        amount: ArcUSDC, maxFee: ArcUSDC = ArcUSDC(microUnits: 1_000_000), enableForwarder: Bool = true, exchange: Exchange
    ) async throws(RemoteStop) -> CircleGatewayEstimate {
        let (srcDomain, dstDomain) = try distinctDomains(source, destination)
        guard isValidEVMAddress(depositor), isValidEVMAddress(recipient) else { throw RemoteStop(code: .failed, detail: "Depositor and recipient must be valid 0x EVM addresses.") }
        try requirePositive(amount, label: "Estimate")
        return try await Remote.run(exchange) {
            ["op": "circle_gateway_estimate", "sourceDomain": srcDomain, "destinationDomain": dstDomain,
             "depositor": depositor.trimmingCharacters(in: .whitespacesAndNewlines), "recipient": recipient.trimmingCharacters(in: .whitespacesAndNewlines),
             "amount": String(amount.erc20Units), "maxFee": String(maxFee.erc20Units), "enableForwarder": enableForwarder]
        }
    }

    public static func gatewayStatus(transferId: String, exchange: Exchange) async throws(RemoteStop) -> CircleGatewayTransferStatus {
        let t = transferId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty, t.count <= 128, t.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }) else {
            throw RemoteStop(code: .failed, detail: "Invalid Circle Gateway transfer ID.")
        }
        return try await Remote.run(exchange) { ["op": "circle_gateway_status", "transferId": t] }
    }

    private static func distinctDomains(_ s: PaymentNetwork, _ d: PaymentNetwork) throws(RemoteStop) -> (UInt32, UInt32) {
        guard let src = s.circleDomain, let dst = d.circleDomain, src != dst else { throw RemoteStop(code: .failed, detail: "Both source and destination must be distinct Circle domains.") }
        return (src, dst)
    }
    private static func requireAddress(_ address: String) throws(RemoteStop) -> String {
        guard isValidEVMAddress(address) else { throw RemoteStop(code: .failed, detail: "Recipient must be a valid 0x EVM address.") }
        return address.trimmingCharacters(in: .whitespacesAndNewlines)
    }
    private static func requirePositive(_ amount: ArcUSDC, label: String) throws(RemoteStop) {
        guard amount.microUnits > 0 else { throw RemoteStop(code: .failed, detail: "\(label) amount must be greater than $0.00.") }
    }
}
