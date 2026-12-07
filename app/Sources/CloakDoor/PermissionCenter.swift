import CloakChat
import CloakControl
import Foundation
import Observation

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

    public static let grantableContextScopes: [AgentPermissionScope] = [.readLibraryFiles, .readAIProfile, .readMemory, .readProjects, .writeDrafts]
    public static let hardBlockedScopes: [AgentPermissionScope] = [.readFinancialInfo, .externalPublication]
    public var isHardBlocked: Bool { Self.hardBlockedScopes.contains(self) }
}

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

public struct PermissionGrant: Identifiable, Codable, Equatable, Hashable, Sendable {
    public let id: UUID
    public let appID: UUID
    public let appName: String
    public var scopes: Set<AgentPermissionScope>
    public var allowedProfileCategories: Set<AIProfileCategory>
    public var allowedFolders: [String]
    public var allowedOutputFolder: String?
    public var inferenceBudgetMicroUSD: UInt64?
    public var inferenceSpentMicroUSD: UInt64
    public var purpose: String?
    public let duration: PermissionDuration
    public let createdAt: Date
    public let expiresAt: Date?
    public var remainingUses: Int?
    public var revokedAt: Date?

    public init(
        id: UUID = UUID(), appID: UUID, appName: String, scopes: Set<AgentPermissionScope>,
        allowedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        allowedFolders: [String] = [], allowedOutputFolder: String? = nil,
        inferenceBudgetMicroUSD: UInt64? = nil, inferenceSpentMicroUSD: UInt64 = 0,
        purpose: String? = nil, duration: PermissionDuration, createdAt: Date = .now,
        expiresAt: Date? = nil, remainingUses: Int? = nil, revokedAt: Date? = nil
    ) {
        self.id = id; self.appID = appID; self.appName = appName
        self.scopes = scopes.filter { !$0.isHardBlocked }
        self.allowedProfileCategories = allowedProfileCategories
        self.allowedFolders = allowedFolders.map(LocalFolderRAGIndex.canonicalPath).filter { !$0.isEmpty }
        let out = allowedOutputFolder.map(LocalFolderRAGIndex.canonicalPath)
        self.allowedOutputFolder = (out?.isEmpty == false) ? out : nil
        self.inferenceBudgetMicroUSD = inferenceBudgetMicroUSD
        self.inferenceSpentMicroUSD = inferenceSpentMicroUSD
        let p = purpose?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.purpose = (p?.isEmpty == false) ? p : nil
        self.duration = duration; self.createdAt = createdAt; self.revokedAt = revokedAt
        switch duration {
        case .once: self.expiresAt = expiresAt ?? createdAt.addingTimeInterval(300); self.remainingUses = remainingUses ?? 1
        case .oneHour: self.expiresAt = expiresAt ?? createdAt.addingTimeInterval(3_600); self.remainingUses = remainingUses
        case .untilRevoked: self.expiresAt = expiresAt; self.remainingUses = remainingUses
        }
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(UUID.self, forKey: .id); appID = try c.decode(UUID.self, forKey: .appID); appName = try c.decode(String.self, forKey: .appName)
        scopes = try c.decode(Set<AgentPermissionScope>.self, forKey: .scopes).filter { !$0.isHardBlocked }
        allowedProfileCategories = try c.decodeIfPresent(Set<AIProfileCategory>.self, forKey: .allowedProfileCategories) ?? Set(AIProfileCategory.allCases)
        allowedFolders = try c.decodeIfPresent([String].self, forKey: .allowedFolders) ?? []
        allowedOutputFolder = try c.decodeIfPresent(String.self, forKey: .allowedOutputFolder)
        inferenceBudgetMicroUSD = try c.decodeIfPresent(UInt64.self, forKey: .inferenceBudgetMicroUSD)
        inferenceSpentMicroUSD = try c.decodeIfPresent(UInt64.self, forKey: .inferenceSpentMicroUSD) ?? 0
        purpose = try c.decodeIfPresent(String.self, forKey: .purpose); duration = try c.decode(PermissionDuration.self, forKey: .duration)
        createdAt = try c.decode(Date.self, forKey: .createdAt); expiresAt = try c.decodeIfPresent(Date.self, forKey: .expiresAt)
        remainingUses = try c.decodeIfPresent(Int.self, forKey: .remainingUses); revokedAt = try c.decodeIfPresent(Date.self, forKey: .revokedAt)
    }

