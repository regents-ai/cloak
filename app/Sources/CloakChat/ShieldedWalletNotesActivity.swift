import Foundation

public enum NoteLockReason: Hashable, Sendable {
    case spendable, poiStandby(remainingSeconds: Int, standbyEndsAtUnix: Int64), inFlightBroadcast(txRef: String), unconfirmedBlock(confirmations: Int, required: Int), spent

    public var isSpendable: Bool { if case .spendable = self { true } else { false } }
    public var isLocked: Bool { switch self { case .poiStandby, .inFlightBroadcast, .unconfirmedBlock: true; case .spendable, .spent: false } }
    public var isSpent: Bool { if case .spent = self { true } else { false } }
    public var shortTitle: String { switch self { case .spendable: "Spendable"; case .poiStandby: "Innocence standby"; case .inFlightBroadcast: "Sending"; case .unconfirmedBlock: "Confirming"; case .spent: "Spent" } }
    public var systemImage: String { switch self { case .spendable: "checkmark.circle.fill"; case .poiStandby: "hourglass"; case .inFlightBroadcast: "paperplane.circle.fill"; case .unconfirmedBlock: "clock.badge.checkmark"; case .spent: "minus.circle" } }

    public func liveDetail(nowUnix: Int64) -> String {
        switch self {
        case .spendable: return "Ready to send privately or withdraw."
        case let .poiStandby(remSec, endsAt):
            let rem: Int64 = endsAt > 0 ? max(0, endsAt - nowUnix) : Int64(max(0, remSec))
            return rem == 0 ? "Proof of Innocence standby window has elapsed. Sync to unlock." : "Waiting for Proof of Innocence check · \(Self.formatCountdown(rem)) remaining."
        case let .inFlightBroadcast(txRef):
            return "Broadcast in flight (\(ShieldedActivityRedactor.shortenIdentifier(txRef))). Locked until confirmed or dropped."
        case let .unconfirmedBlock(conf, req):
            let needed = max(1, req)
            return "\(max(0, conf)) of \(needed) \(needed == 1 ? "block confirmation" : "block confirmations")."
        case .spent: return "Nullifier spent in a prior transaction."
        }
    }

    public static func formatCountdown(_ seconds: Int64) -> String {
        let s = max(0, seconds); if s < 60 { return "\(s)s" }
        let m = s / 60; if m < 60 { return "\(m)m" }
        let h = m / 60; if h < 24 { let rm = m % 60; return rm == 0 ? "\(h)h" : "\(h)h \(rm)m" }
        let d = h / 24, rh = h % 24; return rh == 0 ? "\(d)d" : "\(d)d \(rh)h"
    }
}

extension NoteLockReason: Codable {
    private enum CodingKeys: String, CodingKey { case kind, remainingSeconds, standbyEndsAtUnix, txRef, confirmations, required }

    public init(from decoder: any Decoder) throws {
        if let single = try? decoder.singleValueContainer(), let raw = try? single.decode(String.self) {
            switch normalizeEnumToken(raw) {
            case "spendable": self = .spendable; return
            case "spent": self = .spent; return
            default: throw DecodingError.dataCorruptedError(in: single, debugDescription: "Unsupported shorthand NoteLockReason '\(raw)'.")
            }
        }
        let c = try decoder.container(keyedBy: CodingKeys.self), raw = try c.decode(String.self, forKey: .kind)
        switch normalizeEnumToken(raw) {
        case "spendable": self = .spendable
        case "poistandby": self = .poiStandby(remainingSeconds: max(0, try c.decode(Int.self, forKey: .remainingSeconds)), standbyEndsAtUnix: try c.decode(Int64.self, forKey: .standbyEndsAtUnix))
        case "inflightbroadcast": self = .inFlightBroadcast(txRef: try c.decode(String.self, forKey: .txRef))
        case "unconfirmedblock": self = .unconfirmedBlock(confirmations: max(0, try c.decode(Int.self, forKey: .confirmations)), required: max(1, try c.decode(Int.self, forKey: .required)))
        case "spent": self = .spent
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown NoteLockReason kind '\(raw)'.")
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .spendable: try c.encode("spendable", forKey: .kind)
        case let .poiStandby(r, e): try c.encode("poiStandby", forKey: .kind); try c.encode(r, forKey: .remainingSeconds); try c.encode(e, forKey: .standbyEndsAtUnix)
        case let .inFlightBroadcast(t): try c.encode("inFlightBroadcast", forKey: .kind); try c.encode(t, forKey: .txRef)
        case let .unconfirmedBlock(conf, req): try c.encode("unconfirmedBlock", forKey: .kind); try c.encode(conf, forKey: .confirmations); try c.encode(req, forKey: .required)
        case .spent: try c.encode("spent", forKey: .kind)
        }
    }
}

