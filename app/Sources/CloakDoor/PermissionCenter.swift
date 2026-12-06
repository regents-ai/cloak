import CloakChat
import CloakControl
import Foundation
import Observation

/// Fine-grained capabilities enforced at Cloak's execution boundary before any external agent
/// can read personal files, Portable AI Profile slices, local Memory, or project notes.
public enum AgentPermissionScope: String, CaseIterable, Codable, Hashable, Identifiable, Sendable {
    case readLibraryFiles = "read_library_files"
    case readAIProfile = "read_ai_profile"
    case readMemory = "read_memory"
    case readProjects = "read_projects"
    case writeDrafts = "write_drafts"
    case readFinancialInfo = "read_financial_info"
    case externalPublication = "external_publication"

    public var id: Self { self }

    public var title: String {
        switch self {
        case .readLibraryFiles: "Read approved Library files"
        case .readAIProfile: "Retrieve Portable AI Profile"
        case .readMemory: "Retrieve local Memory"
        case .readProjects: "Read project context"
        case .writeDrafts: "Write drafts to approved output"
        case .readFinancialInfo: "Private financial information"
        case .externalPublication: "External publication"
        }
    }

    public var symbol: String {
        switch self {
        case .readLibraryFiles: "folder"
        case .readAIProfile: "person.text.rectangle"
        case .readMemory: "brain"
        case .readProjects: "folder.badge.gearshape"
        case .writeDrafts: "square.and.pencil"
        case .readFinancialInfo: "banknote"
        case .externalPublication: "globe"
        }
    }

    /// Scopes that the Local Context API is permitted to grant upon user approval.
    public static let grantableContextScopes: [AgentPermissionScope] = [
        .readLibraryFiles,
        .readAIProfile,
        .readMemory,
        .readProjects,
        .writeDrafts,
    ]

    /// High-risk scopes always denied at Cloak's Context API boundary.
    public static let hardBlockedScopes: [AgentPermissionScope] = [
        .readFinancialInfo,
        .externalPublication,
    ]

    public var isHardBlocked: Bool {
        Self.hardBlockedScopes.contains(self)
    }
}

/// Lifetime of one user-approved permission grant.
public enum PermissionDuration: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case once
    case oneHour = "one_hour"
    case untilRevoked = "until_revoked"

    public var label: String {
        switch self {
        case .once: "Allow once"
        case .oneHour: "Allow for 1 hour"
        case .untilRevoked: "Allow until revoked"
        }
    }
}

/// One scoped, revocable, optionally time-bounded or single-use grant issued by the user
/// for a specific Connected App.
public struct PermissionGrant: Identifiable, Codable, Equatable, Hashable, Sendable {
    public let id: UUID
    public let appID: UUID
    public let appName: String
    public var scopes: Set<AgentPermissionScope>
    /// Subset of Portable AI Profile categories permitted when `.readAIProfile` is granted.
    public var allowedProfileCategories: Set<AIProfileCategory>
    /// Optional canonical folder allowlist narrowing `.readLibraryFiles`; empty means
    /// intersect with the app's currently approved project/global Library folders.
    public var allowedFolders: [String]
    /// Optional canonical output folder narrowing `.writeDrafts`; nil restricts writes to Private Inbox.
    public var allowedOutputFolder: String?
    /// Optional temporary inference spend cap in micro-USD (`$0.50 = 500_000`) enforced by `Door`.
    public var inferenceBudgetMicroUSD: UInt64?
    /// Cumulative inference spend charged against this grant's temporary budget.
    public var inferenceSpentMicroUSD: UInt64
    public var purpose: String?
    public let duration: PermissionDuration
    public let createdAt: Date
    public let expiresAt: Date?
    public var remainingUses: Int?
    public var revokedAt: Date?