    public var remainingInferenceBudgetMicroUSD: UInt64? {
        inferenceBudgetMicroUSD.map { $0 > inferenceSpentMicroUSD ? ($0 - inferenceSpentMicroUSD) : 0 }
    }

    public func isActive(at now: Date = .now) -> Bool {
        revokedAt == nil && (expiresAt == nil || now < expiresAt!) && (remainingUses == nil || remainingUses! > 0) && !scopes.isEmpty
    }

    public func covers(scope: AgentPermissionScope, requestedCategories: Set<AIProfileCategory>? = nil, at now: Date = .now) -> Bool {
        guard !scope.isHardBlocked, isActive(at: now), scopes.contains(scope) else { return false }
        guard scope == .readAIProfile else { return true }
        if let req = requestedCategories, !req.isEmpty { return !allowedProfileCategories.intersection(req).isEmpty }
        return !allowedProfileCategories.isEmpty
    }

    public func expirySummary(at now: Date = .now) -> String {
        if revokedAt != nil { return "Revoked" }
        if let uses = remainingUses { return uses > 0 ? "1 use left" : "Used" }
        if let expiresAt {
            let left = Int(expiresAt.timeIntervalSince(now))
            return left <= 0 ? "Expired" : "Expires in \(max(1, (left + 59) / 60))m"
        }
        return "Until revoked"
    }
}

public struct PermissionRequestPrompt: Identifiable, Equatable, Sendable {
    public let id: UUID; public let appID: UUID; public let appName: String; public let purpose: String
    public let endpoint: String; public let requestedScopes: [AgentPermissionScope]
    public let requestedCategories: Set<AIProfileCategory>; public let folderNames: [String]
    public let outputDestinationLabel: String?; public let requestedInferenceBudgetMicroUSD: UInt64?
    public let blockedBoundaries: [AgentPermissionScope]; public let timeoutSeconds: TimeInterval

    public init(
        id: UUID = UUID(), appID: UUID, appName: String, purpose: String, endpoint: String,
        requestedScopes: [AgentPermissionScope], requestedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        folderNames: [String] = [], outputDestinationLabel: String? = nil, requestedInferenceBudgetMicroUSD: UInt64? = nil,
        blockedBoundaries: [AgentPermissionScope] = AgentPermissionScope.hardBlockedScopes, timeoutSeconds: TimeInterval = 25
    ) {
        self.id = id; self.appID = appID; self.appName = appName; self.purpose = purpose; self.endpoint = endpoint
        self.requestedScopes = requestedScopes; self.requestedCategories = requestedCategories; self.folderNames = folderNames
        self.outputDestinationLabel = outputDestinationLabel; self.requestedInferenceBudgetMicroUSD = requestedInferenceBudgetMicroUSD
        self.blockedBoundaries = blockedBoundaries; self.timeoutSeconds = timeoutSeconds
    }
}

public enum PermissionDecision: Equatable, Sendable {
    case deny
    case allowOnce(categories: Set<AIProfileCategory>, inferenceBudgetMicroUSD: UInt64? = nil)
    case allowForOneHour(categories: Set<AIProfileCategory>, inferenceBudgetMicroUSD: UInt64? = nil)
    case allowUntilRevoked(categories: Set<AIProfileCategory>, inferenceBudgetMicroUSD: UInt64? = nil)
}

public struct PermissionAuditEvent: Identifiable, Codable, Equatable, Sendable {
    public enum Verdict: String, Codable, Equatable, Sendable {
        case allowedByGrant = "allowed_grant", allowedByPrompt = "allowed_prompt", deniedByUser = "denied_user"
        case deniedNoGrant = "denied_no_grant", deniedForbiddenScope = "denied_forbidden", revoked = "revoked"
        public var label: String {
            switch self {
            case .allowedByGrant: "Allowed"; case .allowedByPrompt: "Approved"; case .deniedByUser: "Denied"
            case .deniedNoGrant: "Blocked"; case .deniedForbiddenScope: "Not permitted"; case .revoked: "Revoked"
            }
        }
        public var isAllowed: Bool { self == .allowedByGrant || self == .allowedByPrompt }
    }

