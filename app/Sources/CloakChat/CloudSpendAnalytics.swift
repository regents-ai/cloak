import CloakControl
import Foundation

/// Pure, privacy-preserving multi-rail spend and credit analytics engine uniting
/// Native Chat (`Turn.cloudUsage`) and Connected Apps (`SpendReceipt`) across
/// all four Private Cloud rails (Boundless Tempo USDC.e, NEAR AI, Venice DIEM &
/// x402, and Anon Inference zkAPI ETH).
///
/// Privacy invariants (enforced structurally by the types):
/// - NEVER accepts or exports prompt text, reply text, conversation titles,
///   redaction originals, wallet private keys, API keys, or local file paths.
/// - Strictly separates recurring DIEM credits, USD/account credits, on-chain
///   wallet stablecoins, zkAPI ETH deposit deductions, and unresolved/unknown events.
public enum CloudSpendAnalytics {
    public enum Timeframe: String, CaseIterable, Identifiable, Codable, Sendable {
        case today
        case sevenDays
        case thirtyDays
        case allTime

        public var id: Self { self }

        public var title: String {
            switch self {
            case .today: "Today"
            case .sevenDays: "7 Days"
            case .thirtyDays: "30 Days"
            case .allTime: "All"
            }
        }

        public func cutoff(relativeTo now: Date, calendar: Calendar = .current) -> Date? {
            switch self {
            case .today:
                calendar.startOfDay(for: now)
            case .sevenDays:
                calendar.date(byAdding: .day, value: -7, to: now)
            case .thirtyDays:
                calendar.date(byAdding: .day, value: -30, to: now)
            case .allTime:
                nil
            }
        }
    }

    public enum ProviderFilter: String, CaseIterable, Identifiable, Codable, Sendable {
        case all
        case boundless
        case near
        case venice
        case zkapi

        public var id: Self { self }

        public var title: String {
            switch self {
            case .all: "All Providers"
            case .boundless: "Boundless"
            case .near: "NEAR AI"
            case .venice: "Venice"
            case .zkapi: "Anon Inference"
            }
        }

        public func matches(providerID: String) -> Bool {
            switch self {
            case .all: true
            case .boundless: providerID == "boundless"
            case .near: providerID == "near"
            case .venice: providerID == "venice"
            case .zkapi: providerID == "zkapi"
            }
        }
    }

    public enum Source: String, Codable, Equatable, Sendable {
        case chat = "chat"
        case connectedApp = "connected_app"

        public var label: String {
            switch self {
            case .chat: "Chat"
            case .connectedApp: "Connected App"
            }
        }
    }

    /// One strictly privacy-safe normalized cloud usage event.
    public struct Event: Codable, Equatable, Identifiable, Sendable {
        public let id: String
        public let timestamp: Date
        public let source: Source
        public let providerID: String
        public let providerName: String
        public let serviceLabel: String
        public let fundingKind: SpendFundingKind
        public let costSource: SpendCostSource
        /// `"settled"`, `"estimated"`, `"unresolved"`, `"ambiguous"`, `"reserved"`, `"released"`, or `"failed"`.
        public let status: String
        public let computeValueMicroUSD: UInt64?
        public let diemCreditsMicroUSD: UInt64?
        public let usdCreditsMicroUSD: UInt64?
        public let ethSpentGwei: UInt64?
        public let railLabel: String
        public let promptTokens: Int?
        public let answerTokens: Int?
        public let note: String?

        public init(
            id: String,
            timestamp: Date,
            source: Source,
            providerID: String,
            providerName: String,
            serviceLabel: String,
            fundingKind: SpendFundingKind,
            costSource: SpendCostSource,
            status: String,
            computeValueMicroUSD: UInt64?,
            diemCreditsMicroUSD: UInt64? = nil,
            usdCreditsMicroUSD: UInt64? = nil,
            ethSpentGwei: UInt64? = nil,
            railLabel: String,
            promptTokens: Int? = nil,
            answerTokens: Int? = nil,
            note: String? = nil
        ) {
            self.id = id
            self.timestamp = timestamp
            self.source = source
            self.providerID = providerID
            self.providerName = providerName
            self.serviceLabel = serviceLabel
            self.fundingKind = fundingKind
            self.costSource = costSource
            self.status = status
            self.computeValueMicroUSD = computeValueMicroUSD
            self.diemCreditsMicroUSD = diemCreditsMicroUSD
            self.usdCreditsMicroUSD = usdCreditsMicroUSD
            self.ethSpentGwei = ethSpentGwei
            self.railLabel = railLabel
            self.promptTokens = promptTokens
            self.answerTokens = answerTokens
            self.note = note
        }