    public init(
        id: UUID = UUID(),
        appID: UUID,
        appName: String,
        scopes: Set<AgentPermissionScope>,
        allowedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        allowedFolders: [String] = [],
        allowedOutputFolder: String? = nil,
        inferenceBudgetMicroUSD: UInt64? = nil,
        inferenceSpentMicroUSD: UInt64 = 0,
        purpose: String? = nil,
        duration: PermissionDuration,
        createdAt: Date = .now,
        expiresAt: Date? = nil,
        remainingUses: Int? = nil,
        revokedAt: Date? = nil
    ) {
        self.id = id
        self.appID = appID
        self.appName = appName
        self.scopes = scopes.filter { !$0.isHardBlocked }
        self.allowedProfileCategories = allowedProfileCategories
        self.allowedFolders = allowedFolders.map(LocalFolderRAGIndex.canonicalPath).filter { !$0.isEmpty }
        let cleanOutput = allowedOutputFolder.map(LocalFolderRAGIndex.canonicalPath)
        self.allowedOutputFolder = (cleanOutput?.isEmpty == false) ? cleanOutput : nil
        self.inferenceBudgetMicroUSD = inferenceBudgetMicroUSD
        self.inferenceSpentMicroUSD = inferenceSpentMicroUSD
        let cleanPurpose = purpose?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.purpose = (cleanPurpose?.isEmpty == false) ? cleanPurpose : nil
        self.duration = duration
        self.createdAt = createdAt
        switch duration {
        case .once:
            self.expiresAt = expiresAt ?? createdAt.addingTimeInterval(300)
            self.remainingUses = remainingUses ?? 1
        case .oneHour:
            self.expiresAt = expiresAt ?? createdAt.addingTimeInterval(3_600)
            self.remainingUses = remainingUses
        case .untilRevoked:
            self.expiresAt = expiresAt
            self.remainingUses = remainingUses
        }
        self.revokedAt = revokedAt
    }

    private enum CodingKeys: String, CodingKey {
        case id, appID, appName, scopes, allowedProfileCategories, allowedFolders, allowedOutputFolder
        case inferenceBudgetMicroUSD, inferenceSpentMicroUSD, purpose, duration, createdAt, expiresAt
        case remainingUses, revokedAt
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(UUID.self, forKey: .id)
        appID = try c.decode(UUID.self, forKey: .appID)
        appName = try c.decode(String.self, forKey: .appName)
        scopes = try c.decode(Set<AgentPermissionScope>.self, forKey: .scopes).filter { !$0.isHardBlocked }
        allowedProfileCategories = try c.decodeIfPresent(Set<AIProfileCategory>.self, forKey: .allowedProfileCategories) ?? Set(AIProfileCategory.allCases)
        allowedFolders = try c.decodeIfPresent([String].self, forKey: .allowedFolders) ?? []
        allowedOutputFolder = try c.decodeIfPresent(String.self, forKey: .allowedOutputFolder)
        inferenceBudgetMicroUSD = try c.decodeIfPresent(UInt64.self, forKey: .inferenceBudgetMicroUSD)
        inferenceSpentMicroUSD = try c.decodeIfPresent(UInt64.self, forKey: .inferenceSpentMicroUSD) ?? 0
        purpose = try c.decodeIfPresent(String.self, forKey: .purpose)
        duration = try c.decode(PermissionDuration.self, forKey: .duration)
        createdAt = try c.decode(Date.self, forKey: .createdAt)
        expiresAt = try c.decodeIfPresent(Date.self, forKey: .expiresAt)
        remainingUses = try c.decodeIfPresent(Int.self, forKey: .remainingUses)
        revokedAt = try c.decodeIfPresent(Date.self, forKey: .revokedAt)
    }

    /// Remaining micro-USD under this grant's temporary inference budget, or `nil` when uncapped.
    public var remainingInferenceBudgetMicroUSD: UInt64? {
        guard let cap = inferenceBudgetMicroUSD else { return nil }
        return cap > inferenceSpentMicroUSD ? (cap - inferenceSpentMicroUSD) : 0
    }

    public func isActive(at now: Date = .now) -> Bool {
        guard revokedAt == nil else { return false }
        if let expiresAt, now >= expiresAt { return false }
        if let remainingUses, remainingUses <= 0 { return false }
        return !scopes.isEmpty
    }

    public func covers(
        scope: AgentPermissionScope,
        requestedCategories: Set<AIProfileCategory>? = nil,
        at now: Date = .now
    ) -> Bool {
        guard !scope.isHardBlocked, isActive(at: now), scopes.contains(scope) else { return false }
        if scope == .readAIProfile {
            if let requestedCategories, !requestedCategories.isEmpty {
                return !allowedProfileCategories.intersection(requestedCategories).isEmpty
            }
            return !allowedProfileCategories.isEmpty
        }
        return true
    }