public struct ShieldedNoteRecord: Codable, Hashable, Sendable, Identifiable {
    public let id, tokenSymbol, amountDecimal: String; public let chainId: UInt64
    public let lockReason: NoteLockReason; public let receivedAtUnix: Int64; public let commitmentPrefix: String

    public init(id: String, tokenSymbol: String, amountDecimal: String, chainId: UInt64, lockReason: NoteLockReason, receivedAtUnix: Int64, commitmentPrefix: String) {
        self.id = id; self.tokenSymbol = tokenSymbol; self.amountDecimal = amountDecimal; self.chainId = chainId
        self.lockReason = lockReason; self.receivedAtUnix = receivedAtUnix; self.commitmentPrefix = commitmentPrefix
    }
    public var formattedAmount: String { "\(ShieldedDecimalParser.formattedDisplay(amountDecimal)) \(tokenSymbol)" }
}

public struct ShieldedNotesSnapshot: ShieldedRPCModel, Hashable, Sendable {
    public let chainId, asOfBlock: UInt64; public let asOfUnix: Int64; public let notes: [ShieldedNoteRecord]

    public init(chainId: UInt64, asOfBlock: UInt64, asOfUnix: Int64, notes: [ShieldedNoteRecord]) {
        self.chainId = chainId; self.asOfBlock = asOfBlock; self.asOfUnix = asOfUnix; self.notes = notes
    }
    public var spendableNotes: [ShieldedNoteRecord] { notes.filter(\.lockReason.isSpendable).sorted { $0.receivedAtUnix > $1.receivedAtUnix } }
    public var lockedNotes: [ShieldedNoteRecord] { notes.filter(\.lockReason.isLocked).sorted { $0.receivedAtUnix > $1.receivedAtUnix } }
    public var spentNotes: [ShieldedNoteRecord] { notes.filter(\.lockReason.isSpent).sorted { $0.receivedAtUnix > $1.receivedAtUnix } }
}

public enum ShieldedActionKind: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    case shield, privateTransfer, unshield, privateAiFund
    public var id: Self { self }
    public var title: String { switch self { case .shield: "Shield"; case .privateTransfer: "Private send"; case .unshield: "Unshield"; case .privateAiFund: "Private AI fund" } }
    public var systemImage: String { switch self { case .shield: "arrow.down.circle"; case .privateTransfer: "lock.shield"; case .unshield: "arrow.up.circle"; case .privateAiFund: "sparkles" } }
    public var directionPrefix: String { switch self { case .shield: "+"; case .privateTransfer: "→"; case .unshield, .privateAiFund: "−" } }

    public init(from decoder: any Decoder) throws {
        self = try decodeNormalizedEnum(decoder, typeName: "ShieldedActionKind") {
            switch $0 { case "shield", "deposit": .shield; case "privatetransfer", "send": .privateTransfer; case "unshield", "withdraw": .unshield; case "privateaifund": .privateAiFund; default: nil }
        }
    }
}

public enum ShieldedActivityStatus: String, Codable, Hashable, Sendable {
    case pending, poiStandby, confirmed, failed
    public var title: String { switch self { case .pending: "Pending"; case .poiStandby: "Innocence standby"; case .confirmed: "Confirmed"; case .failed: "Failed" } }
    public var systemImage: String { switch self { case .pending: "clock"; case .poiStandby: "hourglass"; case .confirmed: "checkmark.circle.fill"; case .failed: "exclamationmark.circle.fill" } }