        public var isUnresolved: Bool {
            status == "unresolved" || status == "ambiguous" || costSource == .unknown
        }

        public var isNonChargeOutcome: Bool {
            status == "released" || status == "failed"
        }

        /// Compact display amount respecting funding unit (DIEM, ETH, USD/estimated, or status).
        public var formattedAmount: String {
            if status == "released" { return "Released" }
            if status == "failed" { return "Failed" }
            if status == "reserved" {
                if let maxVal = computeValueMicroUSD {
                    return "Hold \(ArcUSDC(microUnits: maxVal).formattedUSD)"
                }
                return "Pending"
            }
            if isUnresolved {
                return "Unknown"
            }
            if let ethSpentGwei, ethSpentGwei > 0 {
                return UnifiedBalanceSummary.formatETH(gwei: ethSpentGwei)
            }
            var parts: [String] = []
            if let diem = diemCreditsMicroUSD, diem > 0 {
                parts.append("\(SpendReceipt.formatDIEM(microUnits: diem)) DIEM")
            }
            if let usd = usdCreditsMicroUSD, usd > 0 {
                parts.append(ArcUSDC(microUnits: usd).formattedUSD)
            }
            if !parts.isEmpty {
                return parts.joined(separator: " + ")
            }
            if let compute = computeValueMicroUSD {
                let text = ArcUSDC(microUnits: compute).formattedUSD
                return costSource == .estimated ? "~\(text) est." : text
            }
            return "Unknown"
        }

        public var statusDisplay: String {
            switch status {
            case "settled":
                costSource == .estimated ? "Estimated" : "Reported"
            case "estimated":
                "Estimated"
            case "unresolved", "ambiguous":
                "Unresolved"
            case "reserved":
                "Pending"
            case "released":
                "Released"
            case "failed":
                "Failed"
            default:
                status.capitalized
            }
        }
    }

    public struct ProviderBreakdown: Identifiable, Equatable, Sendable {
        public let id: String
        public let providerName: String
        public let requestCount: Int
        public let reportedCount: Int
        public let estimatedCount: Int
        public let unresolvedCount: Int
        public let diemMicroUSD: UInt64
        public let accountCreditUSDMicroUSD: UInt64
        public let walletStablecoinMicroUSD: UInt64
        public let ethGwei: UInt64
        public let totalComputeMicroUSD: UInt64
        /// Proportional share (`0.0 ... 1.0`) of total compute value across providers.
        public let shareOfCompute: Double

        public var primaryUsageText: String {
            var parts: [String] = []
            if diemMicroUSD > 0 {
                parts.append("\(SpendReceipt.formatDIEM(microUnits: diemMicroUSD)) DIEM")
            }
            if accountCreditUSDMicroUSD > 0 {
                parts.append("\(ArcUSDC(microUnits: accountCreditUSDMicroUSD).formattedUSD) credits")
            }
            if walletStablecoinMicroUSD > 0 {
                parts.append("\(ArcUSDC(microUnits: walletStablecoinMicroUSD).formattedUSD) wallet")
            }
            if ethGwei > 0 {
                parts.append(UnifiedBalanceSummary.formatETH(gwei: ethGwei))
            }
            if parts.isEmpty && totalComputeMicroUSD > 0 {
                parts.append("~\(ArcUSDC(microUnits: totalComputeMicroUSD).formattedUSD) est.")
            }
            if parts.isEmpty && unresolvedCount > 0 {
                return "\(unresolvedCount) unknown"
            }
            return parts.isEmpty ? "No settled charges" : parts.joined(separator: " · ")
        }
    }

