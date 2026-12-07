#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import Foundation

// MARK: - UTXOs / Locked Notes (`cloak-wallet` JSON-RPC: `notes_and_utxos`)

/// Exact spendability and lock state of a shielded note (UTXO).
public enum NoteLockReason: Hashable, Sendable {
    case spendable
    case poiStandby(remainingSeconds: Int, standbyEndsAtUnix: Int64)
    case inFlightBroadcast(txRef: String)
    case unconfirmedBlock(confirmations: Int, required: Int)
    case spent

    public var isSpendable: Bool {
        if case .spendable = self { return true }
        return false
    }

    public var isLocked: Bool {
        switch self {
        case .poiStandby, .inFlightBroadcast, .unconfirmedBlock: true
        case .spendable, .spent: false
        }
    }

    public var isSpent: Bool {
        if case .spent = self { return true }
        return false
    }

    /// Concise status badge title (sentence case).
    public var shortTitle: String {
        switch self {
        case .spendable: "Spendable"
        case .poiStandby: "Innocence standby"
        case .inFlightBroadcast: "Sending"
        case .unconfirmedBlock: "Confirming"
        case .spent: "Spent"
        }
    }

    /// SF Symbol paired with the state so color is never the sole indicator.
    public var systemImage: String {
        switch self {
        case .spendable: "checkmark.circle.fill"
        case .poiStandby: "hourglass"
        case .inFlightBroadcast: "paperplane.circle.fill"
        case .unconfirmedBlock: "clock.badge.checkmark"
        case .spent: "minus.circle"
        }
    }

    /// Plain-English explanation with live remaining countdown for POI standby.
    public func liveDetail(nowUnix: Int64) -> String {
        switch self {
        case .spendable:
            return "Ready to send privately or withdraw."
        case let .poiStandby(remainingSeconds, standbyEndsAtUnix):
            let remaining: Int64 = if standbyEndsAtUnix > 0 {
                max(0, standbyEndsAtUnix - nowUnix)
            } else {
                Int64(max(0, remainingSeconds))
            }
            if remaining == 0 {
                return "Proof of Innocence standby window has elapsed. Sync to unlock."
            }
            return "Waiting for Proof of Innocence check · \(Self.formatCountdown(remaining)) remaining."
        case let .inFlightBroadcast(txRef):
            let shortRef = ShieldedActivityRedactor.shortenIdentifier(txRef)
            return "Broadcast in flight (\(shortRef)). Locked until confirmed or dropped."
        case let .unconfirmedBlock(confirmations, required):
            let clamped = max(0, confirmations)
            let needed = max(1, required)
            let word = needed == 1 ? "block confirmation" : "block confirmations"
            return "\(clamped) of \(needed) \(word)."
        case .spent:
            return "Nullifier spent in a prior transaction."
        }
    }

    /// Formats a countdown in compact human-readable form (`45s`, `14m`, `1h 12m`, `2d 3h`).
    public static func formatCountdown(_ seconds: Int64) -> String {
        let clamped = max(0, seconds)
        if clamped < 60 { return "\(clamped)s" }
        let minutes = clamped / 60
        if minutes < 60 { return "\(minutes)m" }
        let hours = minutes / 60
        if hours < 24 {
            let remMinutes = minutes % 60
            return remMinutes == 0 ? "\(hours)h" : "\(hours)h \(remMinutes)m"
        }
        let days = hours / 24
        let remHours = hours % 24
        return remHours == 0 ? "\(days)d" : "\(days)d \(remHours)h"
    }
}

extension NoteLockReason: Codable {
    private enum CodingKeys: String, CodingKey {
        case kind
        case remainingSeconds
        case standbyEndsAtUnix
        case txRef
        case confirmations
        case required
    }

