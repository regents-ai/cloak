import CloakChat
import Foundation

public struct AppActivitySummary: Identifiable, Equatable, Sendable {
    public let id: UUID; public let appName: String; public let routeLabel: String; public let isPaused: Bool
    public let totalRequests: Int; public let localRequests: Int; public let cloudRequests: Int
    public let entitiesMasked: Int; public let secretsBlocked: Int; public let contextAllowed: Int
    public let contextDenied: Int; public let activeGrantCount: Int
    public let spentTodayMicroUSD: UInt64; public let spentMonthMicroUSD: UInt64
}

public struct ActivityTimelineEvent: Identifiable, Equatable, Sendable {
    public enum Category: String, CaseIterable, Identifiable, Sendable {
        case contextAPI = "Context API", firewallCloud = "Firewall & Cloud", blocked = "Blocked", spend = "Spend"
        public var id: Self { self }
    }
    public enum StatusTone: Equatable, Sendable { case ready, attention, blocked, neutral }

    public let id: String; public let timestamp: Date; public let category: Category; public let appName: String
    public let badgeLabel: String; public let badgeTone: StatusTone; public let title: String
    public let detail: String; public let requestID: UUID?; public let hasReceipt: Bool
}

public struct ActivityDashboardSummary: Equatable, Sendable {
    public let totalRequests: Int; public let localRequests: Int; public let cloudRequests: Int
    public let answeredRequests: Int; public let blockedRequests: Int; public let totalEntitiesMasked: Int
    public let totalPlaceholdersRestored: Int; public let totalSecretsBlocked: Int
    public let contextAllowedCount: Int; public let contextDeniedCount: Int; public let contextHardBlockedCount: Int
    public let activeGrantCount: Int; public let spendTodayMicroUSD: UInt64; public let spendMonthMicroUSD: UInt64
    public let spendPendingMicroUSD: UInt64; public let ledgerCorruption: CorruptLedgerState?
    public let appSummaries: [AppActivitySummary]; public let timeline: [ActivityTimelineEvent]