    public func expirySummary(at now: Date = .now) -> String {
        if revokedAt != nil { return "Revoked" }
        if let remainingUses {
            return remainingUses > 0 ? "1 use left" : "Used"
        }
        if let expiresAt {
            let left = Int(expiresAt.timeIntervalSince(now))
            if left <= 0 { return "Expired" }
            let mins = max(1, (left + 59) / 60)
            return "Expires in \(mins)m"
        }
        return "Until revoked"
    }
}

/// Interactive permission dialog request presented when an authenticated Connected App calls
/// Cloak's Context API without an active matching grant.
public struct PermissionRequestPrompt: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let appID: UUID
    public let appName: String
    public let purpose: String
    public let endpoint: String
    public let requestedScopes: [AgentPermissionScope]
    public let requestedCategories: Set<AIProfileCategory>
    public let folderNames: [String]
    public let outputDestinationLabel: String?
    public let requestedInferenceBudgetMicroUSD: UInt64?
    public let blockedBoundaries: [AgentPermissionScope]
    public let timeoutSeconds: TimeInterval

    public init(
        id: UUID = UUID(),
        appID: UUID,
        appName: String,
        purpose: String,
        endpoint: String,
        requestedScopes: [AgentPermissionScope],
        requestedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        folderNames: [String] = [],
        outputDestinationLabel: String? = nil,
        requestedInferenceBudgetMicroUSD: UInt64? = nil,
        blockedBoundaries: [AgentPermissionScope] = AgentPermissionScope.hardBlockedScopes,
        timeoutSeconds: TimeInterval = 25
    ) {
        self.id = id
        self.appID = appID
        self.appName = appName
        self.purpose = purpose
        self.endpoint = endpoint
        self.requestedScopes = requestedScopes
        self.requestedCategories = requestedCategories
        self.folderNames = folderNames
        self.outputDestinationLabel = outputDestinationLabel
        self.requestedInferenceBudgetMicroUSD = requestedInferenceBudgetMicroUSD
        self.blockedBoundaries = blockedBoundaries
        self.timeoutSeconds = timeoutSeconds
    }
}

/// User decision returned by the interactive Permission Prompt HUD (failing closed to `.deny`).
public enum PermissionDecision: Equatable, Sendable {
    case deny
    case allowOnce(categories: Set<AIProfileCategory>, inferenceBudgetMicroUSD: UInt64? = nil)
    case allowForOneHour(categories: Set<AIProfileCategory>, inferenceBudgetMicroUSD: UInt64? = nil)
    case allowUntilRevoked(categories: Set<AIProfileCategory>, inferenceBudgetMicroUSD: UInt64? = nil)
}

/// Structurally redacted local audit record for Context API access decisions.
/// Never stores raw file passages, memory contents, or query secrets.
public struct PermissionAuditEvent: Identifiable, Codable, Equatable, Sendable {
    public enum Verdict: String, Codable, Equatable, Sendable {
        case allowedByGrant = "allowed_grant"
        case allowedByPrompt = "allowed_prompt"
        case deniedByUser = "denied_user"
        case deniedNoGrant = "denied_no_grant"
        case deniedForbiddenScope = "denied_forbidden"
        case revoked = "revoked"

        public var label: String {
            switch self {
            case .allowedByGrant: "Allowed"
            case .allowedByPrompt: "Approved"
            case .deniedByUser: "Denied"
            case .deniedNoGrant: "Blocked"
            case .deniedForbiddenScope: "Not permitted"
            case .revoked: "Revoked"
            }
        }

        public var isAllowed: Bool {
            self == .allowedByGrant || self == .allowedByPrompt
        }
    }

    public let id: UUID
    public let timestamp: Date
    public let appID: UUID
    public let appName: String
    public let endpoint: String
    public let scope: AgentPermissionScope
    public let purpose: String?
    public let verdict: Verdict
    public let detail: String