    public init(from decoder: any Decoder) throws {
        self = try decodeNormalizedEnum(decoder, typeName: "ShieldedActivityStatus") {
            switch $0 { case "pending": .pending; case "poistandby": .poiStandby; case "confirmed": .confirmed; case "failed": .failed; default: nil }
        }
    }
}

public enum ShieldedBroadcastMode: String, Codable, Hashable, Sendable {
    case relayAdapt7702, publicBroadcaster, selfEoa
    public var title: String { switch self { case .relayAdapt7702: "Relay Adapt (EIP-7702)"; case .publicBroadcaster: "Public Broadcaster"; case .selfEoa: "Self-funded EOA" } }

    public init(from decoder: any Decoder) throws {
        self = try decodeNormalizedEnum(decoder, typeName: "ShieldedBroadcastMode") {
            switch $0 { case "relayadapt7702": .relayAdapt7702; case "publicbroadcaster": .publicBroadcaster; case "selfeoa": .selfEoa; default: nil }
        }
    }
}

public struct ShieldedActivityEntry: Codable, Hashable, Sendable, Identifiable {
    public let id: String; public let kind: ShieldedActionKind; public let tokenSymbol, amountDecimal, feeDecimal: String
    public let status: ShieldedActivityStatus; public let timestampUnix: Int64; public let txHash, counterpartyLabel: String; public let broadcastMode: ShieldedBroadcastMode

    public init(id: String, kind: ShieldedActionKind, tokenSymbol: String, amountDecimal: String, feeDecimal: String, status: ShieldedActivityStatus, timestampUnix: Int64, txHash: String, counterpartyLabel: String, broadcastMode: ShieldedBroadcastMode) {
        self.id = id; self.kind = kind; self.tokenSymbol = tokenSymbol; self.amountDecimal = amountDecimal; self.feeDecimal = feeDecimal
        self.status = status; self.timestampUnix = timestampUnix; self.txHash = txHash; self.counterpartyLabel = counterpartyLabel; self.broadcastMode = broadcastMode
    }
    public var formattedSignedAmount: String { "\(kind.directionPrefix)\(ShieldedDecimalParser.formattedDisplay(amountDecimal)) \(tokenSymbol)" }
}

public struct ShieldedActivitySnapshot: ShieldedRPCModel, Hashable, Sendable {
    public let chainId: UInt64; public let asOfUnix: Int64; public let isEncryptedAtRest: Bool; public let entries: [ShieldedActivityEntry]
    enum CodingKeys: String, CodingKey { case chainId, asOfUnix, isEncryptedAtRest, entries }

    public init(chainId: UInt64, asOfUnix: Int64, isEncryptedAtRest: Bool = true, entries: [ShieldedActivityEntry]) {
        self.chainId = chainId; self.asOfUnix = asOfUnix; self.isEncryptedAtRest = isEncryptedAtRest; self.entries = entries
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        chainId = try c.decode(UInt64.self, forKey: .chainId); asOfUnix = try c.decode(Int64.self, forKey: .asOfUnix)
        isEncryptedAtRest = try c.decodeIfPresent(Bool.self, forKey: .isEncryptedAtRest) ?? true
        entries = try c.decode([ShieldedActivityEntry].self, forKey: .entries)
    }
}

public enum ActivityRedactionMode: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    case redacted, full
    public var id: Self { self }
    public var title: String { self == .redacted ? "Redacted (Recommended)" : "Full (Unredacted)" }
    public var summary: String {
        self == .redacted ? "Shortens 0zk addresses, 0x addresses, and transaction hashes to prefixes before writing."
            : "Includes full 0zk addresses, public addresses, and full transaction hashes. Treat the exported file as sensitive financial data."
    }
}