    public static func build(
        apps: [AgentApp], requests: [AgentRequest], auditEvents: [PermissionAuditEvent],
        activeGrants: [PermissionGrant], spendSnapshot: SpendSnapshot, defaultRoute: Door.MacRoute = .local
    ) -> ActivityDashboardSummary {
        let names = Dictionary(uniqueKeysWithValues: apps.map { ($0.id, $0.name) })
        var localReq = 0, cloudReq = 0, answered = 0, blocked = 0, maskedTotal = 0, restoredTotal = 0, secretsTotal = 0
        var appReqs: [UUID: (total: Int, local: Int, cloud: Int, masked: Int, secrets: Int)] = [:]
        var timeline: [ActivityTimelineEvent] = []

        for req in requests {
            let isCloud = req.route?.isCloud ?? false
            if isCloud { cloudReq += 1 } else { localReq += 1 }
            if req.stage == .answered { answered += 1 }
            let isBlocked = req.blockedSecret != nil || { if case .stopped = req.stage { return true }; return false }()
            if isBlocked { blocked += 1 }
            let masked = req.shielded ?? 0
            maskedTotal += masked; restoredTotal += req.restoredPlaceholderCount
            if req.blockedSecret != nil { secretsTotal += 1 }

            let sender: String
            if case .app(let id) = req.sender {
                sender = names[id] ?? "Connected App"
                var e = appReqs[id] ?? (0, 0, 0, 0, 0)
                e.total += 1; if isCloud { e.cloud += 1 } else { e.local += 1 }
                e.masked += masked; if req.blockedSecret != nil { e.secrets += 1 }
                appReqs[id] = e
            } else { sender = "Private Agent" }

            if let secret = req.blockedSecret {
                timeline.append(ActivityTimelineEvent(id: "req-\(req.id.uuidString)", timestamp: req.started, category: .blocked, appName: sender, badgeLabel: "Secret blocked", badgeTone: .blocked, title: req.destination ?? req.model ?? "Outbound request", detail: "Blocked \(secret) before leaving this Mac.", requestID: req.id, hasReceipt: req.sentReceipt != nil))
                continue
            }
            if case .stopped(let reason) = req.stage {
                timeline.append(ActivityTimelineEvent(id: "req-\(req.id.uuidString)", timestamp: req.started, category: .blocked, appName: sender, badgeLabel: "Stopped", badgeTone: .blocked, title: req.destination ?? req.model ?? "Request stopped", detail: reason, requestID: req.id, hasReceipt: req.sentReceipt != nil))
                continue
            }
            let (badge, tone): (String, ActivityTimelineEvent.StatusTone) = switch req.stage {
            case .answered: (isCloud ? (req.route?.providerName ?? "Cloud") : "Local", .ready)
            case .rewording, .sending: ("In flight", .attention)
            case .left where req.route == .boundlessX402: ("Disconnected", .neutral)
            case .left(let paid): (paid ? "Disconnected (paid)" : "Cancelled", .neutral)
            case .stopped: ("Stopped", .blocked)
            }
            var parts: [String] = []
            if let m = req.model, !m.isEmpty { parts.append(m) }
            if masked > 0 { parts.append("\(masked) masked") }
            if req.restoredPlaceholderCount > 0 { parts.append("\(req.restoredPlaceholderCount) restored") }
            if req.route == .boundlessX402, let receipt = req.sentReceipt { parts.append(receipt.spending.detail) }
            else if let c = req.chargedMicroUSD, c > 0 { parts.append(ArcUSDC(microUnits: c).formattedUSD) }
            else if !isCloud { parts.append("Free on this Mac") }
            timeline.append(ActivityTimelineEvent(id: "req-\(req.id.uuidString)", timestamp: req.started, category: .firewallCloud, appName: sender, badgeLabel: badge, badgeTone: tone, title: req.destination ?? (isCloud ? "Cloud request" : "Local request"), detail: parts.isEmpty ? "Completed" : parts.joined(separator: " · "), requestID: req.id, hasReceipt: req.sentReceipt != nil))
        }

        var ctxAllowed = 0, ctxDenied = 0, ctxHardBlocked = 0
        var appCtx: [UUID: (allowed: Int, denied: Int)] = [:]
        for ev in auditEvents {
            if ev.verdict.isAllowed {
                ctxAllowed += 1; var e = appCtx[ev.appID] ?? (0, 0); e.allowed += 1; appCtx[ev.appID] = e
            } else if ev.verdict != .revoked {
                if ev.verdict == .deniedForbiddenScope { ctxHardBlocked += 1 }
                ctxDenied += 1; var e = appCtx[ev.appID] ?? (0, 0); e.denied += 1; appCtx[ev.appID] = e
            }
            let isBlk = !ev.verdict.isAllowed && ev.verdict != .revoked
            let tone: ActivityTimelineEvent.StatusTone = ev.verdict.isAllowed ? .ready : (ev.verdict == .revoked ? .attention : .blocked)
            timeline.append(ActivityTimelineEvent(id: "ctx-\(ev.id.uuidString)", timestamp: ev.timestamp, category: isBlk ? .blocked : .contextAPI, appName: ev.appName, badgeLabel: ev.verdict.label, badgeTone: tone, title: "\(ev.scope.title) (\(ev.endpoint))", detail: ev.detail, requestID: nil, hasReceipt: false))
        }

        for r in spendSnapshot.recentReceipts.prefix(40) {
            let amt = ArcUSDC(microUnits: r.actualChargeMicroUSD ?? r.authorizedMaxMicroUSD).formattedUSD
            let tone: ActivityTimelineEvent.StatusTone = switch r.status {
            case .settled: .ready; case .reserved, .ambiguous: .attention; case .failed: .blocked; case .released: .neutral
            }
            timeline.append(ActivityTimelineEvent(id: "spend-\(r.id.uuidString)", timestamp: r.timestamp, category: .spend, appName: r.appID.flatMap { names[$0] } ?? r.service, badgeLabel: "\(r.status.rawValue.capitalized) · \(amt)", badgeTone: tone, title: "\(r.provider) (\(r.asset))", detail: r.leavesThisMac, requestID: nil, hasReceipt: false))
        }

        let grantsByApp = Dictionary(grouping: activeGrants, by: \.appID)
        let summaries = apps.map { app in
            let req = appReqs[app.id] ?? (0, 0, 0, 0, 0); let ctx = appCtx[app.id] ?? (0, 0)
            let sp = spendSnapshot.spendSummary(for: app.id)
            let route = app.policy.localOnly ? Door.MacRoute.local : (app.policy.route ?? defaultRoute)
            return AppActivitySummary(id: app.id, appName: app.name, routeLabel: route.providerName, isPaused: app.policy.isPaused, totalRequests: max(req.total, app.requests), localRequests: req.local, cloudRequests: req.cloud, entitiesMasked: req.masked, secretsBlocked: req.secrets, contextAllowed: ctx.allowed, contextDenied: ctx.denied, activeGrantCount: grantsByApp[app.id]?.count ?? 0, spentTodayMicroUSD: sp.spentTodayMicroUSD, spentMonthMicroUSD: sp.spentThisMonthMicroUSD)
        }.sorted {
            let l = $0.totalRequests + $0.contextAllowed + $0.contextDenied, r = $1.totalRequests + $1.contextAllowed + $1.contextDenied
            return l != r ? l > r : $0.appName.localizedCaseInsensitiveCompare($1.appName) == .orderedAscending
        }
        timeline.sort { $0.timestamp > $1.timestamp }
        return ActivityDashboardSummary(totalRequests: requests.count, localRequests: localReq, cloudRequests: cloudReq, answeredRequests: answered, blockedRequests: blocked, totalEntitiesMasked: maskedTotal, totalPlaceholdersRestored: restoredTotal, totalSecretsBlocked: secretsTotal, contextAllowedCount: ctxAllowed, contextDeniedCount: ctxDenied, contextHardBlockedCount: ctxHardBlocked, activeGrantCount: activeGrants.count, spendTodayMicroUSD: spendSnapshot.spentTodayMicroUSD, spendMonthMicroUSD: spendSnapshot.spentThisMonthMicroUSD, spendPendingMicroUSD: spendSnapshot.reservedMicroUSD, ledgerCorruption: spendSnapshot.corruption, appSummaries: summaries, timeline: timeline)
    }
}
