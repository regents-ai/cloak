import CloakControl
import CloakFFI
import Foundation

public enum CloudSpendAnalytics {
    public enum Timeframe: String, CaseIterable, Identifiable, Codable, Sendable {
        case today, sevenDays, thirtyDays, allTime
        public var id: Self { self }
        public var title: String { switch self { case .today: "Today"; case .sevenDays: "7 Days"; case .thirtyDays: "30 Days"; case .allTime: "All" } }
        public func cutoff(relativeTo now: Date, calendar: Calendar = .current) -> Date? {
            switch self { case .today: calendar.startOfDay(for: now); case .sevenDays: calendar.date(byAdding: .day, value: -7, to: now); case .thirtyDays: calendar.date(byAdding: .day, value: -30, to: now); case .allTime: nil }
        }
    }

    public enum ProviderFilter: String, CaseIterable, Identifiable, Codable, Sendable {
        case all, boundless, near, pearl, surplus, venice, zkapi
        case primeInference = "prime_inference", engy, deepInfra = "deepinfra", akashMl = "akashml", chutes
        public var id: Self { self }
        public var title: String { self == .all ? "All Providers" : CloudSpendAnalytics.displayName(for: rawValue) }
        public func matches(providerID: String) -> Bool { self == .all || providerID == rawValue }
    }

    public enum Source: String, Codable, Equatable, Sendable {
        case chat = "chat", connectedApp = "connected_app"
        public var label: String { self == .chat ? "Chat" : "External App" }
    }

    public struct Event: Codable, Equatable, Identifiable, Sendable {
        public let id: String, timestamp: Date, source: Source, providerID: String, providerName: String, serviceLabel: String
        public let fundingKind: SpendFundingKind, costSource: SpendCostSource, status: String
        public let computeValueMicroUSD: UInt64?, diemCreditsMicroUSD: UInt64?, usdCreditsMicroUSD: UInt64?, ethSpentGwei: UInt64?
        public let railLabel: String, promptTokens: Int?, answerTokens: Int?, note: String?

        public init(
            id: String, timestamp: Date, source: Source, providerID: String, providerName: String, serviceLabel: String,
            fundingKind: SpendFundingKind, costSource: SpendCostSource, status: String, computeValueMicroUSD: UInt64?,
            diemCreditsMicroUSD: UInt64? = nil, usdCreditsMicroUSD: UInt64? = nil, ethSpentGwei: UInt64? = nil,
            railLabel: String, promptTokens: Int? = nil, answerTokens: Int? = nil, note: String? = nil
        ) {
            self.id = id; self.timestamp = timestamp; self.source = source; self.providerID = providerID; self.providerName = providerName; self.serviceLabel = serviceLabel
            self.fundingKind = fundingKind; self.costSource = costSource; self.status = status; self.computeValueMicroUSD = computeValueMicroUSD
            self.diemCreditsMicroUSD = diemCreditsMicroUSD; self.usdCreditsMicroUSD = usdCreditsMicroUSD; self.ethSpentGwei = ethSpentGwei
            self.railLabel = railLabel; self.promptTokens = promptTokens; self.answerTokens = answerTokens; self.note = note
        }

        public var isUnresolved: Bool { status == "unresolved" || status == "ambiguous" || costSource == .unknown }
        public var isNonChargeOutcome: Bool { status == "released" || status == "failed" }

        public var formattedAmount: String {
            if status == "released" { return "Released" }; if status == "failed" { return "Failed" }
            if status == "reserved" { return computeValueMicroUSD.map { "Hold \(ArcUSDC(microUnits: $0).formattedUSD)" } ?? "Pending" }
            if isUnresolved { return "Unknown" }
            if providerID == "boundless", railLabel.contains("Base"), let micro = computeValueMicroUSD {
                return ArcUSDC(microUnits: micro).plainUSDString + " USDC"
            }
            if let ethSpentGwei, ethSpentGwei > 0 { return UnifiedBalanceSummary.formatETH(gwei: ethSpentGwei) }
            let parts = [diemCreditsMicroUSD.flatMap { $0 > 0 ? "\(SpendReceipt.formatDIEM(microUnits: $0)) DIEM" : nil },
                         usdCreditsMicroUSD.flatMap { $0 > 0 ? ArcUSDC(microUnits: $0).formattedUSD : nil }].compactMap { $0 }
            if !parts.isEmpty { return parts.joined(separator: " + ") }
            if let compute = computeValueMicroUSD { let t = ArcUSDC(microUnits: compute).formattedUSD; return costSource == .estimated ? "~\(t) est." : t }
            return "Unknown"
        }