public enum ShieldedActivityRedactor {
    public static func shortenIdentifier(_ raw: String) -> String {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines), lower = t.lowercased()
        if lower.hasPrefix("0zk") { let b = t.dropFirst(3); return b.count > 8 ? "0zk\(b.prefix(4))..\(b.suffix(4))" : t }
        if lower.hasPrefix("0x") { let b = t.dropFirst(2); return b.count > 10 ? "0x\(b.prefix(b.count >= 48 ? 6 : 4))..\(b.suffix(4))" : t }
        return t
    }
    public static func redactFreeText(_ text: String) -> String {
        text.replacing(/0[zZ][kK][A-Za-z0-9]{10,}/) { shortenIdentifier(String($0.0)) }.replacing(/0[xX][0-9A-Fa-f]{16,}/) { shortenIdentifier(String($0.0)) }
    }
}

public enum ShieldedActivityExporter {
    public enum Format: String, CaseIterable, Hashable, Sendable, Identifiable {
        case csv, plainText
        public var id: Self { self }
        public var title: String { self == .csv ? "CSV" : "Plain text" }
        public var fileExtension: String { self == .csv ? "csv" : "txt" }
    }

    private static func redactedFields(_ e: ShieldedActivityEntry, mode: ActivityRedactionMode) -> (counterparty: String, txHash: String) {
        mode == .redacted ? (ShieldedActivityRedactor.redactFreeText(e.counterpartyLabel), ShieldedActivityRedactor.shortenIdentifier(e.txHash)) : (e.counterpartyLabel, e.txHash)
    }

    public static func exportCSV(_ entries: [ShieldedActivityEntry], mode: ActivityRedactionMode = .redacted) -> String {
        let header = ["timestamp_utc", "id", "kind", "status", "amount", "fee", "token", "broadcast_mode", "counterparty", "tx_hash", "redaction"].map(rfc4180Cell).joined(separator: ",")
        let sorted = sortDeterministically(entries); var lines = [header]; lines.reserveCapacity(sorted.count + 1)
        for e in sorted {
            let (cp, tx) = redactedFields(e, mode: mode)
            lines.append([formatISO8601UTC(e.timestampUnix), e.id, e.kind.rawValue, e.status.rawValue, e.amountDecimal, e.feeDecimal, e.tokenSymbol, e.broadcastMode.rawValue, cp, tx, mode.rawValue].map(safeCSVCell).joined(separator: ","))
        }
        return lines.joined(separator: "\r\n") + "\r\n"
    }

    public static func exportPlainText(_ entries: [ShieldedActivityEntry], mode: ActivityRedactionMode = .redacted, chainId: UInt64? = nil, exportedAtUnix: Int64? = nil, totalEntryCount: Int? = nil) -> String {
        let sorted = sortDeterministically(entries)
        let displayCount = totalEntryCount ?? sorted.count
        var lines = ["Regents Cloak — Shielded Wallet Activity Receipt", "Redaction: \(mode == .redacted ? "Redacted (0zk/0x identifiers shortened)" : "Full (unredacted — sensitive)")"]
        if let chainId { lines.append("Chain ID: \(chainId)") }
        if let exportedAtUnix { lines.append("Exported: \(formatISO8601UTC(exportedAtUnix))") }
        lines.append("Entries: \(displayCount.formatted())"); lines.append(String(repeating: "─", count: 56))
        if sorted.isEmpty { lines.append("No shielded activity recorded.") } else {
            for e in sorted {
                let (cp, tx) = redactedFields(e, mode: mode)
                lines.append("\(formatISO8601UTC(e.timestampUnix))  \(e.kind.title)  \(e.formattedSignedAmount)  [\(e.status.title)]")
                lines.append("  Fee: \(ShieldedDecimalParser.formattedDisplay(e.feeDecimal)) \(e.tokenSymbol)  ·  Broadcast: \(e.broadcastMode.title)")
                if !cp.isEmpty { lines.append("  Counterparty: \(cp)") }
                if !tx.isEmpty { lines.append("  Tx: \(tx)") }
            }
        }
        return lines.joined(separator: "\n") + "\n"
    }