    public let id: UUID; public let timestamp: Date; public let appID: UUID; public let appName: String
    public let endpoint: String; public let scope: AgentPermissionScope; public let purpose: String?
    public let verdict: Verdict; public let detail: String

    public init(
        id: UUID = UUID(), timestamp: Date = .now, appID: UUID, appName: String,
        endpoint: String, scope: AgentPermissionScope, purpose: String?, verdict: Verdict, detail: String
    ) {
        self.id = id; self.timestamp = timestamp; self.appID = appID; self.appName = appName
        self.endpoint = endpoint; self.scope = scope; self.purpose = purpose; self.verdict = verdict; self.detail = detail
    }
}

public enum PermissionCheckResult: Equatable, Sendable {
    case allowed(PermissionGrant)
    case denied(code: String, message: String)
}

@MainActor
@Observable
public final class PermissionCenter {
    public static let defaultFolder: URL = Places.support.appending(path: "permissions", directoryHint: .isDirectory)
    public static let maxAuditEvents = 200

    public private(set) var grants: [PermissionGrant] = []
    public private(set) var auditLog: [PermissionAuditEvent] = []
    @ObservationIgnored public var onRequestPermission: (@MainActor (PermissionRequestPrompt) async -> PermissionDecision)?
    @ObservationIgnored public let folder: URL
    @ObservationIgnored private let now: @Sendable () -> Date
    private var grantsURL: URL { folder.appending(path: "grants.json") }
    private var auditURL: URL { folder.appending(path: "audit.json") }

    public init(folder: URL = PermissionCenter.defaultFolder, now: @escaping @Sendable () -> Date = { .now }) {
        self.folder = folder; self.now = now
        let dec = JSONDecoder(); dec.dateDecodingStrategy = .iso8601
        if let d = try? Data(contentsOf: grantsURL), let g = try? dec.decode([PermissionGrant].self, from: d) { grants = g }
        if let d = try? Data(contentsOf: auditURL), let a = try? dec.decode([PermissionAuditEvent].self, from: d) { auditLog = a }
    }

    public var activeGrants: [PermissionGrant] { let t = now(); return grants.filter { $0.isActive(at: t) } }
    public func activeGrants(for appID: UUID) -> [PermissionGrant] { let t = now(); return grants.filter { $0.appID == appID && $0.isActive(at: t) } }
    public func activeInferenceBudgetRemainingMicroUSD(for appID: UUID) -> UInt64? { activeGrants(for: appID).compactMap(\.remainingInferenceBudgetMicroUSD).min() }

    public func recordInferenceSpend(for appID: UUID, microUSD: UInt64) {
        guard microUSD > 0 else { return }
        let t = now(); var changed = false
        for i in grants.indices where grants[i].appID == appID && grants[i].isActive(at: t) && grants[i].inferenceBudgetMicroUSD != nil {
            let (sum, overflow) = grants[i].inferenceSpentMicroUSD.addingReportingOverflow(microUSD)
            grants[i].inferenceSpentMicroUSD = overflow ? .max : sum; changed = true
        }
        if changed { persist(grants, to: grantsURL) }
    }