        public var statusDisplay: String {
            switch status {
            case "settled": costSource == .estimated ? "Estimated" : "Reported"; case "estimated": "Estimated"
            case "unresolved", "ambiguous": "Unresolved"; case "reserved": "Pending"; case "released": "Released"; case "failed": "Failed"
            default: status.capitalized
            }
        }
    }

    public struct ProviderBreakdown: Identifiable, Equatable, Sendable {
        public let id: String, providerName: String, requestCount: Int, reportedCount: Int, estimatedCount: Int, unresolvedCount: Int
        public let diemMicroUSD: UInt64, accountCreditUSDMicroUSD: UInt64, walletStablecoinMicroUSD: UInt64, ethGwei: UInt64, totalComputeMicroUSD: UInt64, shareOfCompute: Double

        public var primaryUsageText: String {
            var parts = [
                diemMicroUSD > 0 ? "\(SpendReceipt.formatDIEM(microUnits: diemMicroUSD)) DIEM" : nil,
                accountCreditUSDMicroUSD > 0 ? "\(ArcUSDC(microUnits: accountCreditUSDMicroUSD).formattedUSD) credits" : nil,
                walletStablecoinMicroUSD > 0 ? "\(ArcUSDC(microUnits: walletStablecoinMicroUSD).formattedUSD) wallet" : nil,
                ethGwei > 0 ? UnifiedBalanceSummary.formatETH(gwei: ethGwei) : nil,
            ].compactMap { $0 }
            if parts.isEmpty && totalComputeMicroUSD > 0 { parts.append("~\(ArcUSDC(microUnits: totalComputeMicroUSD).formattedUSD) est.") }
            if parts.isEmpty && unresolvedCount > 0 { return "\(unresolvedCount) unknown" }
            return parts.isEmpty ? "No settled charges" : parts.joined(separator: " · ")
        }
    }

    public struct Summary: Equatable, Sendable {
        public let timeframe: Timeframe, providerFilter: ProviderFilter, generatedAt: Date
        public let totalRequests: Int, chatRequestCount: Int, connectedAppRequestCount: Int, reportedCount: Int, estimatedCount: Int, unresolvedCount: Int
        public let diemCreditsMicroUSD: UInt64, accountCreditsUSDMicroUSD: UInt64, walletStablecoinMicroUSD: UInt64, ethSpentGwei: UInt64, totalComputeMicroUSD: UInt64
        public let totalInputTokens: Int, totalOutputTokens: Int, providerBreakdowns: [ProviderBreakdown], events: [Event]
    }

    public struct ExportReport: Codable, Equatable, Sendable {
        public struct Totals: Codable, Equatable, Sendable {
            public let totalRequests, chatRequests, connectedAppRequests, reportedCount, estimatedCount, unresolvedCount: Int
            public let diemCreditsMicroUSD, accountCreditsUSDMicroUSD, walletStablecoinMicroUSD, ethSpentGwei, totalComputeMicroUSD: UInt64
            public let totalInputTokens, totalOutputTokens: Int
        }
        public let schemaVersion: Int, exportedAt: Date, privacyPolicy: String, timeframe: Timeframe, providerFilter: ProviderFilter, totals: Totals, events: [Event]
    }