    public init(from decoder: any Decoder) throws {
        // Accept plain string shorthand ("spendable" / "spent").
        if let single = try? decoder.singleValueContainer(),
           let rawKind = try? single.decode(String.self)
        {
            switch Self.normalizedKind(rawKind) {
            case "spendable":
                self = .spendable
                return
            case "spent":
                self = .spent
                return
            default:
                throw DecodingError.dataCorruptedError(
                    in: single,
                    debugDescription: "Unsupported shorthand NoteLockReason '\(rawKind)'."
                )
            }
        }

        let container = try decoder.container(keyedBy: CodingKeys.self)
        let rawKind = try container.decode(String.self, forKey: .kind)
        switch Self.normalizedKind(rawKind) {
        case "spendable":
            self = .spendable
        case "poistandby":
            let remaining = try container.decode(Int.self, forKey: .remainingSeconds)
            let endsAt = try container.decode(Int64.self, forKey: .standbyEndsAtUnix)
            self = .poiStandby(remainingSeconds: max(0, remaining), standbyEndsAtUnix: endsAt)
        case "inflightbroadcast":
            let txRef = try container.decode(String.self, forKey: .txRef)
            self = .inFlightBroadcast(txRef: txRef)
        case "unconfirmedblock":
            let confirmations = try container.decode(Int.self, forKey: .confirmations)
            let required = try container.decode(Int.self, forKey: .required)
            self = .unconfirmedBlock(confirmations: max(0, confirmations), required: max(1, required))
        case "spent":
            self = .spent
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .kind,
                in: container,
                debugDescription: "Unknown NoteLockReason kind '\(rawKind)'."
            )
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .spendable:
            try container.encode("spendable", forKey: .kind)
        case let .poiStandby(remainingSeconds, standbyEndsAtUnix):
            try container.encode("poiStandby", forKey: .kind)
            try container.encode(remainingSeconds, forKey: .remainingSeconds)
            try container.encode(standbyEndsAtUnix, forKey: .standbyEndsAtUnix)
        case let .inFlightBroadcast(txRef):
            try container.encode("inFlightBroadcast", forKey: .kind)
            try container.encode(txRef, forKey: .txRef)
        case let .unconfirmedBlock(confirmations, required):
            try container.encode("unconfirmedBlock", forKey: .kind)
            try container.encode(confirmations, forKey: .confirmations)
            try container.encode(required, forKey: .required)
        case .spent:
            try container.encode("spent", forKey: .kind)
        }
    }

    private static func normalizedKind(_ raw: String) -> String {
        raw.replacingOccurrences(of: "_", with: "")
            .replacingOccurrences(of: "-", with: "")
            .lowercased()
    }
}

/// One shielded UTXO note returned by `cloak-wallet` JSON-RPC `notes_and_utxos`.
public struct ShieldedNoteRecord: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let tokenSymbol: String
    /// Exact decimal amount string (POSIX `.` separator).
    public let amountDecimal: String
    public let chainId: UInt64
    public let lockReason: NoteLockReason
    public let receivedAtUnix: Int64
    public let commitmentPrefix: String

    public init(
        id: String,
        tokenSymbol: String,
        amountDecimal: String,
        chainId: UInt64,
        lockReason: NoteLockReason,
        receivedAtUnix: Int64,
        commitmentPrefix: String
    ) {
        self.id = id
        self.tokenSymbol = tokenSymbol
        self.amountDecimal = amountDecimal
        self.chainId = chainId
        self.lockReason = lockReason
        self.receivedAtUnix = receivedAtUnix
        self.commitmentPrefix = commitmentPrefix
    }

    public var formattedAmount: String {
        "\(ShieldedDecimalParser.formattedDisplay(amountDecimal)) \(tokenSymbol)"
    }
}

/// Envelope returned by `cloak-wallet` JSON-RPC `notes_and_utxos`.
public struct ShieldedNotesSnapshot: Codable, Hashable, Sendable {
    public let chainId: UInt64
    public let asOfBlock: UInt64
    public let asOfUnix: Int64
    public let notes: [ShieldedNoteRecord]