    public static func topDeterministically(_ entries: [ShieldedActivityEntry], limit: Int) -> [ShieldedActivityEntry] {
        guard limit > 0, !entries.isEmpty else { return [] }
        if entries.count <= limit { return sortDeterministically(entries) }
        var top: [ShieldedActivityEntry] = []
        top.reserveCapacity(limit + 1)
        for e in entries {
            let idx = top.firstIndex { e.timestampUnix != $0.timestampUnix ? e.timestampUnix > $0.timestampUnix : e.id < $0.id }
            if let idx { top.insert(e, at: idx); if top.count > limit { top.removeLast() } }
            else if top.count < limit { top.append(e) }
        }
        return top
    }

    public static func safeCSVCell(_ value: String) -> String { rfc4180Cell(neutralizeFormulaInjection(value)) }
    static func neutralizeFormulaInjection(_ value: String) -> String {
        let triggers: Set<Character> = ["=", "+", "-", "@", "\t", "\r"]
        if let f = value.first, triggers.contains(f) { return "'\(value)" }
        if let f = value.first(where: { $0 != " " }), triggers.contains(f) { return "'\(value)" }
        return value
    }
    private static func rfc4180Cell(_ value: String) -> String {
        value.contains(where: { $0 == "," || $0 == "\"" || $0 == "\n" || $0 == "\r" }) ? "\"\(value.replacingOccurrences(of: "\"", with: "\"\""))\"" : value
    }
    private static func sortDeterministically(_ entries: [ShieldedActivityEntry]) -> [ShieldedActivityEntry] {
        entries.sorted { $0.timestampUnix != $1.timestampUnix ? $0.timestampUnix > $1.timestampUnix : $0.id < $1.id }
    }
    static func formatISO8601UTC(_ unix: Int64) -> String {
        Date(timeIntervalSince1970: TimeInterval(unix)).formatted(Date.ISO8601FormatStyle(timeZone: .gmt).year().month().day().time(includingFractionalSeconds: false).timeZone(separator: .omitted))
    }
}

public protocol ShieldedWalletPhase2DataSource: Sendable {
    func loadPoolStats(chainId: UInt64) async throws -> PoolAnonymitySnapshot
    func loadNotesAndUTXOs(chainId: UInt64) async throws -> ShieldedNotesSnapshot
    func loadActivityHistory(chainId: UInt64) async throws -> ShieldedActivitySnapshot
}

public struct ShieldedWalletPhase2PreviewSource: ShieldedWalletPhase2DataSource {
    public let referenceNowUnix: Int64; public let simulateStalePoolStats: Bool
    public init(referenceNowUnix: Int64 = Int64(Date().timeIntervalSince1970), simulateStalePoolStats: Bool = false) {
        self.referenceNowUnix = referenceNowUnix; self.simulateStalePoolStats = simulateStalePoolStats
    }

    public func loadPoolStats(chainId: UInt64) async throws -> PoolAnonymitySnapshot {
        PoolAnonymitySnapshot(chainId: chainId, asOfUnix: simulateStalePoolStats ? referenceNowUnix - 7200 : referenceNowUnix - 180, staleAfterSeconds: 1800, buckets: [
            .init(tokenSymbol: "USDC", bucketAmountDecimal: "100", depositCount: 64, exitCount: 51, windowDays: 30),
            .init(tokenSymbol: "USDC", bucketAmountDecimal: "500", depositCount: 42, exitCount: 38, windowDays: 30),
            .init(tokenSymbol: "USDC", bucketAmountDecimal: "1000", depositCount: 89, exitCount: 74, windowDays: 30),
            .init(tokenSymbol: "USDC", bucketAmountDecimal: "5000", depositCount: 23, exitCount: 19, windowDays: 30),
            .init(tokenSymbol: "ETH", bucketAmountDecimal: "0.1", depositCount: 53, exitCount: 44, windowDays: 30),
            .init(tokenSymbol: "ETH", bucketAmountDecimal: "0.5", depositCount: 31, exitCount: 27, windowDays: 30),
            .init(tokenSymbol: "ETH", bucketAmountDecimal: "1", depositCount: 72, exitCount: 65, windowDays: 30),
        ], isDistinctDepositorEstimate: false)
    }