    public static func summarize(
        conversations: [Conversation], spendReceipts: [SpendReceipt], timeframe: Timeframe = .thirtyDays,
        provider: ProviderFilter = .all, now: Date = .now, calendar: Calendar = .current,
        boundlessPayments: [UUID: Event] = [:]
    ) -> Summary {
        let cutoff = timeframe.cutoff(relativeTo: now, calendar: calendar); var collected: [Event] = []
        for event in boundlessPayments.values where provider.matches(providerID: event.providerID)
            && (cutoff.map { event.timestamp >= $0 } ?? true) {
            collected.append(event)
        }
        for conv in conversations where !conv.isLlama {
            let inferred = conv.isNear ? "near" : (conv.isSurplus ? "surplus" : (conv.isVenice ? "venice" : (conv.isToken ? matchProvider(conv.tokenProvider, fallback: "boundless", matchAnon: false) : "zkapi")))
            for turn in conv.turns {
                // Base uses its durable payment record or the ledger, never both
                // a chat cost and a second charge. Sepolia is test currency.
                guard turn.boundlessNetwork == nil, let u = turn.cloudUsage else { continue }
                let pid = matchProvider(u.railLabel, fallback: inferred, matchAnon: false), ts = turn.answeredAt ?? conv.created
                guard provider.matches(providerID: pid), cutoff.map({ ts >= $0 }) ?? true else { continue }
                let statusStr = switch u.status { case .settled: "settled"; case .estimated: "estimated"; case .unresolved: "unresolved" }
                collected.append(Event(id: "chat-\(turn.id.uuidString)", timestamp: ts, source: .chat, providerID: pid, providerName: displayName(for: pid),
                                       serviceLabel: conv.isAgent ? "Built-in Agent" : "Cloak Chat", fundingKind: u.fundingKind, costSource: u.costSource, status: statusStr,
                                       computeValueMicroUSD: u.computeValueMicroUSD, diemCreditsMicroUSD: u.diemCreditsMicroUSD, usdCreditsMicroUSD: u.usdCreditsMicroUSD,
                                       ethSpentGwei: u.ethSpentGwei, railLabel: u.spendingSummaryMethod, promptTokens: turn.tokens?.input, answerTokens: turn.tokens?.output, note: u.note))
            }
        }
        for r in spendReceipts where boundlessPayments[r.id] == nil {
            let nativeBase = r.provider == "boundless_x402" && r.appID == nil
            let clean = r.provider.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), pid = matchProvider(clean, fallback: clean, matchAnon: true)
            guard provider.matches(providerID: pid), cutoff.map({ r.timestamp >= $0 }) ?? true else { continue }
            let compute: UInt64? = switch r.status { case .settled: r.actualChargeMicroUSD; case .reserved: r.authorizedMaxMicroUSD; case .ambiguous, .released, .failed: nil }
            collected.append(
                Event(
                    id: "door-\(r.id.uuidString)", timestamp: r.timestamp, source: nativeBase ? .chat : .connectedApp,
                    providerID: pid, providerName: displayName(for: pid),
                                   serviceLabel: r.service, fundingKind: r.effectiveFundingKind, costSource: r.costSource ?? (r.status == .ambiguous ? .unknown : .reported),
                                   status: r.status.rawValue, computeValueMicroUSD: compute, diemCreditsMicroUSD: r.status == .settled ? r.diemCreditsMicroUSD : nil,
                                   usdCreditsMicroUSD: r.status == .settled ? r.usdCreditsMicroUSD : nil, ethSpentGwei: nil, railLabel: r.railLabel,
                                   promptTokens: nil, answerTokens: nil, note: r.usageDetailSummary ?? r.leavesThisMac))
        }
        collected.sort { $0.timestamp != $1.timestamp ? $0.timestamp > $1.timestamp : $0.id > $1.id }