    public func authorize(
        appID: UUID, appName: String, scope: AgentPermissionScope, endpoint: String, purpose: String?,
        requestedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        folderNames: [String] = [], outputDestinationLabel: String? = nil, allowedOutputFolder: String? = nil
    ) async -> PermissionCheckResult {
        let current = now()
        let cleanPurpose = Self.sanitizedPurpose(purpose, fallbackScope: scope)
        if scope.isHardBlocked {
            recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedForbiddenScope, detail: "\(scope.title) is not permitted via Context API.")
            return .denied(code: "permission_forbidden", message: "\(scope.title) is not permitted for connected agents.")
        }
        if let idx = grants.firstIndex(where: { $0.appID == appID && $0.covers(scope: scope, requestedCategories: requestedCategories, at: current) }) {
            var matched = grants[idx]
            if let uses = matched.remainingUses { matched.remainingUses = max(0, uses - 1); grants[idx] = matched; persist(grants, to: grantsURL) }
            recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .allowedByGrant, detail: "Matched \(matched.duration.label.lowercased()) grant.")
            return .allowed(matched)
        }
        guard let handler = onRequestPermission else {
            recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedNoGrant, detail: "No active permission grant for \(scope.title).")
            return .denied(code: "permission_denied", message: "Access to \(scope.title) is not granted for \(appName). Approve it in Cloak → Local AI & Data → Permissions.")
        }
        let decision = await handler(PermissionRequestPrompt(
            appID: appID, appName: appName, purpose: cleanPurpose, endpoint: endpoint, requestedScopes: [scope],
            requestedCategories: requestedCategories, folderNames: folderNames, outputDestinationLabel: outputDestinationLabel
        ))
        let decisionTime = now()
        let parsed: (PermissionDuration, Set<AIProfileCategory>, UInt64?, String)? = switch decision {
        case .deny: nil
        case .allowOnce(let c, let b): (.once, scope == .readAIProfile ? c.intersection(requestedCategories.isEmpty ? Set(AIProfileCategory.allCases) : requestedCategories) : Set(AIProfileCategory.allCases), b, "Allowed once by user.")
        case .allowForOneHour(let c, let b): (.oneHour, scope == .readAIProfile ? c : Set(AIProfileCategory.allCases), b, "Allowed for 1 hour by user.")
        case .allowUntilRevoked(let c, let b): (.untilRevoked, scope == .readAIProfile ? c : Set(AIProfileCategory.allCases), b, "Allowed until revoked by user.")
        }
        guard let (duration, effectiveCats, budgetCap, detail) = parsed else {
            recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedByUser, detail: "Denied in permission prompt.")
            return .denied(code: "permission_denied", message: "The user denied \(appName) access to \(scope.title).")
        }
        if scope == .readAIProfile && effectiveCats.isEmpty {
            recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedByUser, detail: "No AI Profile categories selected.")
            return .denied(code: "permission_denied", message: "No AI Profile categories were approved.")
        }
        let outFolder = scope == .writeDrafts ? allowedOutputFolder : nil
        let grant: PermissionGrant = duration == .once
            ? PermissionGrant(appID: appID, appName: appName, scopes: [scope], allowedProfileCategories: effectiveCats, allowedOutputFolder: outFolder, inferenceBudgetMicroUSD: budgetCap, purpose: cleanPurpose, duration: .once, createdAt: decisionTime, remainingUses: 0)
            : createGrant(appID: appID, appName: appName, scopes: [scope], allowedProfileCategories: effectiveCats, allowedOutputFolder: outFolder, inferenceBudgetMicroUSD: budgetCap, purpose: cleanPurpose, duration: duration, at: decisionTime)
        recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .allowedByPrompt, detail: detail)
        return .allowed(grant)
    }

    @discardableResult
    public func grant(
        appID: UUID, appName: String, scopes: Set<AgentPermissionScope>,
        allowedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        allowedFolders: [String] = [], allowedOutputFolder: String? = nil,
        inferenceBudgetMicroUSD: UInt64? = nil, purpose: String? = nil, duration: PermissionDuration = .oneHour
    ) -> PermissionGrant {
        createGrant(appID: appID, appName: appName, scopes: scopes, allowedProfileCategories: allowedProfileCategories, allowedFolders: allowedFolders, allowedOutputFolder: allowedOutputFolder, inferenceBudgetMicroUSD: inferenceBudgetMicroUSD, purpose: purpose, duration: duration, at: now())
    }

    public func revoke(grantID: UUID) {
        guard let idx = grants.firstIndex(where: { $0.id == grantID }) else { return }
        let target = grants[idx]; grants[idx].revokedAt = now(); persist(grants, to: grantsURL)
        if let first = target.scopes.first {
            recordAudit(appID: target.appID, appName: target.appName, endpoint: "permission_center", scope: first, purpose: target.purpose, verdict: .revoked, detail: "Grant revoked by user.")
        }
    }

    public func revokeAll(for appID: UUID) { revokeMatching { $0.appID == appID } }
    public func revokeAll() { revokeMatching { _ in true } }
    public func clearAuditLog() { auditLog = []; persist(auditLog, to: auditURL) }

    public func appendOutcomeAudit(appID: UUID, appName: String, endpoint: String, scope: AgentPermissionScope, purpose: String?, detail: String) {
        guard let idx = auditLog.firstIndex(where: { $0.appID == appID && $0.endpoint == endpoint && $0.scope == scope && $0.verdict.isAllowed }),
              now().timeIntervalSince(auditLog[idx].timestamp) < 5 else { return }
        let e = auditLog[idx]
        auditLog[idx] = PermissionAuditEvent(id: e.id, timestamp: e.timestamp, appID: e.appID, appName: e.appName, endpoint: e.endpoint, scope: e.scope, purpose: e.purpose, verdict: e.verdict, detail: detail)
        persist(auditLog, to: auditURL)
    }

    private func revokeMatching(_ predicate: (PermissionGrant) -> Bool) {
        let t = now(); var changed = false
        for i in grants.indices where predicate(grants[i]) && grants[i].isActive(at: t) { grants[i].revokedAt = t; changed = true }
        if changed { persist(grants, to: grantsURL) }
    }

    private func createGrant(
        appID: UUID, appName: String, scopes: Set<AgentPermissionScope>,
        allowedProfileCategories: Set<AIProfileCategory>, allowedFolders: [String] = [],
        allowedOutputFolder: String? = nil, inferenceBudgetMicroUSD: UInt64? = nil,
        purpose: String?, duration: PermissionDuration, at timestamp: Date
    ) -> PermissionGrant {
        let grant = PermissionGrant(
            appID: appID, appName: appName, scopes: scopes, allowedProfileCategories: allowedProfileCategories,
            allowedFolders: allowedFolders, allowedOutputFolder: allowedOutputFolder,
            inferenceBudgetMicroUSD: inferenceBudgetMicroUSD, purpose: purpose, duration: duration, createdAt: timestamp
        )
        guard !grant.scopes.isEmpty else { return grant }
        grants.insert(grant, at: 0)
        let cutoff = timestamp.addingTimeInterval(-7 * 86_400)
        grants.removeAll { !$0.isActive(at: timestamp) && $0.createdAt < cutoff }
        persist(grants, to: grantsURL)
        return grant
    }

    private func recordAudit(appID: UUID, appName: String, endpoint: String, scope: AgentPermissionScope, purpose: String?, verdict: PermissionAuditEvent.Verdict, detail: String) {
        auditLog.insert(PermissionAuditEvent(timestamp: now(), appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: purpose, verdict: verdict, detail: detail), at: 0)
        if auditLog.count > Self.maxAuditEvents { auditLog.removeLast(auditLog.count - Self.maxAuditEvents) }
        persist(auditLog, to: auditURL)
    }

    private static func sanitizedPurpose(_ raw: String?, fallbackScope: AgentPermissionScope) -> String {
        let cleaned = (raw ?? "").replacingOccurrences(of: "\r\n", with: " ").replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? fallbackScope.title : (cleaned.count > 160 ? String(cleaned.prefix(160)) : cleaned)
    }

    private func persist<T: Encodable>(_ value: T, to url: URL) {
        do {
            let fm = FileManager.default
            try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
            var excluded = folder; var values = URLResourceValues(); values.isExcludedFromBackup = true
            try? excluded.setResourceValues(values)
            let marker = folder.appending(path: ".metadata_never_index")
            if !fm.fileExists(atPath: marker.path) { fm.createFile(atPath: marker.path, contents: Data(), attributes: [.posixPermissions: 0o600]) }
            let enc = JSONEncoder(); enc.dateEncodingStrategy = .iso8601; enc.outputFormatting = [.prettyPrinted, .sortedKeys]
            try Places.writeOwnerOnlyAtomically(try enc.encode(value), to: url, excludeFromBackup: true)
        } catch {}
    }
}