    public struct Summary: Equatable, Sendable {
        public let timeframe: Timeframe
        public let providerFilter: ProviderFilter
        public let generatedAt: Date
        public let totalRequests: Int
        public let chatRequestCount: Int
        public let connectedAppRequestCount: Int
        public let reportedCount: Int
        public let estimatedCount: Int
        public let unresolvedCount: Int
        /// Venice recurring DIEM credits consumed (micro-DIEM, `1 DIEM = 1_000_000`).
        public let diemCreditsMicroUSD: UInt64
        /// Non-DIEM account credits consumed (Venice USD/bundled credits + NEAR AI estimated/account credits).
        public let accountCreditsUSDMicroUSD: UInt64
        /// On-chain wallet stablecoin spend (Boundless Tempo USDC.e + Venice Base x402 USDC + Arc USDC).
        public let walletStablecoinMicroUSD: UInt64
        /// Anon Inference zkAPI ETH deposit deductions in gwei.
        public let ethSpentGwei: UInt64
        /// Normalized compute value across all resolved/estimated events for apples-to-apples comparison.
        public let totalComputeMicroUSD: UInt64
        public let totalInputTokens: Int
        public let totalOutputTokens: Int
        public let providerBreakdowns: [ProviderBreakdown]
        public let events: [Event]
    }

    /// Export payload serialized to `0o600` JSON files.
    public struct ExportReport: Codable, Equatable, Sendable {
        public struct Totals: Codable, Equatable, Sendable {
            public let totalRequests: Int
            public let chatRequests: Int
            public let connectedAppRequests: Int
            public let reportedCount: Int
            public let estimatedCount: Int
            public let unresolvedCount: Int
            public let diemCreditsMicroUSD: UInt64
            public let accountCreditsUSDMicroUSD: UInt64
            public let walletStablecoinMicroUSD: UInt64
            public let ethSpentGwei: UInt64
            public let totalComputeMicroUSD: UInt64
            public let totalInputTokens: Int
            public let totalOutputTokens: Int
        }

        public let schemaVersion: Int
        public let exportedAt: Date
        public let privacyPolicy: String
        public let timeframe: Timeframe
        public let providerFilter: ProviderFilter
        public let totals: Totals
        public let events: [Event]
    }