    public init(
        id: UUID = UUID(),
        timestamp: Date = .now,
        appID: UUID,
        appName: String,
        endpoint: String,
        scope: AgentPermissionScope,
        purpose: String?,
        verdict: Verdict,
        detail: String
    ) {
        self.id = id
        self.timestamp = timestamp
        self.appID = appID
        self.appName = appName
        self.endpoint = endpoint
        self.scope = scope
        self.purpose = purpose
        self.verdict = verdict
        self.detail = detail
    }
}

/// Outcome of an execution-boundary authorization check inside `PermissionCenter`.
public enum PermissionCheckResult: Equatable, Sendable {
    case allowed(PermissionGrant)
    case denied(code: String, message: String)
}

/// Owner-only execution-boundary Personal Permission Center governing every external agent's
/// access to Cloak's Local Context API (files, Portable AI Profile, Memory, Projects).
@MainActor
@Observable
public final class PermissionCenter {
    public static let defaultFolder: URL = Places.support.appending(path: "permissions", directoryHint: .isDirectory)
    public static let maxAuditEvents = 200

    public private(set) var grants: [PermissionGrant] = []
    public private(set) var auditLog: [PermissionAuditEvent] = []

    /// Optional interactive prompt handler (wired to `PermissionPromptHUDController` in the Mac app).
    /// When `nil`, ungranted requests fail closed with HTTP 403 `permission_denied`.
    @ObservationIgnored public var onRequestPermission: (@MainActor (PermissionRequestPrompt) async -> PermissionDecision)?

    @ObservationIgnored public let folder: URL
    @ObservationIgnored private let now: @Sendable () -> Date

    private var grantsURL: URL { folder.appending(path: "grants.json") }
    private var auditURL: URL { folder.appending(path: "audit.json") }

    public init(
        folder: URL = PermissionCenter.defaultFolder,
        now: @escaping @Sendable () -> Date = { .now }
    ) {
        self.folder = folder
        self.now = now
        loadFromDisk()
    }

    public var activeGrants: [PermissionGrant] {
        let current = now()
        return grants.filter { $0.isActive(at: current) }
    }

    public func activeGrants(for appID: UUID) -> [PermissionGrant] {
        let current = now()
        return grants.filter { $0.appID == appID && $0.isActive(at: current) }
    }

    /// Returns the strictest remaining temporary inference budget (in micro-USD) across all active
    /// budget-capped grants for `appID`, or `nil` when no grant imposes an extra budget cap.
    public func activeInferenceBudgetRemainingMicroUSD(for appID: UUID) -> UInt64? {
        activeGrants(for: appID)
            .compactMap(\.remainingInferenceBudgetMicroUSD)
            .min()
    }

    /// Deducts settled or conservatively committed cloud inference spend against active
    /// budget-capped grants for `appID` and persists updated totals atomically.
    public func recordInferenceSpend(for appID: UUID, microUSD: UInt64) {
        guard microUSD > 0 else { return }
        let current = now()
        var changed = false
        for idx in grants.indices where grants[idx].appID == appID && grants[idx].isActive(at: current) {
            if grants[idx].inferenceBudgetMicroUSD != nil {
                let (sum, overflow) = grants[idx].inferenceSpentMicroUSD.addingReportingOverflow(microUSD)
                grants[idx].inferenceSpentMicroUSD = overflow ? .max : sum
                changed = true
            }
        }
        if changed {
            persistGrants()
        }
    }

