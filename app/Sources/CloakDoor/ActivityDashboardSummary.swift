import CloakChat
import Foundation

/// Per-Connected-App rollup of model requests, Firewall protections, Context API access,
/// active grants, and local SpendLedger totals.
public struct AppActivitySummary: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let appName: String
    public let routeLabel: String
    public let isPaused: Bool
    public let totalRequests: Int
    public let localRequests: Int
    public let cloudRequests: Int
    public let entitiesMasked: Int
    public let secretsBlocked: Int
    public let contextAllowed: Int
    public let contextDenied: Int
    public let activeGrantCount: Int
    public let spentTodayMicroUSD: UInt64
    public let spentMonthMicroUSD: UInt64
}

/// One unified chronological record in Cloak's Activity timeline across Context API access,
/// outbound Firewall / Cloud traffic, blocked attempts, and settled spend receipts.
public struct ActivityTimelineEvent: Identifiable, Equatable, Sendable {
    public enum Category: String, CaseIterable, Identifiable, Sendable {
        case contextAPI = "Context API"
        case firewallCloud = "Firewall & Cloud"
        case blocked = "Blocked"
        case spend = "Spend"

        public var id: Self { self }
    }

    public enum StatusTone: Equatable, Sendable {
        case ready
        case attention
        case blocked
        case neutral
    }

    public let id: String
    public let timestamp: Date
    public let category: Category
    public let appName: String
    public let badgeLabel: String
    public let badgeTone: StatusTone
    public let title: String
    public let detail: String
    /// Non-nil when this event corresponds to an in-memory `AgentRequest` with an inspectable receipt.
    public let requestID: UUID?
    public let hasReceipt: Bool
}

/// Aggregated view-model snapshot powering Cloak's unified **Activity & AI Usage** dashboard.
/// Combines in-memory `Door.requests`, persistent redacted `PermissionCenter.auditLog`,
/// active grants, and owner-only `SpendLedger` totals without storing raw secrets or prompts.
public struct ActivityDashboardSummary: Equatable, Sendable {
    public let totalRequests: Int
    public let localRequests: Int
    public let cloudRequests: Int
    public let answeredRequests: Int
    public let blockedRequests: Int
    public let totalEntitiesMasked: Int
    public let totalPlaceholdersRestored: Int
    public let totalSecretsBlocked: Int
    public let contextAllowedCount: Int
    public let contextDeniedCount: Int
    public let contextHardBlockedCount: Int
    public let activeGrantCount: Int
    public let spendTodayMicroUSD: UInt64
    public let spendMonthMicroUSD: UInt64
    public let spendPendingMicroUSD: UInt64
    public let ledgerCorruption: CorruptLedgerState?
    public let appSummaries: [AppActivitySummary]
    public let timeline: [ActivityTimelineEvent]