    public init(
        chainId: UInt64,
        asOfBlock: UInt64,
        asOfUnix: Int64,
        notes: [ShieldedNoteRecord]
    ) {
        self.chainId = chainId
        self.asOfBlock = asOfBlock
        self.asOfUnix = asOfUnix
        self.notes = notes
    }

    public static func decodeRPC(_ data: Data) throws -> ShieldedNotesSnapshot {
        try ShieldedWalletPhase2Codec.decoder().decode(ShieldedNotesSnapshot.self, from: data)
    }

    public var spendableNotes: [ShieldedNoteRecord] {
        notes
            .filter(\.lockReason.isSpendable)
            .sorted { $0.receivedAtUnix > $1.receivedAtUnix }
    }

    public var lockedNotes: [ShieldedNoteRecord] {
        notes
            .filter(\.lockReason.isLocked)
            .sorted { $0.receivedAtUnix > $1.receivedAtUnix }
    }

    public var spentNotes: [ShieldedNoteRecord] {
        notes
            .filter(\.lockReason.isSpent)
            .sorted { $0.receivedAtUnix > $1.receivedAtUnix }
    }
}

// MARK: - Encrypted Activity History (`cloak-wallet` JSON-RPC: `activity_history`)

/// Operation type for a shielded action or activity timeline entry.
public enum ShieldedActionKind: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    case shield
    case privateTransfer
    case unshield
    case privateAiFund

    public var id: Self { self }

    public var title: String {
        switch self {
        case .shield: "Shield"
        case .privateTransfer: "Private send"
        case .unshield: "Unshield"
        case .privateAiFund: "Private AI fund"
        }
    }

    public var systemImage: String {
        switch self {
        case .shield: "arrow.down.circle"
        case .privateTransfer: "lock.shield"
        case .unshield: "arrow.up.circle"
        case .privateAiFund: "sparkles"
        }
    }

    public var directionPrefix: String {
        switch self {
        case .shield: "+"
        case .privateTransfer: "→"
        case .unshield, .privateAiFund: "−"
        }
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self)
        let normalized = raw.replacingOccurrences(of: "_", with: "")
            .replacingOccurrences(of: "-", with: "")
            .lowercased()
        switch normalized {
        case "shield", "deposit":
            self = .shield
        case "privatetransfer", "send":
            self = .privateTransfer
        case "unshield", "withdraw":
            self = .unshield
        case "privateaifund":
            self = .privateAiFund
        default:
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unknown ShieldedActionKind '\(raw)'."
            )
        }
    }
}

/// Settlement state of a recorded activity entry.
public enum ShieldedActivityStatus: String, Codable, Hashable, Sendable {
    case pending
    case poiStandby
    case confirmed
    case failed

    public var title: String {
        switch self {
        case .pending: "Pending"
        case .poiStandby: "Innocence standby"
        case .confirmed: "Confirmed"
        case .failed: "Failed"
        }
    }

    public var systemImage: String {
        switch self {
        case .pending: "clock"
        case .poiStandby: "hourglass"
        case .confirmed: "checkmark.circle.fill"
        case .failed: "exclamationmark.circle.fill"
        }
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self)
        let normalized = raw.replacingOccurrences(of: "_", with: "")
            .replacingOccurrences(of: "-", with: "")
            .lowercased()
        switch normalized {
        case "pending": self = .pending
        case "poistandby": self = .poiStandby
        case "confirmed": self = .confirmed
        case "failed": self = .failed
        default:
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unknown ShieldedActivityStatus '\(raw)'."
            )
        }
    }
}

/// Broadcast relay path used to submit a shielded transaction.
public enum ShieldedBroadcastMode: String, Codable, Hashable, Sendable {
    case relayAdapt7702
    case publicBroadcaster
    case selfEoa