    /// Evaluates authorization at the execution boundary before any personal data is read.
    /// Hard-blocked scopes are always refused; active grants are enforced and single-use tokens
    /// are atomically consumed; ungranted requests prompt interactively if configured or fail closed.
    public func authorize(
        appID: UUID,
        appName: String,
        scope: AgentPermissionScope,
        endpoint: String,
        purpose: String?,
        requestedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        folderNames: [String] = [],
        outputDestinationLabel: String? = nil,
        allowedOutputFolder: String? = nil
    ) async -> PermissionCheckResult {
        let current = now()
        let cleanPurpose = Self.sanitizedPurpose(purpose, fallbackScope: scope)

        // 1. Hard-blocked boundaries can never be bypassed through the Context API.
        if scope.isHardBlocked {
            recordAudit(
                appID: appID,
                appName: appName,
                endpoint: endpoint,
                scope: scope,
                purpose: cleanPurpose,
                verdict: .deniedForbiddenScope,
                detail: "\(scope.title) is not permitted via Context API."
            )
            return .denied(
                code: "permission_forbidden",
                message: "\(scope.title) is not permitted for connected agents."
            )
        }

        // 2. Check existing active grant for this app and scope.
        if let index = grants.firstIndex(where: {
            $0.appID == appID && $0.covers(scope: scope, requestedCategories: requestedCategories, at: current)
        }) {
            var matched = grants[index]
            if let uses = matched.remainingUses {
                matched.remainingUses = max(0, uses - 1)
                grants[index] = matched
                persistGrants()
            }
            recordAudit(
                appID: appID,
                appName: appName,
                endpoint: endpoint,
                scope: scope,
                purpose: cleanPurpose,
                verdict: .allowedByGrant,
                detail: "Matched \(matched.duration.label.lowercased()) grant."
            )
            return .allowed(matched)
        }

        // 3. No active grant: present interactive prompt if available, else fail closed.
        guard let handler = onRequestPermission else {
            recordAudit(
                appID: appID,
                appName: appName,
                endpoint: endpoint,
                scope: scope,
                purpose: cleanPurpose,
                verdict: .deniedNoGrant,
                detail: "No active permission grant for \(scope.title)."
            )
            return .denied(
                code: "permission_denied",
                message: "Access to \(scope.title) is not granted for \(appName). Approve it in Cloak → Local AI & Data → Permissions."
            )
        }

        let prompt = PermissionRequestPrompt(
            appID: appID,
            appName: appName,
            purpose: cleanPurpose,
            endpoint: endpoint,
            requestedScopes: [scope],
            requestedCategories: requestedCategories,
            folderNames: folderNames,
            outputDestinationLabel: outputDestinationLabel
        )
        let decision = await handler(prompt)
        let decisionTime = now()

        switch decision {
        case .deny:
            recordAudit(
                appID: appID,
                appName: appName,
                endpoint: endpoint,
                scope: scope,
                purpose: cleanPurpose,
                verdict: .deniedByUser,
                detail: "Denied in permission prompt."
            )
            return .denied(
                code: "permission_denied",
                message: "The user denied \(appName) access to \(scope.title)."
            )

        case .allowOnce(let approvedCategories, let budgetCap):
            let effectiveCategories = scope == .readAIProfile
                ? approvedCategories.intersection(requestedCategories.isEmpty ? Set(AIProfileCategory.allCases) : requestedCategories)
                : Set(AIProfileCategory.allCases)
            if scope == .readAIProfile && effectiveCategories.isEmpty {
                recordAudit(
                    appID: appID, appName: appName, endpoint: endpoint, scope: scope,
                    purpose: cleanPurpose, verdict: .deniedByUser,
                    detail: "No AI Profile categories selected."
                )
                return .denied(code: "permission_denied", message: "No AI Profile categories were approved.")
            }
            // Single-use grant: immediately consumed for this request (`remainingUses = 0`).
            let grant = PermissionGrant(
                appID: appID,
                appName: appName,
                scopes: [scope],
                allowedProfileCategories: effectiveCategories,
                allowedOutputFolder: scope == .writeDrafts ? allowedOutputFolder : nil,
                inferenceBudgetMicroUSD: budgetCap,
                purpose: cleanPurpose,
                duration: .once,
                createdAt: decisionTime,
                remainingUses: 0
            )
            recordAudit(
                appID: appID,
                appName: appName,
                endpoint: endpoint,
                scope: scope,
                purpose: cleanPurpose,
                verdict: .allowedByPrompt,
                detail: "Allowed once by user."
            )
            return .allowed(grant)

        case .allowForOneHour(let approvedCategories, let budgetCap):
            let effectiveCategories = scope == .readAIProfile
                ? approvedCategories
                : Set(AIProfileCategory.allCases)
            if scope == .readAIProfile && effectiveCategories.isEmpty {
                recordAudit(
                    appID: appID, appName: appName, endpoint: endpoint, scope: scope,
                    purpose: cleanPurpose, verdict: .deniedByUser,
                    detail: "No AI Profile categories selected."
                )
                return .denied(code: "permission_denied", message: "No AI Profile categories were approved.")
            }
            let grant = createGrant(
                appID: appID,
                appName: appName,
                scopes: [scope],
                allowedProfileCategories: effectiveCategories,
                allowedOutputFolder: scope == .writeDrafts ? allowedOutputFolder : nil,
                inferenceBudgetMicroUSD: budgetCap,
                purpose: cleanPurpose,
                duration: .oneHour,
                at: decisionTime
            )
            recordAudit(
                appID: appID,
                appName: appName,
                endpoint: endpoint,
                scope: scope,
                purpose: cleanPurpose,
                verdict: .allowedByPrompt,
                detail: "Allowed for 1 hour by user."
            )
            return .allowed(grant)

        case .allowUntilRevoked(let approvedCategories, let budgetCap):
            let effectiveCategories = scope == .readAIProfile
                ? approvedCategories
                : Set(AIProfileCategory.allCases)
            if scope == .readAIProfile && effectiveCategories.isEmpty {
                recordAudit(
                    appID: appID, appName: appName, endpoint: endpoint, scope: scope,
                    purpose: cleanPurpose, verdict: .deniedByUser,
                    detail: "No AI Profile categories selected."
                )
                return .denied(code: "permission_denied", message: "No AI Profile categories were approved.")
            }
            let grant = createGrant(
                appID: appID,
                appName: appName,
                scopes: [scope],
                allowedProfileCategories: effectiveCategories,
                allowedOutputFolder: scope == .writeDrafts ? allowedOutputFolder : nil,
                inferenceBudgetMicroUSD: budgetCap,
                purpose: cleanPurpose,
                duration: .untilRevoked,
                at: decisionTime
            )
            recordAudit(
                appID: appID,
                appName: appName,
                endpoint: endpoint,
                scope: scope,
                purpose: cleanPurpose,
                verdict: .allowedByPrompt,
                detail: "Allowed until revoked by user."
            )
            return .allowed(grant)
        }
    }