    public static func build(
        apps: [AgentApp],
        requests: [AgentRequest],
        auditEvents: [PermissionAuditEvent],
        activeGrants: [PermissionGrant],
        spendSnapshot: SpendSnapshot,
        defaultRoute: Door.MacRoute = .local
    ) -> ActivityDashboardSummary {
        let appNamesByID: [UUID: String] = Dictionary(uniqueKeysWithValues: apps.map { ($0.id, $0.name) })

        var localRequests = 0
        var cloudRequests = 0
        var answeredRequests = 0
        var blockedRequests = 0
        var totalMasked = 0
        var totalRestored = 0
        var totalSecretsBlocked = 0

        var appReqCounts: [UUID: (total: Int, local: Int, cloud: Int, masked: Int, secrets: Int)] = [:]
        var timeline: [ActivityTimelineEvent] = []

        for req in requests {
            let isCloud = req.route?.isCloud ?? false
            if isCloud { cloudRequests += 1 } else { localRequests += 1 }
            if req.stage == .answered { answeredRequests += 1 }
            let isBlocked: Bool = {
                if req.blockedSecret != nil { return true }
                if case .stopped = req.stage { return true }
                return false
            }()
            if isBlocked { blockedRequests += 1 }
            let masked = req.shielded ?? 0
            totalMasked += masked
            totalRestored += req.restoredPlaceholderCount
            if req.blockedSecret != nil { totalSecretsBlocked += 1 }

            let senderName: String
            if case .app(let appID) = req.sender {
                senderName = appNamesByID[appID] ?? "Connected App"
                var entry = appReqCounts[appID] ?? (0, 0, 0, 0, 0)
                entry.total += 1
                if isCloud { entry.cloud += 1 } else { entry.local += 1 }
                entry.masked += masked
                if req.blockedSecret != nil { entry.secrets += 1 }
                appReqCounts[appID] = entry
            } else {
                senderName = "Private Agent"
            }

            let badgeLabel: String
            let badgeTone: ActivityTimelineEvent.StatusTone
            let category: ActivityTimelineEvent.Category
            if let secret = req.blockedSecret {
                badgeLabel = "Secret blocked"
                badgeTone = .blocked
                category = .blocked
                let detail = "Blocked \(secret) before leaving this Mac."
                timeline.append(ActivityTimelineEvent(
                    id: "req-\(req.id.uuidString)",
                    timestamp: req.started,
                    category: category,
                    appName: senderName,
                    badgeLabel: badgeLabel,
                    badgeTone: badgeTone,
                    title: req.destination ?? req.model ?? "Outbound request",
                    detail: detail,
                    requestID: req.id,
                    hasReceipt: req.sentReceipt != nil
                ))
                continue
            }

            switch req.stage {
            case .answered:
                badgeLabel = isCloud ? (req.route?.providerName ?? "Cloud") : "Local"
                badgeTone = .ready
                category = .firewallCloud
            case .stopped(let reason):
                badgeLabel = "Stopped"
                badgeTone = .blocked
                category = .blocked
                timeline.append(ActivityTimelineEvent(
                    id: "req-\(req.id.uuidString)",
                    timestamp: req.started,
                    category: category,
                    appName: senderName,
                    badgeLabel: badgeLabel,
                    badgeTone: badgeTone,
                    title: req.destination ?? req.model ?? "Request stopped",
                    detail: reason,
                    requestID: req.id,
                    hasReceipt: req.sentReceipt != nil
                ))
                continue
            case .rewording, .sending:
                badgeLabel = "In flight"
                badgeTone = .attention
                category = .firewallCloud
            case .left(let paid):
                badgeLabel = paid ? "Disconnected (paid)" : "Cancelled"
                badgeTone = .neutral
                category = .firewallCloud
            }

            var detailParts: [String] = []
            if let model = req.model, !model.isEmpty { detailParts.append(model) }
            if masked > 0 { detailParts.append("\(masked) masked") }
            if req.restoredPlaceholderCount > 0 { detailParts.append("\(req.restoredPlaceholderCount) restored") }
            if let charged = req.chargedMicroUSD, charged > 0 {
                detailParts.append(ArcUSDC(microUnits: charged).formattedUSD)
            } else if !isCloud {
                detailParts.append("Free on this Mac")
            }
            timeline.append(ActivityTimelineEvent(
                id: "req-\(req.id.uuidString)",
                timestamp: req.started,
                category: category,
                appName: senderName,
                badgeLabel: badgeLabel,
                badgeTone: badgeTone,
                title: req.destination ?? (isCloud ? "Cloud request" : "Local request"),
                detail: detailParts.isEmpty ? "Completed" : detailParts.joined(separator: " · "),
                requestID: req.id,
                hasReceipt: req.sentReceipt != nil
            ))
        }

        var contextAllowed = 0
        var contextDenied = 0
        var contextHardBlocked = 0
        var appContextCounts: [UUID: (allowed: Int, denied: Int)] = [:]

        for event in auditEvents {
            if event.verdict.isAllowed {
                contextAllowed += 1
                var entry = appContextCounts[event.appID] ?? (0, 0)
                entry.allowed += 1
                appContextCounts[event.appID] = entry
            } else if event.verdict == .deniedForbiddenScope {
                contextHardBlocked += 1
                contextDenied += 1
                var entry = appContextCounts[event.appID] ?? (0, 0)
                entry.denied += 1
                appContextCounts[event.appID] = entry
            } else if event.verdict != .revoked {
                contextDenied += 1
                var entry = appContextCounts[event.appID] ?? (0, 0)
                entry.denied += 1
                appContextCounts[event.appID] = entry
            }

            let isBlockedEvent = !event.verdict.isAllowed && event.verdict != .revoked
            let tone: ActivityTimelineEvent.StatusTone = event.verdict.isAllowed
                ? .ready
                : (event.verdict == .revoked ? .attention : .blocked)
            timeline.append(ActivityTimelineEvent(
                id: "ctx-\(event.id.uuidString)",
                timestamp: event.timestamp,
                category: isBlockedEvent ? .blocked : .contextAPI,
                appName: event.appName,
                badgeLabel: event.verdict.label,
                badgeTone: tone,
                title: "\(event.scope.title) (\(event.endpoint))",
                detail: event.detail,
                requestID: nil,
                hasReceipt: false
            ))
        }

        for receipt in spendSnapshot.recentReceipts.prefix(40) {
            let amount = ArcUSDC(microUnits: receipt.actualChargeMicroUSD ?? receipt.authorizedMaxMicroUSD).formattedUSD
            let senderName = receipt.appID.flatMap { appNamesByID[$0] } ?? receipt.service
            let tone: ActivityTimelineEvent.StatusTone = switch receipt.status {
            case .settled: .ready
            case .reserved, .ambiguous: .attention
            case .failed: .blocked
            case .released: .neutral
            }
            timeline.append(ActivityTimelineEvent(
                id: "spend-\(receipt.id.uuidString)",
                timestamp: receipt.timestamp,
                category: .spend,
                appName: senderName,
                badgeLabel: "\(receipt.status.rawValue.capitalized) · \(amount)",
                badgeTone: tone,
                title: "\(receipt.provider) (\(receipt.asset))",
                detail: receipt.leavesThisMac,
                requestID: nil,
                hasReceipt: false
            ))
        }

        let grantsByApp = Dictionary(grouping: activeGrants, by: \.appID)
        let appSummaries: [AppActivitySummary] = apps.map { app in
            let req = appReqCounts[app.id] ?? (0, 0, 0, 0, 0)
            let ctx = appContextCounts[app.id] ?? (0, 0)
            let spend = spendSnapshot.spendSummary(for: app.id)
            let effectiveRoute = app.policy.localOnly ? Door.MacRoute.local : (app.policy.route ?? defaultRoute)
            return AppActivitySummary(
                id: app.id,
                appName: app.name,
                routeLabel: effectiveRoute.providerName,
                isPaused: app.policy.isPaused,
                totalRequests: max(req.total, app.requests),
                localRequests: req.local,
                cloudRequests: req.cloud,
                entitiesMasked: req.masked,
                secretsBlocked: req.secrets,
                contextAllowed: ctx.allowed,
                contextDenied: ctx.denied,
                activeGrantCount: grantsByApp[app.id]?.count ?? 0,
                spentTodayMicroUSD: spend.spentTodayMicroUSD,
                spentMonthMicroUSD: spend.spentThisMonthMicroUSD
            )
        }.sorted { lhs, rhs in
            let lhsScore = lhs.totalRequests + lhs.contextAllowed + lhs.contextDenied
            let rhsScore = rhs.totalRequests + rhs.contextAllowed + rhs.contextDenied
            if lhsScore != rhsScore { return lhsScore > rhsScore }
            return lhs.appName.localizedCaseInsensitiveCompare(rhs.appName) == .orderedAscending
        }

        timeline.sort { $0.timestamp > $1.timestamp }

        return ActivityDashboardSummary(
            totalRequests: requests.count,
            localRequests: localRequests,
            cloudRequests: cloudRequests,
            answeredRequests: answeredRequests,
            blockedRequests: blockedRequests,
            totalEntitiesMasked: totalMasked,
            totalPlaceholdersRestored: totalRestored,
            totalSecretsBlocked: totalSecretsBlocked,
            contextAllowedCount: contextAllowed,
            contextDeniedCount: contextDenied,
            contextHardBlockedCount: contextHardBlocked,
            activeGrantCount: activeGrants.count,
            spendTodayMicroUSD: spendSnapshot.spentTodayMicroUSD,
            spendMonthMicroUSD: spendSnapshot.spentThisMonthMicroUSD,
            spendPendingMicroUSD: spendSnapshot.reservedMicroUSD,
            ledgerCorruption: spendSnapshot.corruption,
            appSummaries: appSummaries,
            timeline: timeline
        )
    }
}