    public func loadNotesAndUTXOs(chainId: UInt64) async throws -> ShieldedNotesSnapshot {
        ShieldedNotesSnapshot(chainId: chainId, asOfBlock: 26_610_420, asOfUnix: referenceNowUnix - 45, notes: [
            .init(id: "note-usdc-100", tokenSymbol: "USDC", amountDecimal: "100", chainId: chainId, lockReason: .spendable, receivedAtUnix: referenceNowUnix - 90_000, commitmentPrefix: "0x8a4f91c2b0e1"),
            .init(id: "note-usdc-500", tokenSymbol: "USDC", amountDecimal: "498.75", chainId: chainId, lockReason: .poiStandby(remainingSeconds: 1620, standbyEndsAtUnix: referenceNowUnix + 1620), receivedAtUnix: referenceNowUnix - 1980, commitmentPrefix: "0x3c11d4a7e904"),
            .init(id: "note-eth-01", tokenSymbol: "ETH", amountDecimal: "0.1", chainId: chainId, lockReason: .unconfirmedBlock(confirmations: 4, required: 12), receivedAtUnix: referenceNowUnix - 96, commitmentPrefix: "0x91be07f24a61"),
            .init(id: "note-usdc-inflight", tokenSymbol: "USDC", amountDecimal: "50", chainId: chainId, lockReason: .inFlightBroadcast(txRef: "0xabcdef1234567890abcdef1234567890abcdef1234567890abcdef1234567890"), receivedAtUnix: referenceNowUnix - 180_000, commitmentPrefix: "0x6f20a8d112ce"),
            .init(id: "note-usdc-spent", tokenSymbol: "USDC", amountDecimal: "25", chainId: chainId, lockReason: .spent, receivedAtUnix: referenceNowUnix - 400_000, commitmentPrefix: "0x04de9b77c103"),
        ])
    }

    public func loadActivityHistory(chainId: UInt64) async throws -> ShieldedActivitySnapshot {
        ShieldedActivitySnapshot(chainId: chainId, asOfUnix: referenceNowUnix - 45, isEncryptedAtRest: true, entries: [
            .init(id: "act-01", kind: .shield, tokenSymbol: "USDC", amountDecimal: "500", feeDecimal: "1.25", status: .poiStandby, timestampUnix: referenceNowUnix - 1980, txHash: "0x111122223333444455556666777788889999aaaabbbbccccddddeeeeffff0001", counterpartyLabel: "Self (0x71C7656EC7ab88b098defB751B7401B5f6d8976F)", broadcastMode: .selfEoa),
            .init(id: "act-02", kind: .privateTransfer, tokenSymbol: "USDC", amountDecimal: "100", feeDecimal: "0.35", status: .confirmed, timestampUnix: referenceNowUnix - 90_000, txHash: "0x22223333444455556666777788889999aaaabbbbccccddddeeeeffff00000002", counterpartyLabel: "0zk1qyq8examplepartneraddress9876543210abcdefghijklm", broadcastMode: .publicBroadcaster),
            .init(id: "act-03", kind: .privateAiFund, tokenSymbol: "USDC", amountDecimal: "25", feeDecimal: "0.10", status: .confirmed, timestampUnix: referenceNowUnix - 172_800, txHash: "0x3333444455556666777788889999aaaabbbbccccddddeeeeffff000000000003", counterpartyLabel: "Private AI rail", broadcastMode: .relayAdapt7702),
            .init(id: "act-04", kind: .unshield, tokenSymbol: "ETH", amountDecimal: "0.1", feeDecimal: "0.00025", status: .confirmed, timestampUnix: referenceNowUnix - 259_200, txHash: "0x444455556666777788889999aaaabbbbccccddddeeeeffff0000000000000004", counterpartyLabel: "0xAb5801a7D398351b8bE11C439e05C5B3259aeC9B", broadcastMode: .publicBroadcaster),
        ])
    }
}