    /// Manually grants permissions to a Connected App from the Permission Center UI.
    @discardableResult
    public func grant(
        appID: UUID,
        appName: String,
        scopes: Set<AgentPermissionScope>,
        allowedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        allowedFolders: [String] = [],
        allowedOutputFolder: String? = nil,
        inferenceBudgetMicroUSD: UInt64? = nil,
        purpose: String? = nil,
        duration: PermissionDuration = .oneHour
    ) -> PermissionGrant {
        createGrant(
            appID: appID,
            appName: appName,
            scopes: scopes,
            allowedProfileCategories: allowedProfileCategories,
            allowedFolders: allowedFolders,
            allowedOutputFolder: allowedOutputFolder,
            inferenceBudgetMicroUSD: inferenceBudgetMicroUSD,
            purpose: purpose,
            duration: duration,
            at: now()
        )
    }

    public func revoke(grantID: UUID) {
        guard let idx = grants.firstIndex(where: { $0.id == grantID }) else { return }
        let target = grants[idx]
        grants[idx].revokedAt = now()
        persistGrants()
        if let firstScope = target.scopes.first {
            recordAudit(
                appID: target.appID,
                appName: target.appName,
                endpoint: "permission_center",
                scope: firstScope,
                purpose: target.purpose,
                verdict: .revoked,
                detail: "Grant revoked by user."
            )
        }
    }

    public func revokeAll(for appID: UUID) {
        let current = now()
        var changed = false
        for idx in grants.indices where grants[idx].appID == appID && grants[idx].isActive(at: current) {
            grants[idx].revokedAt = current
            changed = true
        }
        if changed {
            persistGrants()
        }
    }

    public func revokeAll() {
        let current = now()
        var changed = false
        for idx in grants.indices where grants[idx].isActive(at: current) {
            grants[idx].revokedAt = current
            changed = true
        }
        if changed {
            persistGrants()
        }
    }

    public func clearAuditLog() {
        auditLog = []
        persistAudit()
    }

    public func appendOutcomeAudit(
        appID: UUID,
        appName: String,
        endpoint: String,
        scope: AgentPermissionScope,
        purpose: String?,
        detail: String
    ) {
        if let idx = auditLog.firstIndex(where: {
            $0.appID == appID && $0.endpoint == endpoint && $0.scope == scope && $0.verdict.isAllowed
        }), now().timeIntervalSince(auditLog[idx].timestamp) < 5 {
            let existing = auditLog[idx]
            auditLog[idx] = PermissionAuditEvent(
                id: existing.id,
                timestamp: existing.timestamp,
                appID: existing.appID,
                appName: existing.appName,
                endpoint: existing.endpoint,
                scope: existing.scope,
                purpose: existing.purpose,
                verdict: existing.verdict,
                detail: detail
            )
            persistAudit()
        }
    }