    public static func summarize(
        conversations: [Conversation],
        spendReceipts: [SpendReceipt],
        timeframe: Timeframe = .thirtyDays,
        provider: ProviderFilter = .all,
        now: Date = .now,
        calendar: Calendar = .current
    ) -> Summary {
        let cutoff = timeframe.cutoff(relativeTo: now, calendar: calendar)
        var collected: [Event] = []

        // 1. Native Chat cloud turns with recorded CloudUsageReceipt (strictly metadata only).
        for conversation in conversations where !conversation.isLlama {
            let inferredProviderID = inferProviderID(for: conversation)
            for turn in conversation.turns {
                guard let usage = turn.cloudUsage else { continue }
                let providerID = refineProviderID(inferredProviderID, railLabel: usage.railLabel)
                guard provider.matches(providerID: providerID) else { continue }
                let timestamp = turn.answeredAt ?? conversation.created
                if let cutoff, timestamp < cutoff { continue }
                let statusString: String = switch usage.status {
                case .settled: "settled"
                case .estimated: "estimated"
                case .unresolved: "unresolved"
                }
                collected.append(Event(
                    id: "chat-\(turn.id.uuidString)",
                    timestamp: timestamp,
                    source: .chat,
                    providerID: providerID,
                    providerName: displayName(for: providerID),
                    serviceLabel: conversation.isAgent ? "Built-in Agent" : "Cloak Chat",
                    fundingKind: usage.fundingKind,
                    costSource: usage.costSource,
                    status: statusString,
                    computeValueMicroUSD: usage.computeValueMicroUSD,
                    diemCreditsMicroUSD: usage.diemCreditsMicroUSD,
                    usdCreditsMicroUSD: usage.usdCreditsMicroUSD,
                    ethSpentGwei: usage.ethSpentGwei,
                    railLabel: usage.spendingSummaryMethod,
                    promptTokens: turn.tokens?.input,
                    answerTokens: turn.tokens?.output,
                    note: usage.note))
            }
        }

        // 2. Connected Apps spend receipts from SpendLedger (already structurally privacy-safe).
        for receipt in spendReceipts {
            let providerID = normalizeProviderID(receipt.provider)
            guard provider.matches(providerID: providerID) else { continue }
            if let cutoff, receipt.timestamp < cutoff { continue }
            let fundingKind = receipt.effectiveFundingKind
            let costSource: SpendCostSource = receipt.costSource ?? (receipt.status == .ambiguous ? .unknown : .reported)
            let computeValue: UInt64? = switch receipt.status {
            case .settled:
                receipt.actualChargeMicroUSD
            case .reserved:
                receipt.authorizedMaxMicroUSD
            case .ambiguous, .released, .failed:
                nil
            }
            collected.append(Event(
                id: "door-\(receipt.id.uuidString)",
                timestamp: receipt.timestamp,
                source: .connectedApp,
                providerID: providerID,
                providerName: displayName(for: providerID),
                serviceLabel: receipt.service,
                fundingKind: fundingKind,
                costSource: costSource,
                status: receipt.status.rawValue,
                computeValueMicroUSD: computeValue,
                diemCreditsMicroUSD: receipt.status == .settled ? receipt.diemCreditsMicroUSD : nil,
                usdCreditsMicroUSD: receipt.status == .settled ? receipt.usdCreditsMicroUSD : nil,
                ethSpentGwei: nil,
                railLabel: receipt.railLabel,
                promptTokens: nil,
                answerTokens: nil,
                note: receipt.usageDetailSummary ?? receipt.leavesThisMac))
        }

        collected.sort { lhs, rhs in
            if lhs.timestamp != rhs.timestamp { return lhs.timestamp > rhs.timestamp }
            return lhs.id > rhs.id
        }

        var chatCount = 0
        var doorCount = 0
        var reportedCount = 0
        var estimatedCount = 0
        var unresolvedCount = 0
        var totalDiem: UInt64 = 0
        var totalAccountUSD: UInt64 = 0
        var totalWalletStablecoin: UInt64 = 0
        var totalEthGwei: UInt64 = 0
        var totalCompute: UInt64 = 0
        var totalInTokens = 0
        var totalOutTokens = 0

        struct Acc {
            var requestCount = 0
            var reportedCount = 0
            var estimatedCount = 0
            var unresolvedCount = 0
            var diemMicroUSD: UInt64 = 0
            var accountCreditUSDMicroUSD: UInt64 = 0
            var walletStablecoinMicroUSD: UInt64 = 0
            var ethGwei: UInt64 = 0
            var totalComputeMicroUSD: UInt64 = 0
        }
        var byProvider: [String: Acc] = [:]

        for event in collected {
            // Released / failed pre-authorizations appear in the audit feed for transparency,
            // but never inflate billable request counts or spend totals.
            guard !event.isNonChargeOutcome else { continue }

            if event.source == .chat { chatCount += 1 } else { doorCount += 1 }
            totalInTokens += event.promptTokens ?? 0
            totalOutTokens += event.answerTokens ?? 0

            var acc = byProvider[event.providerID] ?? Acc()
            acc.requestCount += 1

            if event.status == "reserved" {
                byProvider[event.providerID] = acc
                continue
            }

            if event.isUnresolved {
                unresolvedCount += 1
                acc.unresolvedCount += 1
                byProvider[event.providerID] = acc
                continue
            }

            if event.costSource == .estimated || event.status == "estimated" {
                estimatedCount += 1
                acc.estimatedCount += 1
            } else {
                reportedCount += 1
                acc.reportedCount += 1
            }

            let compute = event.computeValueMicroUSD ?? 0
            totalCompute = totalCompute.saturatingAdd(compute)
            acc.totalComputeMicroUSD = acc.totalComputeMicroUSD.saturatingAdd(compute)

            switch event.fundingKind {
            case .accountCredit:
                let diem = event.diemCreditsMicroUSD ?? 0
                let usd = event.usdCreditsMicroUSD ?? 0
                if diem > 0 {
                    totalDiem = totalDiem.saturatingAdd(diem)
                    acc.diemMicroUSD = acc.diemMicroUSD.saturatingAdd(diem)
                }
                if usd > 0 {
                    totalAccountUSD = totalAccountUSD.saturatingAdd(usd)
                    acc.accountCreditUSDMicroUSD = acc.accountCreditUSDMicroUSD.saturatingAdd(usd)
                } else if diem == 0 && compute > 0 {
                    // NEAR AI estimated compute or Venice API-key estimated compute when cost omitted.
                    totalAccountUSD = totalAccountUSD.saturatingAdd(compute)
                    acc.accountCreditUSDMicroUSD = acc.accountCreditUSDMicroUSD.saturatingAdd(compute)
                }
            case .walletPayment:
                if event.providerID == "zkapi" || (event.ethSpentGwei ?? 0) > 0 {
                    let gwei = event.ethSpentGwei ?? 0
                    totalEthGwei = totalEthGwei.saturatingAdd(gwei)
                    acc.ethGwei = acc.ethGwei.saturatingAdd(gwei)
                } else if compute > 0 {
                    totalWalletStablecoin = totalWalletStablecoin.saturatingAdd(compute)
                    acc.walletStablecoinMicroUSD = acc.walletStablecoinMicroUSD.saturatingAdd(compute)
                }
            }

            byProvider[event.providerID] = acc
        }

        let breakdowns: [ProviderBreakdown] = byProvider.map { key, acc in
            let share: Double = totalCompute > 0
                ? Double(acc.totalComputeMicroUSD) / Double(totalCompute)
                : 0
            return ProviderBreakdown(
                id: key,
                providerName: displayName(for: key),
                requestCount: acc.requestCount,
                reportedCount: acc.reportedCount,
                estimatedCount: acc.estimatedCount,
                unresolvedCount: acc.unresolvedCount,
                diemMicroUSD: acc.diemMicroUSD,
                accountCreditUSDMicroUSD: acc.accountCreditUSDMicroUSD,
                walletStablecoinMicroUSD: acc.walletStablecoinMicroUSD,
                ethGwei: acc.ethGwei,
                totalComputeMicroUSD: acc.totalComputeMicroUSD,
                shareOfCompute: share)
        }
        .sorted { lhs, rhs in
            if lhs.totalComputeMicroUSD != rhs.totalComputeMicroUSD {
                return lhs.totalComputeMicroUSD > rhs.totalComputeMicroUSD
            }
            if lhs.requestCount != rhs.requestCount {
                return lhs.requestCount > rhs.requestCount
            }
            return lhs.providerName < rhs.providerName
        }

        return Summary(
            timeframe: timeframe,
            providerFilter: provider,
            generatedAt: now,
            totalRequests: chatCount + doorCount,
            chatRequestCount: chatCount,
            connectedAppRequestCount: doorCount,
            reportedCount: reportedCount,
            estimatedCount: estimatedCount,
            unresolvedCount: unresolvedCount,
            diemCreditsMicroUSD: totalDiem,
            accountCreditsUSDMicroUSD: totalAccountUSD,
            walletStablecoinMicroUSD: totalWalletStablecoin,
            ethSpentGwei: totalEthGwei,
            totalComputeMicroUSD: totalCompute,
            totalInputTokens: totalInTokens,
            totalOutputTokens: totalOutTokens,
            providerBreakdowns: breakdowns,
            events: collected)
    }