    public var title: String {
        switch self {
        case .relayAdapt7702: "Relay Adapt (EIP-7702)"
        case .publicBroadcaster: "Public Broadcaster"
        case .selfEoa: "Self-funded EOA"
        }
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self)
        let normalized = raw.replacingOccurrences(of: "_", with: "")
            .replacingOccurrences(of: "-", with: "")
            .lowercased()
        switch normalized {
        case "relayadapt7702": self = .relayAdapt7702
        case "publicbroadcaster": self = .publicBroadcaster
        case "selfeoa": self = .selfEoa
        default:
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unknown ShieldedBroadcastMode '\(raw)'."
            )
        }
    }
}

/// One locally encrypted shielded activity entry returned by `cloak-wallet` JSON-RPC `activity_history`.
public struct ShieldedActivityEntry: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let kind: ShieldedActionKind
    public let tokenSymbol: String
    public let amountDecimal: String
    public let feeDecimal: String
    public let status: ShieldedActivityStatus
    public let timestampUnix: Int64
    public let txHash: String
    public let counterpartyLabel: String
    public let broadcastMode: ShieldedBroadcastMode

    public init(
        id: String,
        kind: ShieldedActionKind,
        tokenSymbol: String,
        amountDecimal: String,
        feeDecimal: String,
        status: ShieldedActivityStatus,
        timestampUnix: Int64,
        txHash: String,
        counterpartyLabel: String,
        broadcastMode: ShieldedBroadcastMode
    ) {
        self.id = id
        self.kind = kind
        self.tokenSymbol = tokenSymbol
        self.amountDecimal = amountDecimal
        self.feeDecimal = feeDecimal
        self.status = status
        self.timestampUnix = timestampUnix
        self.txHash = txHash
        self.counterpartyLabel = counterpartyLabel
        self.broadcastMode = broadcastMode
    }

    public var formattedSignedAmount: String {
        "\(kind.directionPrefix)\(ShieldedDecimalParser.formattedDisplay(amountDecimal)) \(tokenSymbol)"
    }
}

/// Envelope returned by `cloak-wallet` JSON-RPC `activity_history`.
public struct ShieldedActivitySnapshot: Codable, Hashable, Sendable {
    public let chainId: UInt64
    public let asOfUnix: Int64
    public let isEncryptedAtRest: Bool
    public let entries: [ShieldedActivityEntry]

    enum CodingKeys: String, CodingKey {
        case chainId
        case asOfUnix
        case isEncryptedAtRest
        case entries
    }

    public init(
        chainId: UInt64,
        asOfUnix: Int64,
        isEncryptedAtRest: Bool = true,
        entries: [ShieldedActivityEntry]
    ) {
        self.chainId = chainId
        self.asOfUnix = asOfUnix
        self.isEncryptedAtRest = isEncryptedAtRest
        self.entries = entries
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.chainId = try container.decode(UInt64.self, forKey: .chainId)
        self.asOfUnix = try container.decode(Int64.self, forKey: .asOfUnix)
        self.isEncryptedAtRest = try container.decodeIfPresent(Bool.self, forKey: .isEncryptedAtRest) ?? true
        self.entries = try container.decode([ShieldedActivityEntry].self, forKey: .entries)
    }

    public static func decodeRPC(_ data: Data) throws -> ShieldedActivitySnapshot {
        try ShieldedWalletPhase2Codec.decoder().decode(ShieldedActivitySnapshot.self, from: data)
    }
}

// MARK: - Redacted-by-Default Activity Exporter (RFC-4180 CSV & Plain Text)

/// Export redaction level. `.redacted` is ALWAYS the default.
public enum ActivityRedactionMode: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    case redacted
    case full

    public var id: Self { self }

    public var title: String {
        switch self {
        case .redacted: "Redacted (Recommended)"
        case .full: "Full (Unredacted)"
        }
    }

    public var summary: String {
        switch self {
        case .redacted:
            "Shortens 0zk addresses, 0x addresses, and transaction hashes to prefixes before writing."
        case .full:
            "Includes full 0zk addresses, public addresses, and full transaction hashes. Treat the exported file as sensitive financial data."
        }
    }
}