    // MARK: - Private Helpers

    private func createGrant(
        appID: UUID,
        appName: String,
        scopes: Set<AgentPermissionScope>,
        allowedProfileCategories: Set<AIProfileCategory>,
        allowedFolders: [String] = [],
        allowedOutputFolder: String? = nil,
        inferenceBudgetMicroUSD: UInt64? = nil,
        purpose: String?,
        duration: PermissionDuration,
        at timestamp: Date
    ) -> PermissionGrant {
        let grant = PermissionGrant(
            appID: appID,
            appName: appName,
            scopes: scopes,
            allowedProfileCategories: allowedProfileCategories,
            allowedFolders: allowedFolders,
            allowedOutputFolder: allowedOutputFolder,
            inferenceBudgetMicroUSD: inferenceBudgetMicroUSD,
            purpose: purpose,
            duration: duration,
            createdAt: timestamp
        )
        guard !grant.scopes.isEmpty else {
            return grant
        }
        grants.insert(grant, at: 0)
        // Prune revoked/expired grants older than 7 days to keep storage lean.
        let cutoff = timestamp.addingTimeInterval(-7 * 86_400)
        grants.removeAll { !$0.isActive(at: timestamp) && $0.createdAt < cutoff }
        persistGrants()
        return grant
    }

    private func recordAudit(
        appID: UUID,
        appName: String,
        endpoint: String,
        scope: AgentPermissionScope,
        purpose: String?,
        verdict: PermissionAuditEvent.Verdict,
        detail: String
    ) {
        let event = PermissionAuditEvent(
            timestamp: now(),
            appID: appID,
            appName: appName,
            endpoint: endpoint,
            scope: scope,
            purpose: purpose,
            verdict: verdict,
            detail: detail
        )
        auditLog.insert(event, at: 0)
        if auditLog.count > Self.maxAuditEvents {
            auditLog.removeLast(auditLog.count - Self.maxAuditEvents)
        }
        persistAudit()
    }

    private static func sanitizedPurpose(_ raw: String?, fallbackScope: AgentPermissionScope) -> String {
        let cleaned = (raw ?? "")
            .replacingOccurrences(of: "\r\n", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.isEmpty {
            return fallbackScope.title
        }
        return cleaned.count > 160 ? String(cleaned.prefix(160)) : cleaned
    }

    private func loadFromDisk() {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        if let data = try? Data(contentsOf: grantsURL),
           let decoded = try? decoder.decode([PermissionGrant].self, from: data)
        {
            grants = decoded
        }
        if let data = try? Data(contentsOf: auditURL),
           let decoded = try? decoder.decode([PermissionAuditEvent].self, from: data)
        {
            auditLog = decoded
        }
    }

    private func ensurePrivateFolder() throws {
        let fm = FileManager.default
        try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
        var excluded = folder
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? excluded.setResourceValues(values)
        let neverIndex = folder.appending(path: ".metadata_never_index")
        if !fm.fileExists(atPath: neverIndex.path) {
            fm.createFile(atPath: neverIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600])
        }
    }

    private func persistGrants() {
        do {
            try ensurePrivateFolder()
            let encoder = JSONEncoder()
            encoder.dateEncodingStrategy = .iso8601
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try encoder.encode(grants)
            try Places.writeOwnerOnlyAtomically(data, to: grantsURL, excludeFromBackup: true)
        } catch {
            // Keep in-memory grants authoritative if disk persistence is temporarily unavailable.
        }
    }

    private func persistAudit() {
        do {
            try ensurePrivateFolder()
            let encoder = JSONEncoder()
            encoder.dateEncodingStrategy = .iso8601
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try encoder.encode(auditLog)
            try Places.writeOwnerOnlyAtomically(data, to: auditURL, excludeFromBackup: true)
        } catch {
            // Keep in-memory audit log authoritative.
        }
    }
}