        struct Acc {
            var req = 0, rep = 0, est = 0, unres = 0
            var diem: UInt64 = 0, credit: UInt64 = 0, wallet: UInt64 = 0, eth: UInt64 = 0, compute: UInt64 = 0
            mutating func add(_ e: Event) {
                req += 1; if e.status == "reserved" { return }
                if e.isUnresolved { unres += 1; return }
                if e.costSource == .estimated || e.status == "estimated" { est += 1 } else { rep += 1 }
                let c = e.computeValueMicroUSD ?? 0; compute = compute.saturatingAdd(c)
                switch e.fundingKind {
                case .accountCredit:
                    let d = e.diemCreditsMicroUSD ?? 0, u = e.usdCreditsMicroUSD ?? 0
                    if d > 0 { diem = diem.saturatingAdd(d) }
                    let delta = u > 0 ? u : (d == 0 ? c : 0); if delta > 0 { credit = credit.saturatingAdd(delta) }
                case .walletPayment:
                    if e.providerID == "zkapi" || (e.ethSpentGwei ?? 0) > 0 { eth = eth.saturatingAdd(e.ethSpentGwei ?? 0) }
                    else if c > 0 { wallet = wallet.saturatingAdd(c) }
                }
            }
        }
        var chatCount = 0, doorCount = 0, inTok = 0, outTok = 0, total = Acc(), byProvider: [String: Acc] = [:]
        for e in collected where !e.isNonChargeOutcome {
            if e.source == .chat { chatCount += 1 } else { doorCount += 1 }
            inTok += e.promptTokens ?? 0; outTok += e.answerTokens ?? 0
            total.add(e); byProvider[e.providerID, default: Acc()].add(e)
        }
        let totalCompute = total.compute
        let breakdowns: [ProviderBreakdown] = byProvider.map { (k: String, a: Acc) -> ProviderBreakdown in
            let share: Double = totalCompute > 0 ? Double(a.compute) / Double(totalCompute) : 0
            return ProviderBreakdown(
                id: k, providerName: displayName(for: k), requestCount: a.req, reportedCount: a.rep, estimatedCount: a.est, unresolvedCount: a.unres,
                diemMicroUSD: a.diem, accountCreditUSDMicroUSD: a.credit, walletStablecoinMicroUSD: a.wallet, ethGwei: a.eth, totalComputeMicroUSD: a.compute,
                shareOfCompute: share
            )
        }.sorted { lhs, rhs in
            if lhs.totalComputeMicroUSD != rhs.totalComputeMicroUSD { return lhs.totalComputeMicroUSD > rhs.totalComputeMicroUSD }
            if lhs.requestCount != rhs.requestCount { return lhs.requestCount > rhs.requestCount }
            return lhs.providerName < rhs.providerName
        }