/// Deterministic scrubber for `0zk` addresses, `0x` EOAs, and transaction hashes.
public enum ShieldedActivityRedactor {
    /// Shortens a single identifier (`0zk...`, `0x...`) to a non-identifying prefix/suffix.
    public static func shortenIdentifier(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let lower = trimmed.lowercased()
        if lower.hasPrefix("0zk") {
            let body = trimmed.dropFirst(3)
            guard body.count > 8 else { return trimmed }
            return "0zk\(body.prefix(4))..\(body.suffix(4))"
        }
        if lower.hasPrefix("0x") {
            let body = trimmed.dropFirst(2)
            guard body.count > 10 else { return trimmed }
            let prefixLen = body.count >= 48 ? 6 : 4
            return "0x\(body.prefix(prefixLen))..\(body.suffix(4))"
        }
        return trimmed
    }

    /// Scrubs any embedded `0zk` addresses, `0x` EVM addresses, or `0x` tx hashes inside free-form text.
    public static func redactFreeText(_ text: String) -> String {
        var output = text
        // 1. Scrub 0zk addresses (case-insensitive prefix, 10+ alphanumeric chars after 0zk).
        let zeroZkRegex = /0[zZ][kK][A-Za-z0-9]{10,}/
        output = output.replacing(zeroZkRegex) { match in
            shortenIdentifier(String(match.0))
        }
        // 2. Scrub 0x hashes and EVM addresses (16+ hex characters after 0x).
        let hexRegex = /0[xX][0-9A-Fa-f]{16,}/
        output = output.replacing(hexRegex) { match in
            shortenIdentifier(String(match.0))
        }
        return output
    }
}

/// Deterministic RFC-4180 CSV and plain-text exporter for shielded wallet activity.
///
/// Safety guarantees:
/// - Defaults strictly to `.redacted` (full `0zk`, EOA, and tx hashes scrubbed).
/// - Neutralizes CSV spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`)
///   on every exported cell before RFC-4180 quoting.
public enum ShieldedActivityExporter {
    /// Export format supported by the macOS Activity Export sheet.
    public enum Format: String, CaseIterable, Hashable, Sendable, Identifiable {
        case csv
        case plainText

        public var id: Self { self }

        public var title: String {
            switch self {
            case .csv: "CSV"
            case .plainText: "Plain text"
            }
        }

        public var fileExtension: String {
            switch self {
            case .csv: "csv"
            case .plainText: "txt"
            }
        }
    }

    /// Exports activity entries to RFC-4180 CSV (`\r\n` line endings).
    public static func exportCSV(
        _ entries: [ShieldedActivityEntry],
        mode: ActivityRedactionMode = .redacted
    ) -> String {
        let header = [
            "timestamp_utc",
            "id",
            "kind",
            "status",
            "amount",
            "fee",
            "token",
            "broadcast_mode",
            "counterparty",
            "tx_hash",
            "redaction",
        ].map(rfc4180Cell).joined(separator: ",")

        let sorted = sortDeterministically(entries)
        var lines: [String] = [header]
        lines.reserveCapacity(sorted.count + 1)

        for entry in sorted {
            let counterparty = switch mode {
            case .redacted: ShieldedActivityRedactor.redactFreeText(entry.counterpartyLabel)
            case .full: entry.counterpartyLabel
            }
            let txHash = switch mode {
            case .redacted: ShieldedActivityRedactor.shortenIdentifier(entry.txHash)
            case .full: entry.txHash
            }
            let cells = [
                formatISO8601UTC(entry.timestampUnix),
                entry.id,
                entry.kind.rawValue,
                entry.status.rawValue,
                entry.amountDecimal,
                entry.feeDecimal,
                entry.tokenSymbol,
                entry.broadcastMode.rawValue,
                counterparty,
                txHash,
                mode.rawValue,
            ].map(safeCSVCell)
            lines.append(cells.joined(separator: ","))
        }

        return lines.joined(separator: "\r\n") + "\r\n"
    }