    // MARK: - Privacy-Safe Accounting Exports

    /// RFC 4180 CSV export hardened against spreadsheet formula injection.
    /// Structurally omits prompt text, titles, secrets, and local file paths.
    public static func exportCSV(summary: Summary) -> String {
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime]
        var rows: [String] = [
            "timestamp_utc,source,provider,service,funding_kind,cost_source,status,rail,compute_usd,diem_credits,usd_credits,eth_gwei,prompt_tokens,answer_tokens,note"
        ]
        for event in summary.events {
            let fields: [String] = [
                iso.string(from: event.timestamp),
                event.source.rawValue,
                event.providerName,
                event.serviceLabel,
                event.fundingKind.rawValue,
                event.costSource.rawValue,
                event.status,
                event.railLabel,
                event.computeValueMicroUSD.map(Self.decimalString(microUnits:)) ?? "",
                event.diemCreditsMicroUSD.map(Self.decimalString(microUnits:)) ?? "",
                event.usdCreditsMicroUSD.map(Self.decimalString(microUnits:)) ?? "",
                event.ethSpentGwei.map(String.init) ?? "",
                event.promptTokens.map(String.init) ?? "",
                event.answerTokens.map(String.init) ?? "",
                event.note ?? "",
            ]
            rows.append(fields.map(Self.escapeCSVField).joined(separator: ","))
        }
        return rows.joined(separator: "\r\n") + "\r\n"
    }

    /// Pretty-printed, sorted-key ISO-8601 JSON accounting report.
    public static func exportJSON(summary: Summary) throws -> Data {
        let report = ExportReport(
            schemaVersion: 1,
            exportedAt: summary.generatedAt,
            privacyPolicy: "Metadata-only accounting export: prompt text, replies, chat titles, replacement originals, keys, and local paths are omitted.",
            timeframe: summary.timeframe,
            providerFilter: summary.providerFilter,
            totals: ExportReport.Totals(
                totalRequests: summary.totalRequests,
                chatRequests: summary.chatRequestCount,
                connectedAppRequests: summary.connectedAppRequestCount,
                reportedCount: summary.reportedCount,
                estimatedCount: summary.estimatedCount,
                unresolvedCount: summary.unresolvedCount,
                diemCreditsMicroUSD: summary.diemCreditsMicroUSD,
                accountCreditsUSDMicroUSD: summary.accountCreditsUSDMicroUSD,
                walletStablecoinMicroUSD: summary.walletStablecoinMicroUSD,
                ethSpentGwei: summary.ethSpentGwei,
                totalComputeMicroUSD: summary.totalComputeMicroUSD,
                totalInputTokens: summary.totalInputTokens,
                totalOutputTokens: summary.totalOutputTokens),
            events: summary.events)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        encoder.dateEncodingStrategy = .iso8601
        return try encoder.encode(report)
    }

    public static func saveCSVOwnerOnly(summary: Summary, to url: URL) throws {
        let data = Data(exportCSV(summary: summary).utf8)
        try Places.writeOwnerOnlyAtomically(data, to: url)
    }

    public static func saveJSONOwnerOnly(summary: Summary, to url: URL) throws {
        let data = try exportJSON(summary: summary)
        try Places.writeOwnerOnlyAtomically(data, to: url)
    }

    // MARK: - Helpers

    private static func inferProviderID(for conversation: Conversation) -> String {
        if conversation.isNear { return "near" }
        if conversation.isVenice || conversation.tokenProvider == "venice" { return "venice" }
        if conversation.isToken { return "boundless" }
        return "zkapi"
    }

    private static func refineProviderID(_ fallback: String, railLabel: String?) -> String {
        guard let label = railLabel?.lowercased() else { return fallback }
        if label.contains("venice") { return "venice" }
        if label.contains("boundless") || label.contains("tempo") { return "boundless" }
        if label.contains("near") { return "near" }
        if label.contains("zkapi") || label.contains("eth deposit") { return "zkapi" }
        return fallback
    }

    private static func normalizeProviderID(_ raw: String) -> String {
        let lower = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.contains("venice") { return "venice" }
        if lower.contains("boundless") || lower.contains("tempo") { return "boundless" }
        if lower.contains("near") { return "near" }
        if lower.contains("zkapi") || lower.contains("anon") { return "zkapi" }
        return lower
    }

    public static func displayName(for providerID: String) -> String {
        switch providerID {
        case "venice": "Venice"
        case "boundless": "Boundless"
        case "near": "NEAR AI"
        case "zkapi": "Anon Inference"
        default: providerID.capitalized
        }
    }

    private static func decimalString(microUnits: UInt64) -> String {
        let whole = microUnits / 1_000_000
        let frac = microUnits % 1_000_000
        return String(format: "%llu.%06llu", whole, frac)
    }

    private static func escapeCSVField(_ raw: String) -> String {
        var value = raw
            .replacingOccurrences(of: "\r\n", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .replacingOccurrences(of: "\r", with: " ")
        if let first = value.first, ["=", "+", "-", "@", "\t"].contains(first) {
            value = "'" + value
        }
        if value.contains(",") || value.contains("\"") || value.contains("'") {
            let escaped = value.replacingOccurrences(of: "\"", with: "\"\"")
            return "\"\(escaped)\""
        }
        return value
    }
}