        return Summary(timeframe: timeframe, providerFilter: provider, generatedAt: now, totalRequests: chatCount + doorCount, chatRequestCount: chatCount,
                       connectedAppRequestCount: doorCount, reportedCount: total.rep, estimatedCount: total.est, unresolvedCount: total.unres,
                       diemCreditsMicroUSD: total.diem, accountCreditsUSDMicroUSD: total.credit, walletStablecoinMicroUSD: total.wallet, ethSpentGwei: total.eth,
                       totalComputeMicroUSD: total.compute, totalInputTokens: inTok, totalOutputTokens: outTok, providerBreakdowns: breakdowns, events: collected)
    }

    public static func exportCSV(summary: Summary) -> String {
        let iso = ISO8601DateFormatter(); iso.formatOptions = [.withInternetDateTime]
        var rows = ["timestamp_utc,source,provider,service,funding_kind,cost_source,status,rail,compute_usd,diem_credits,usd_credits,eth_gwei,prompt_tokens,answer_tokens,note"]
        for e in summary.events {
            let computeStr = e.computeValueMicroUSD.map(decimalString) ?? ""
            let diemStr = e.diemCreditsMicroUSD.map(decimalString) ?? ""
            let usdStr = e.usdCreditsMicroUSD.map(decimalString) ?? ""
            let ethStr = e.ethSpentGwei.map(String.init) ?? ""
            let promptStr = e.promptTokens.map(String.init) ?? ""
            let answerStr = e.answerTokens.map(String.init) ?? ""
            let fields: [String] = [
                iso.string(from: e.timestamp), e.source.rawValue, e.providerName, e.serviceLabel,
                e.fundingKind.rawValue, e.costSource.rawValue, e.status, e.railLabel,
                computeStr, diemStr, usdStr, ethStr, promptStr, answerStr, e.note ?? "",
            ]
            rows.append(fields.map(escapeCSVField).joined(separator: ","))
        }
        return rows.joined(separator: "\r\n") + "\r\n"
    }

    public static func exportJSON(summary: Summary) throws -> Data {
        let report = ExportReport(
            schemaVersion: 1, exportedAt: summary.generatedAt,
            privacyPolicy: "Metadata-only accounting export: prompt text, replies, chat titles, replacement originals, keys, and local paths are omitted.",
            timeframe: summary.timeframe, providerFilter: summary.providerFilter,
            totals: .init(totalRequests: summary.totalRequests, chatRequests: summary.chatRequestCount, connectedAppRequests: summary.connectedAppRequestCount,
                          reportedCount: summary.reportedCount, estimatedCount: summary.estimatedCount, unresolvedCount: summary.unresolvedCount,
                          diemCreditsMicroUSD: summary.diemCreditsMicroUSD, accountCreditsUSDMicroUSD: summary.accountCreditsUSDMicroUSD,
                          walletStablecoinMicroUSD: summary.walletStablecoinMicroUSD, ethSpentGwei: summary.ethSpentGwei,
                          totalComputeMicroUSD: summary.totalComputeMicroUSD, totalInputTokens: summary.totalInputTokens, totalOutputTokens: summary.totalOutputTokens),
            events: summary.events)
        let enc = JSONEncoder(); enc.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]; enc.dateEncodingStrategy = .iso8601
        return try enc.encode(report)
    }

    public static func saveCSVOwnerOnly(summary: Summary, to url: URL) throws { try Places.writeOwnerOnlyAtomically(Data(exportCSV(summary: summary).utf8), to: url) }
    public static func saveJSONOwnerOnly(summary: Summary, to url: URL) throws { try Places.writeOwnerOnlyAtomically(try exportJSON(summary: summary), to: url) }

    private static let providerMeta: [(id: String, name: String, keys: [String])] = [
        ("surplus", "Surplus", ["surplus"]),
        ("venice", "Venice", ["venice"]),
        ("boundless", "Boundless", ["boundless", "tempo"]),
        ("orbio_gateway", "Orbio Gateway", ["orbio_gateway", "orbiogateway", "orbio gateway"]),
        ("orbio_incognito", "Orbio Incognito", ["orbio_incognito", "orbioincognito", "orbio incognito", "orbio"]),
        ("opengradient_verified", "OpenGradient Verified", ["opengradient_verified", "opengradientverified", "opengradient verified", "opg"]),
        ("opengradient_private", "OpenGradient Private", ["opengradient_private", "opengradientprivate", "opengradient private", "opengradient"]),
        ("phala", "Phala", ["phala"]),
        ("blackthorn", "Blackthorn", ["blackthorn", "arcium"]),
        ("near", "NEAR AI", ["near"]),
        ("prime_inference", "Prime", ["prime_inference", "primeinference", "prime inference", "prime"]),
        ("openrouter", "OpenRouter", ["openrouter"]),
        ("engy", "Engy", ["engy"]),
        ("deepinfra", "DeepInfra", ["deepinfra"]),
        ("akashml", "AkashML", ["akashml"]),
        ("malibu", "Malibu", ["malibu"]),
        ("gray", "MegaETH Gray.ai", ["gray", "gray.ai", "gray_ai", "megaeth gray", "gcredit"]),
        ("chutes", "Chutes", ["chutes"]),
        ("pearl", "Pearl", ["pearl"]),
    ]

    public static func matchProvider(_ raw: String?, fallback: String, matchAnon: Bool = false) -> String {
        guard let l = raw?.lowercased() else { return fallback }
        if let hit = providerMeta.first(where: { $0.keys.contains(where: l.contains) }) { return hit.id }
        if l.contains("zkapi") || (matchAnon ? l.contains("anon") : l.contains("eth deposit")) { return "zkapi" }
        return fallback
    }

    public static func displayName(for providerID: String) -> String {
        providerMeta.first { $0.id == providerID || $0.keys.contains(providerID) }?.name
            ?? (providerID == "zkapi" ? "Anon Inference" : providerID.capitalized)
    }
    private static func decimalString(_ microUnits: UInt64) -> String { String(format: "%llu.%06llu", microUnits / 1_000_000, microUnits % 1_000_000) }
    private static func escapeCSVField(_ raw: String) -> String {
        struct Req: Encodable { let raw: String }; struct Res: Decodable { let safe: String }
        if let safe = (try? CloakFFI.invoke("cloud_usage.csv_formula_safe", params: Req(raw: raw)) as Res)?.safe { return safe }
        return escapeCSVFieldFallback(raw)
    }
    package static func escapeCSVFieldFallback(_ raw: String) -> String {
        let trimmedLead = raw.drop(while: { $0 == " " || $0 == "\t" })
        let startsFormula = raw.first.map({ "=+-\t\r@".contains($0) }) == true || trimmedLead.first.map({ "=+-@".contains($0) }) == true
        let safe = startsFormula ? "'" + raw : raw
        guard safe.contains(where: { $0 == "," || $0 == "\"" || $0 == "\n" || $0 == "\r" }) || startsFormula else { return safe }
        return "\"" + safe.replacingOccurrences(of: "\"", with: "\"\"") + "\""
    }
}