    /// Exports activity entries as a human-readable plain-text receipt log.
    public static func exportPlainText(
        _ entries: [ShieldedActivityEntry],
        mode: ActivityRedactionMode = .redacted,
        chainId: UInt64? = nil,
        exportedAtUnix: Int64? = nil
    ) -> String {
        let sorted = sortDeterministically(entries)
        var lines: [String] = [
            "Regents Cloak — Shielded Wallet Activity Receipt",
            "Redaction: \(mode == .redacted ? "Redacted (0zk/0x identifiers shortened)" : "Full (unredacted — sensitive)")",
        ]
        if let chainId {
            lines.append("Chain ID: \(chainId)")
        }
        if let exportedAtUnix {
            lines.append("Exported: \(formatISO8601UTC(exportedAtUnix))")
        }
        lines.append("Entries: \(sorted.count)")
        lines.append(String(repeating: "─", count: 56))

        if sorted.isEmpty {
            lines.append("No shielded activity recorded.")
        } else {
            for entry in sorted {
                let counterparty = switch mode {
                case .redacted: ShieldedActivityRedactor.redactFreeText(entry.counterpartyLabel)
                case .full: entry.counterpartyLabel
                }
                let txHash = switch mode {
                case .redacted: ShieldedActivityRedactor.shortenIdentifier(entry.txHash)
                case .full: entry.txHash
                }
                lines.append("\(formatISO8601UTC(entry.timestampUnix))  \(entry.kind.title)  \(entry.formattedSignedAmount)  [\(entry.status.title)]")
                lines.append("  Fee: \(ShieldedDecimalParser.formattedDisplay(entry.feeDecimal)) \(entry.tokenSymbol)  ·  Broadcast: \(entry.broadcastMode.title)")
                if !counterparty.isEmpty {
                    lines.append("  Counterparty: \(counterparty)")
                }
                if !txHash.isEmpty {
                    lines.append("  Tx: \(txHash)")
                }
            }
        }

        return lines.joined(separator: "\n") + "\n"
    }

    /// Neutralizes spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`) and applies RFC-4180 quoting.
    public static func safeCSVCell(_ value: String) -> String {
        let neutralized = neutralizeFormulaInjection(value)
        return rfc4180Cell(neutralized)
    }

    static func neutralizeFormulaInjection(_ value: String) -> String {
        guard !value.isEmpty else { return value }
        let triggers: Set<Character> = ["=", "+", "-", "@", "\t", "\r"]
        if let first = value.first, triggers.contains(first) {
            return "'\(value)"
        }
        // Also guard leading spaces followed by a formula trigger (some spreadsheet parsers trim first).
        if let firstNonSpace = value.first(where: { $0 != " " }), triggers.contains(firstNonSpace) {
            return "'\(value)"
        }
        return value
    }

    private static func rfc4180Cell(_ value: String) -> String {
        let needsQuoting = value.contains { $0 == "," || $0 == "\"" || $0 == "\n" || $0 == "\r" }
        guard needsQuoting else { return value }
        let escaped = value.replacingOccurrences(of: "\"", with: "\"\"")
        return "\"\(escaped)\""
    }

    private static func sortDeterministically(_ entries: [ShieldedActivityEntry]) -> [ShieldedActivityEntry] {
        entries.sorted { lhs, rhs in
            if lhs.timestampUnix != rhs.timestampUnix {
                return lhs.timestampUnix > rhs.timestampUnix
            }
            return lhs.id < rhs.id
        }
    }

    static func formatISO8601UTC(_ unix: Int64) -> String {
        Date(timeIntervalSince1970: TimeInterval(unix)).formatted(
            Date.ISO8601FormatStyle(timeZone: .gmt)
                .year()
                .month()
                .day()
                .time(includingFractionalSeconds: false)
                .timeZone(separator: .omitted)
        )
    }
}

// MARK: - Phase 2 Data Source Seam & Synthetic Preview Adapter

/// Clean seam allowing `ShieldedWalletView` / `ShieldedWalletActionSheet` to load
/// Phase 2 pool stats, UTXOs/notes, and encrypted activity from `cloak-wallet` RPC
/// or from a deterministic fixture in tests and SwiftUI previews.
public protocol ShieldedWalletPhase2DataSource: Sendable {
    func loadPoolStats(chainId: UInt64) async throws -> PoolAnonymitySnapshot
    func loadNotesAndUTXOs(chainId: UInt64) async throws -> ShieldedNotesSnapshot
    func loadActivityHistory(chainId: UInt64) async throws -> ShieldedActivitySnapshot
}

/// Deterministic synthetic fixture adapter for tests, previews, and offline wiring verification.
public struct ShieldedWalletPhase2PreviewSource: ShieldedWalletPhase2DataSource {
    public let referenceNowUnix: Int64
    public let simulateStalePoolStats: Bool

    public init(
        referenceNowUnix: Int64 = Int64(Date().timeIntervalSince1970),
        simulateStalePoolStats: Bool = false
    ) {
        self.referenceNowUnix = referenceNowUnix
        self.simulateStalePoolStats = simulateStalePoolStats
    }

    public func loadPoolStats(chainId: UInt64) async throws -> PoolAnonymitySnapshot {
        let asOf = simulateStalePoolStats ? referenceNowUnix - 7200 : referenceNowUnix - 180
        return PoolAnonymitySnapshot(
            chainId: chainId,
            asOfUnix: asOf,
            staleAfterSeconds: 1800,
            buckets: [
                PoolBucketStat(tokenSymbol: "USDC", bucketAmountDecimal: "100", depositCount: 64, exitCount: 51, windowDays: 30),
                PoolBucketStat(tokenSymbol: "USDC", bucketAmountDecimal: "500", depositCount: 42, exitCount: 38, windowDays: 30),
                PoolBucketStat(tokenSymbol: "USDC", bucketAmountDecimal: "1000", depositCount: 89, exitCount: 74, windowDays: 30),
                PoolBucketStat(tokenSymbol: "USDC", bucketAmountDecimal: "5000", depositCount: 23, exitCount: 19, windowDays: 30),
                PoolBucketStat(tokenSymbol: "ETH", bucketAmountDecimal: "0.1", depositCount: 53, exitCount: 44, windowDays: 30),
                PoolBucketStat(tokenSymbol: "ETH", bucketAmountDecimal: "0.5", depositCount: 31, exitCount: 27, windowDays: 30),
                PoolBucketStat(tokenSymbol: "ETH", bucketAmountDecimal: "1", depositCount: 72, exitCount: 65, windowDays: 30),
            ],
            isDistinctDepositorEstimate: false
        )
    }

    public func loadNotesAndUTXOs(chainId: UInt64) async throws -> ShieldedNotesSnapshot {
        ShieldedNotesSnapshot(
            chainId: chainId,
            asOfBlock: 26_610_420,
            asOfUnix: referenceNowUnix - 45,
            notes: [
                ShieldedNoteRecord(
                    id: "note-usdc-100",
                    tokenSymbol: "USDC",
                    amountDecimal: "100",
                    chainId: chainId,
                    lockReason: .spendable,
                    receivedAtUnix: referenceNowUnix - 90_000,
                    commitmentPrefix: "0x8a4f91c2b0e1"
                ),
                ShieldedNoteRecord(
                    id: "note-usdc-500",
                    tokenSymbol: "USDC",
                    amountDecimal: "498.75",
                    chainId: chainId,
                    lockReason: .poiStandby(remainingSeconds: 1620, standbyEndsAtUnix: referenceNowUnix + 1620),
                    receivedAtUnix: referenceNowUnix - 1980,
                    commitmentPrefix: "0x3c11d4a7e904"
                ),
                ShieldedNoteRecord(
                    id: "note-eth-01",
                    tokenSymbol: "ETH",
                    amountDecimal: "0.1",
                    chainId: chainId,
                    lockReason: .unconfirmedBlock(confirmations: 4, required: 12),
                    receivedAtUnix: referenceNowUnix - 96,
                    commitmentPrefix: "0x91be07f24a61"
                ),
                ShieldedNoteRecord(
                    id: "note-usdc-inflight",
                    tokenSymbol: "USDC",
                    amountDecimal: "50",
                    chainId: chainId,
                    lockReason: .inFlightBroadcast(txRef: "0xabcdef1234567890abcdef1234567890abcdef1234567890abcdef1234567890"),
                    receivedAtUnix: referenceNowUnix - 180_000,
                    commitmentPrefix: "0x6f20a8d112ce"
                ),
                ShieldedNoteRecord(
                    id: "note-usdc-spent",
                    tokenSymbol: "USDC",
                    amountDecimal: "25",
                    chainId: chainId,
                    lockReason: .spent,
                    receivedAtUnix: referenceNowUnix - 400_000,
                    commitmentPrefix: "0x04de9b77c103"
                ),
            ]
        )
    }

    public func loadActivityHistory(chainId: UInt64) async throws -> ShieldedActivitySnapshot {
        ShieldedActivitySnapshot(
            chainId: chainId,
            asOfUnix: referenceNowUnix - 45,
            isEncryptedAtRest: true,
            entries: [
                ShieldedActivityEntry(
                    id: "act-01",
                    kind: .shield,
                    tokenSymbol: "USDC",
                    amountDecimal: "500",
                    feeDecimal: "1.25",
                    status: .poiStandby,
                    timestampUnix: referenceNowUnix - 1980,
                    txHash: "0x111122223333444455556666777788889999aaaabbbbccccddddeeeeffff0001",
                    counterpartyLabel: "Self (0x71C7656EC7ab88b098defB751B7401B5f6d8976F)",
                    broadcastMode: .selfEoa
                ),
                ShieldedActivityEntry(
                    id: "act-02",
                    kind: .privateTransfer,
                    tokenSymbol: "USDC",
                    amountDecimal: "100",
                    feeDecimal: "0.35",
                    status: .confirmed,
                    timestampUnix: referenceNowUnix - 90_000,
                    txHash: "0x22223333444455556666777788889999aaaabbbbccccddddeeeeffff00000002",
                    counterpartyLabel: "0zk1qyq8examplepartneraddress9876543210abcdefghijklm",
                    broadcastMode: .publicBroadcaster
                ),
                ShieldedActivityEntry(
                    id: "act-03",
                    kind: .privateAiFund,
                    tokenSymbol: "USDC",
                    amountDecimal: "25",
                    feeDecimal: "0.10",
                    status: .confirmed,
                    timestampUnix: referenceNowUnix - 172_800,
                    txHash: "0x3333444455556666777788889999aaaabbbbccccddddeeeeffff000000000003",
                    counterpartyLabel: "Private AI rail",
                    broadcastMode: .relayAdapt7702
                ),
                ShieldedActivityEntry(
                    id: "act-04",
                    kind: .unshield,
                    tokenSymbol: "ETH",
                    amountDecimal: "0.1",
                    feeDecimal: "0.00025",
                    status: .confirmed,
                    timestampUnix: referenceNowUnix - 259_200,
                    txHash: "0x444455556666777788889999aaaabbbbccccddddeeeeffff0000000000000004",
                    counterpartyLabel: "0xAb5801a7D398351b8bE11C439e05C5B3259aeC9B",
                    broadcastMode: .publicBroadcaster
                ),
            ]
        )
    }
}
#endif
