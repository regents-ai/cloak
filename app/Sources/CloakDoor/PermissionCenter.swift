import CloakChat
import CloakControl
import Darwin
import Foundation
import Observation
import os

public enum AgentPermissionScope: String, CaseIterable, Codable, Hashable, Identifiable, Sendable {
    case readLibraryFiles = "read_library_files", readAIProfile = "read_ai_profile", readMemory = "read_memory"
    case readProjects = "read_projects", writeDrafts = "write_drafts", readFinancialInfo = "read_financial_info"
    case externalPublication = "external_publication", modifySecurityPosture = "modify_security_posture"

    public var id: Self { self }
    public var title: String { meta.0 }
    public var symbol: String { meta.1 }
    private var meta: (String, String) {
        switch self {
        case .readLibraryFiles: ("Read approved Library files", "folder")
        case .readAIProfile: ("Retrieve Portable AI Profile", "person.text.rectangle")
        case .readMemory: ("Retrieve local Memory", "brain")
        case .readProjects: ("Read project context", "folder.badge.gearshape")
        case .writeDrafts: ("Write drafts to approved output", "square.and.pencil")
        case .readFinancialInfo: ("Private financial information", "banknote")
        case .externalPublication: ("External publication", "globe")
        case .modifySecurityPosture: ("Modify security posture or policy", "slider.horizontal.3")
        }
    }
    public static let grantableContextScopes: [AgentPermissionScope] = [.readLibraryFiles, .readAIProfile, .readMemory, .readProjects, .writeDrafts]
    public static let hardBlockedScopes: [AgentPermissionScope] = [.readFinancialInfo, .externalPublication, .modifySecurityPosture]
    public var isHardBlocked: Bool { Self.hardBlockedScopes.contains(self) }
}

public enum PermissionDuration: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case once, oneHour = "one_hour", untilRevoked = "until_revoked"
    public var label: String {
        switch self { case .once: "Allow once"; case .oneHour: "Allow for 1 hour"; case .untilRevoked: "Allow until revoked" }
    }
}

public struct PermissionGrant: Identifiable, Codable, Equatable, Hashable, Sendable {
    public static let maxPurposeLength = 200
    public let id, appID: UUID; public let appName: String
    public var scopes: Set<AgentPermissionScope>; public var allowedProfileCategories: Set<AIProfileCategory>
    public var allowedFolders: [String]; public var allowedOutputFolder: String?
    public var inferenceBudgetMicroUSD: UInt64?; public var inferenceSpentMicroUSD: UInt64; public var purpose: String?
    public let duration: PermissionDuration; public let createdAt: Date; public let expiresAt: Date?
    public var remainingUses: Int?; public var revokedAt: Date?

    public init(
        id: UUID = UUID(), appID: UUID, appName: String, scopes: Set<AgentPermissionScope>,
        allowedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        allowedFolders: [String] = [], allowedOutputFolder: String? = nil,
        inferenceBudgetMicroUSD: UInt64? = nil, inferenceSpentMicroUSD: UInt64 = 0,
        purpose: String? = nil, duration: PermissionDuration, createdAt: Date = .now,
        expiresAt: Date? = nil, remainingUses: Int? = nil, revokedAt: Date? = nil
    ) {
        self.id = id; self.appID = appID; self.appName = appName
        self.scopes = scopes.filter { !$0.isHardBlocked }; self.allowedProfileCategories = allowedProfileCategories
        self.allowedFolders = allowedFolders.map(LocalFolderRAGIndex.canonicalPath).filter { !$0.isEmpty }
        let out = allowedOutputFolder.map(LocalFolderRAGIndex.canonicalPath)
        self.allowedOutputFolder = (out?.isEmpty == false) ? out : nil
        self.inferenceBudgetMicroUSD = inferenceBudgetMicroUSD; self.inferenceSpentMicroUSD = inferenceSpentMicroUSD
        self.purpose = Self.clampedPurpose(purpose)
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
        purpose = Self.clampedPurpose(try c.decodeIfPresent(String.self, forKey: .purpose)); duration = try c.decode(PermissionDuration.self, forKey: .duration)
        createdAt = try c.decode(Date.self, forKey: .createdAt); expiresAt = try c.decodeIfPresent(Date.self, forKey: .expiresAt)
        remainingUses = try c.decodeIfPresent(Int.self, forKey: .remainingUses); revokedAt = try c.decodeIfPresent(Date.self, forKey: .revokedAt)
    }

    public static func clampedPurpose(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let c = raw.replacingOccurrences(of: "\r\n", with: " ").replacingOccurrences(of: "\r", with: " ").replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !c.isEmpty else { return nil }
        return c.count > maxPurposeLength ? String(c.prefix(maxPurposeLength)) : c
    }

    public var remainingInferenceBudgetMicroUSD: UInt64? { inferenceBudgetMicroUSD.map { $0 > inferenceSpentMicroUSD ? ($0 - inferenceSpentMicroUSD) : 0 } }
    fileprivate func isNonBudgetActive(at now: Date) -> Bool {
        revokedAt == nil && (expiresAt == nil || now < expiresAt!) && (remainingUses == nil || remainingUses! > 0) && !scopes.isEmpty
    }
    public func isActive(at now: Date = .now) -> Bool {
        isNonBudgetActive(at: now) && (remainingInferenceBudgetMicroUSD == nil || remainingInferenceBudgetMicroUSD! > 0)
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
        if let expiresAt { let left = Int(expiresAt.timeIntervalSince(now)); return left <= 0 ? "Expired" : "Expires in \(max(1, (left + 59) / 60))m" }
        return "Until revoked"
    }
}

public struct PermissionRequestPrompt: Identifiable, Equatable, Sendable {
    public let id, appID: UUID; public let appName, purpose, endpoint: String; public let requestedScopes: [AgentPermissionScope]
    public let requestedCategories: Set<AIProfileCategory>; public let folderNames: [String]; public let outputDestinationLabel: String?
    public let requestedInferenceBudgetMicroUSD: UInt64?; public let blockedBoundaries: [AgentPermissionScope]; public let timeoutSeconds: TimeInterval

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
    public var id: UUID = UUID(); public var timestamp: Date = .now; public let appID: UUID; public let appName, endpoint: String
    public let scope: AgentPermissionScope; public let purpose: String?; public let verdict: Verdict; public let detail: String
}

public enum PermissionCheckResult: Equatable, Sendable { case allowed(PermissionGrant), denied(code: String, message: String) }

@MainActor @Observable
public final class PermissionCenter {
    public static let defaultFolder: URL = Places.support.appending(path: "permissions", directoryHint: .isDirectory)
    public static let maxAuditEvents = 200
    public enum InferenceBudgetReservation: Equatable, Sendable { case notRequired, reserved(holdID: UUID, maxMicroUSD: UInt64), exhausted(remainingMicroUSD: UInt64) }
    private struct ActiveBudgetHold { let appID: UUID; let grantIDs: [UUID]; let maxMicroUSD: UInt64 }
    private struct PromptCoalesceKey: Hashable { let appID: UUID; let scope: AgentPermissionScope }
    private struct FileStamp: Equatable {
        let inode: UInt64, size: Int64, mtimeSec: Int, mtimeNsec: Int
        static func read(_ url: URL) -> FileStamp? { var st = stat(); return stat(url.path, &st) == 0 ? FileStamp(inode: st.st_ino, size: st.st_size, mtimeSec: st.st_mtimespec.tv_sec, mtimeNsec: st.st_mtimespec.tv_nsec) : nil }
    }

    public private(set) var grants: [PermissionGrant] = []
    public private(set) var auditLog: [PermissionAuditEvent] = []
    public private(set) var lastPersistenceError: String?
    @ObservationIgnored public var onRequestPermission: (@MainActor (PermissionRequestPrompt) async -> PermissionDecision)?
    @ObservationIgnored public let folder: URL
    @ObservationIgnored private let now: @Sendable () -> Date
    @ObservationIgnored private var activeBudgetHolds: [UUID: ActiveBudgetHold] = [:]
    @ObservationIgnored private var inFlightPrompts: [PromptCoalesceKey: Task<PermissionDecision, Never>] = [:]
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.door", category: "permissions")
    @ObservationIgnored private var grantsStamp: FileStamp?; @ObservationIgnored private var auditStamp: FileStamp?
    private var grantsURL: URL { folder.appending(path: "grants.json") }
    private var auditURL: URL { folder.appending(path: "audit.json") }

    public init(folder: URL = PermissionCenter.defaultFolder, now: @escaping @Sendable () -> Date = { .now }) { self.folder = folder; self.now = now; reloadFromDiskIfChanged() }
    @discardableResult public func reloadFromDiskIfChanged() -> Bool { let g = reloadGrantsIfChanged(), a = reloadAuditIfChanged(); return g || a }
    private static func decodeFile<T: Decodable>(_ type: T.Type, at url: URL) -> T? {
        guard let d = try? Data(contentsOf: url) else { return nil }
        let dec = JSONDecoder(); dec.dateDecodingStrategy = .iso8601; return try? dec.decode(type, from: d)
    }
    @discardableResult private func reloadGrantsIfChanged() -> Bool {
        reloadFile(at: grantsURL, stamp: &grantsStamp, label: "permission grants", clearOnFailure: true, recordError: true) { grants = $0 }
    }
    @discardableResult private func reloadAuditIfChanged() -> Bool {
        reloadFile(at: auditURL, stamp: &auditStamp, label: "permission audit log", clearOnFailure: false, recordError: false) { auditLog = $0 }
    }
    private func reloadFile<T: Decodable>(
        at url: URL, stamp: inout FileStamp?, label: String, clearOnFailure: Bool, recordError: Bool, assign: ([T]) -> Void
    ) -> Bool {
        let s = FileStamp.read(url)
        guard s != stamp else { return false }
        guard let s else { assign([]); stamp = nil; return true }
        let dec = JSONDecoder()
        dec.dateDecodingStrategy = .iso8601
        do {
            let d = try Data(contentsOf: url)
            do {
                assign(try dec.decode([T].self, from: d))
                stamp = s
                return true
            } catch {
                let backup = CorruptFileQuarantine.save(d, beside: url)
                logger.error("corrupt \(label, privacy: .public) quarantined at \(backup?.lastPathComponent ?? "none", privacy: .public): \(error.localizedDescription, privacy: .public)")
                if recordError { lastPersistenceError = "Corrupt \(label) file was quarantined." }
                if clearOnFailure { assign([]) }
                stamp = s
                return clearOnFailure
            }
        } catch {
            logger.error("unreadable \(label, privacy: .public): \(error.localizedDescription, privacy: .public)")
            if recordError { lastPersistenceError = error.localizedDescription }
            if clearOnFailure { assign([]) }
            return clearOnFailure
        }
    }
    private func currentGrantsWithoutMutating() -> [PermissionGrant] {
        let s = FileStamp.read(grantsURL); guard s != grantsStamp else { return grants }
        return s == nil ? [] : (Self.decodeFile([PermissionGrant].self, at: grantsURL) ?? [])
    }

    private func heldMicroUSD(for grantID: UUID) -> UInt64 {
        activeBudgetHolds.values.reduce(0) { acc, h in
            guard h.grantIDs.contains(grantID) else { return acc }
            let (s, ov) = acc.addingReportingOverflow(h.maxMicroUSD); return ov ? .max : s
        }
    }
    private func availableRemainingMicroUSD(for grant: PermissionGrant) -> UInt64? {
        guard let rem = grant.remainingInferenceBudgetMicroUSD else { return nil }
        let held = heldMicroUSD(for: grant.id); return rem > held ? (rem - held) : 0
    }

    public var activeGrants: [PermissionGrant] { let t = now(); return currentGrantsWithoutMutating().filter { $0.isActive(at: t) } }
    public func activeGrants(for appID: UUID) -> [PermissionGrant] { reloadGrantsIfChanged(); let t = now(); return grants.filter { $0.appID == appID && $0.isActive(at: t) } }
    public func activeInferenceBudgetRemainingMicroUSD(for appID: UUID) -> UInt64? {
        reloadGrantsIfChanged(); let t = now(); return grants.filter { $0.appID == appID && $0.isNonBudgetActive(at: t) }.compactMap(availableRemainingMicroUSD).min()
    }

    public func reserveInferenceBudget(for appID: UUID, maxMicroUSD: UInt64) -> InferenceBudgetReservation {
        reloadGrantsIfChanged()
        let t = now(), budgeted = grants.filter { $0.appID == appID && $0.isNonBudgetActive(at: t) && $0.inferenceBudgetMicroUSD != nil }
        guard !budgeted.isEmpty else { return .notRequired }
        let minAvail = budgeted.compactMap(availableRemainingMicroUSD).min() ?? 0
        guard maxMicroUSD > 0 else { return minAvail > 0 ? .notRequired : .exhausted(remainingMicroUSD: 0) }
        guard minAvail >= maxMicroUSD else { return .exhausted(remainingMicroUSD: minAvail) }
        let holdID = UUID(); activeBudgetHolds[holdID] = ActiveBudgetHold(appID: appID, grantIDs: budgeted.map(\.id), maxMicroUSD: maxMicroUSD)
        return .reserved(holdID: holdID, maxMicroUSD: maxMicroUSD)
    }

    func isInferenceBudgetCurrent(for appID: UUID, holdID: UUID?) -> Bool {
        reloadGrantsIfChanged()
        guard lastPersistenceError == nil else { return false }
        let t = now()
        let active = grants.filter { $0.appID == appID && $0.isNonBudgetActive(at: t) && $0.inferenceBudgetMicroUSD != nil }
        guard let holdID else { return active.isEmpty }
        guard let hold = activeBudgetHolds[holdID], hold.appID == appID else { return false }
        return active.map(\.id) == hold.grantIDs
            && active.allSatisfy { heldMicroUSD(for: $0.id) <= ($0.remainingInferenceBudgetMicroUSD ?? 0) }
    }

    /// Persist the signed maximum before dispatch. Keep the grant IDs for
    /// revocation checks while the response is in flight, without counting it twice.
    func commitInferenceBudget(for appID: UUID, holdID: UUID?, amount: UInt64) throws(Failure) {
        guard isInferenceBudgetCurrent(for: appID, holdID: holdID) else {
            throw Failure(403, "permission_changed", "Review this app’s spending permission again.")
        }
        guard let holdID, let hold = activeBudgetHolds[holdID] else { return }
        guard amount <= hold.maxMicroUSD else {
            throw Failure(403, "permission_budget_exhausted", "The price exceeds this app’s temporary budget.")
        }
        let previous = grants
        applyBudgetCharge(grantIDs: hold.grantIDs, microUSD: amount)
        if lastPersistenceError != nil {
            grants = previous
            throw Failure(503, "permission_save_failed", "Cloak couldn’t save this app’s spending permission. Check available disk space.")
        }
        activeBudgetHolds[holdID] = ActiveBudgetHold(appID: appID, grantIDs: hold.grantIDs, maxMicroUSD: 0)
    }

    public func settleInferenceBudgetHold(_ holdID: UUID, actualMicroUSD: UInt64) {
        if let h = activeBudgetHolds.removeValue(forKey: holdID) { applyBudgetCharge(grantIDs: h.grantIDs, microUSD: actualMicroUSD) }
    }
    public func chargeAmbiguousInferenceBudgetHold(_ holdID: UUID) {
        if let h = activeBudgetHolds.removeValue(forKey: holdID) { applyBudgetCharge(grantIDs: h.grantIDs, microUSD: h.maxMicroUSD) }
    }
    public func releaseInferenceBudgetHold(_ holdID: UUID) { activeBudgetHolds.removeValue(forKey: holdID) }

    private func applyBudgetCharge(grantIDs: [UUID], microUSD: UInt64) {
        reloadGrantsIfChanged()
        guard microUSD > 0 else { return }; var changed = false
        for i in grants.indices where grantIDs.contains(grants[i].id) && grants[i].inferenceBudgetMicroUSD != nil {
            let (s, ov) = grants[i].inferenceSpentMicroUSD.addingReportingOverflow(microUSD)
            grants[i].inferenceSpentMicroUSD = ov ? .max : s; changed = true
        }
        if changed { persist(grants, to: grantsURL) }
    }

    public func recordInferenceSpend(for appID: UUID, microUSD: UInt64) {
        reloadGrantsIfChanged()
        let t = now()
        // Include non-revoked budgeted grants that expired or consumed their final use mid-flight (within 5 min).
        let eligible = grants.filter { grant in
            guard grant.appID == appID, grant.revokedAt == nil, grant.inferenceBudgetMicroUSD != nil else { return false }
            if grant.isActive(at: t) { return true }
            if let exp = grant.expiresAt { return t.timeIntervalSince(exp) < 300 }
            return grant.remainingUses == 0
        }
        applyBudgetCharge(grantIDs: eligible.map(\.id), microUSD: microUSD)
    }

    public func authorize(
        appID: UUID, appName: String, scope: AgentPermissionScope, endpoint: String, purpose: String?,
        requestedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        folderNames: [String] = [], outputDestinationLabel: String? = nil, allowedOutputFolder: String? = nil
    ) async -> PermissionCheckResult {
        reloadGrantsIfChanged()
        let current = now(), cleanPurpose = Self.sanitizedPurpose(purpose, fallbackScope: scope)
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
        let coalesceKey = PromptCoalesceKey(appID: appID, scope: scope)
        if let pending = inFlightPrompts[coalesceKey] {
            let sharedDecision = await pending.value
            reloadGrantsIfChanged()
            let nowAfter = now()
            if case .deny = sharedDecision {
                recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedByUser, detail: "Denied via coalesced permission prompt.")
                return .denied(code: "permission_denied", message: "The user denied \(appName) access to \(scope.title).")
            }
            if let idx = grants.firstIndex(where: { $0.appID == appID && $0.covers(scope: scope, requestedCategories: requestedCategories, at: nowAfter) }) {
                var matched = grants[idx]
                if let uses = matched.remainingUses { matched.remainingUses = max(0, uses - 1); grants[idx] = matched; persist(grants, to: grantsURL) }
                recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .allowedByGrant, detail: "Matched coalesced \(matched.duration.label.lowercased()) grant.")
                return .allowed(matched)
            }
            recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedNoGrant, detail: "One-time permission was already consumed by a concurrent request.")
            return .denied(code: "permission_denied", message: "The one-time grant for \(scope.title) was already used by a concurrent request.")
        }
        guard let handler = onRequestPermission else {
            recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedNoGrant, detail: "No active permission grant for \(scope.title).")
            return .denied(code: "permission_denied", message: "Access to \(scope.title) is not granted for \(appName). Approve it in Cloak → Local AI & Data → Permissions.")
        }
        let prompt = PermissionRequestPrompt(
            appID: appID, appName: appName, purpose: cleanPurpose, endpoint: endpoint, requestedScopes: [scope],
            requestedCategories: requestedCategories, folderNames: folderNames, outputDestinationLabel: outputDestinationLabel
        )
        let promptTask = Task { @MainActor () -> (PermissionDecision, PermissionGrant?, String?) in
            let decision = await handler(prompt)
            let decisionTime = self.now(), allCats = Set(AIProfileCategory.allCases)
            let parsed: (PermissionDuration, Set<AIProfileCategory>, UInt64?, String)? = switch decision {
            case .deny: nil
            case .allowOnce(let c, let b): (.once, scope == .readAIProfile ? c.intersection(requestedCategories.isEmpty ? allCats : requestedCategories) : allCats, b, "Allowed once by user.")
            case .allowForOneHour(let c, let b): (.oneHour, scope == .readAIProfile ? c : allCats, b, "Allowed for 1 hour by user.")
            case .allowUntilRevoked(let c, let b): (.untilRevoked, scope == .readAIProfile ? c : allCats, b, "Allowed until revoked by user.")
            }
            guard let (duration, effectiveCats, budgetCap, detail) = parsed else {
                return (.deny, nil, nil)
            }
            if scope == .readAIProfile && effectiveCats.isEmpty {
                return (.deny, nil, "no_categories")
            }
            let outFolder = scope == .writeDrafts ? allowedOutputFolder : nil
            let grant: PermissionGrant = duration == .once
                ? PermissionGrant(appID: appID, appName: appName, scopes: [scope], allowedProfileCategories: effectiveCats, allowedOutputFolder: outFolder, inferenceBudgetMicroUSD: budgetCap, purpose: cleanPurpose, duration: .once, createdAt: decisionTime, remainingUses: 0)
                : self.createGrant(appID: appID, appName: appName, scopes: [scope], allowedProfileCategories: effectiveCats, allowedOutputFolder: outFolder, inferenceBudgetMicroUSD: budgetCap, purpose: cleanPurpose, duration: duration, at: decisionTime)
            return (decision, grant, detail)
        }
        inFlightPrompts[coalesceKey] = Task { @MainActor in (await promptTask.value).0 }
        let (decision, createdGrant, detailOrReason) = await promptTask.value
        inFlightPrompts.removeValue(forKey: coalesceKey)
        guard let grant = createdGrant, let detail = detailOrReason else {
            if detailOrReason == "no_categories" {
                recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedByUser, detail: "No AI Profile categories selected.")
                return .denied(code: "permission_denied", message: "No AI Profile categories were approved.")
            }
            let _ = decision
            recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .deniedByUser, detail: "Denied in permission prompt.")
            return .denied(code: "permission_denied", message: "The user denied \(appName) access to \(scope.title).")
        }
        recordAudit(appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: cleanPurpose, verdict: .allowedByPrompt, detail: detail)
        return .allowed(grant)
    }

    @discardableResult
    public func grant(
        appID: UUID, appName: String, scopes: Set<AgentPermissionScope>, allowedProfileCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases),
        allowedFolders: [String] = [], allowedOutputFolder: String? = nil, inferenceBudgetMicroUSD: UInt64? = nil, purpose: String? = nil, duration: PermissionDuration = .oneHour
    ) -> PermissionGrant {
        createGrant(appID: appID, appName: appName, scopes: scopes, allowedProfileCategories: allowedProfileCategories, allowedFolders: allowedFolders, allowedOutputFolder: allowedOutputFolder, inferenceBudgetMicroUSD: inferenceBudgetMicroUSD, purpose: purpose, duration: duration, at: now())
    }

    public func revoke(grantID: UUID) {
        reloadGrantsIfChanged()
        guard let idx = grants.firstIndex(where: { $0.id == grantID }) else { return }
        let target = grants[idx]; grants[idx].revokedAt = now()
        activeBudgetHolds = activeBudgetHolds.filter { !$0.value.grantIDs.contains(grantID) }
        persist(grants, to: grantsURL)
        if let first = target.scopes.first { recordAudit(appID: target.appID, appName: target.appName, endpoint: "permission_center", scope: first, purpose: target.purpose, verdict: .revoked, detail: "Grant revoked by user.") }
    }

    public func revokeAll(for appID: UUID) {
        activeBudgetHolds = activeBudgetHolds.filter { $0.value.appID != appID }
        revokeMatching { $0.appID == appID }
    }
    public func revokeAll() {
        activeBudgetHolds.removeAll()
        revokeMatching { _ in true }
    }
    public func clearAuditLog() { auditLog = []; persist(auditLog, to: auditURL) }

    public func appendOutcomeAudit(appID: UUID, appName: String, endpoint: String, scope: AgentPermissionScope, purpose: String?, detail: String) {
        reloadAuditIfChanged()
        guard let idx = auditLog.firstIndex(where: { $0.appID == appID && $0.endpoint == endpoint && $0.scope == scope && $0.verdict.isAllowed }),
              now().timeIntervalSince(auditLog[idx].timestamp) < 5 else { return }
        let e = auditLog[idx]
        auditLog[idx] = PermissionAuditEvent(id: e.id, timestamp: e.timestamp, appID: e.appID, appName: e.appName, endpoint: e.endpoint, scope: e.scope, purpose: e.purpose, verdict: e.verdict, detail: detail)
        persist(auditLog, to: auditURL)
    }

    private func revokeMatching(_ predicate: (PermissionGrant) -> Bool) {
        reloadGrantsIfChanged()
        let t = now(); var changed = false
        for i in grants.indices where predicate(grants[i]) && grants[i].isActive(at: t) { grants[i].revokedAt = t; changed = true }
        if changed { persist(grants, to: grantsURL) }
    }

    private func createGrant(
        appID: UUID, appName: String, scopes: Set<AgentPermissionScope>, allowedProfileCategories: Set<AIProfileCategory>,
        allowedFolders: [String] = [], allowedOutputFolder: String? = nil, inferenceBudgetMicroUSD: UInt64? = nil,
        purpose: String?, duration: PermissionDuration, at timestamp: Date
    ) -> PermissionGrant {
        reloadGrantsIfChanged()
        let grant = PermissionGrant(appID: appID, appName: appName, scopes: scopes, allowedProfileCategories: allowedProfileCategories, allowedFolders: allowedFolders, allowedOutputFolder: allowedOutputFolder, inferenceBudgetMicroUSD: inferenceBudgetMicroUSD, purpose: purpose, duration: duration, createdAt: timestamp)
        guard !grant.scopes.isEmpty else { return grant }
        grants.insert(grant, at: 0)
        let cutoff = timestamp.addingTimeInterval(-7 * 86_400)
        grants.removeAll { !$0.isActive(at: timestamp) && $0.createdAt < cutoff }
        persist(grants, to: grantsURL); return grant
    }

    private func recordAudit(appID: UUID, appName: String, endpoint: String, scope: AgentPermissionScope, purpose: String?, verdict: PermissionAuditEvent.Verdict, detail: String) {
        reloadAuditIfChanged()
        auditLog.insert(PermissionAuditEvent(timestamp: now(), appID: appID, appName: appName, endpoint: endpoint, scope: scope, purpose: purpose, verdict: verdict, detail: detail), at: 0)
        if auditLog.count > Self.maxAuditEvents { auditLog.removeLast(auditLog.count - Self.maxAuditEvents) }
        persist(auditLog, to: auditURL)
    }

    private static func sanitizedPurpose(_ raw: String?, fallbackScope: AgentPermissionScope) -> String {
        let c = (raw ?? "").replacingOccurrences(of: "\r\n", with: " ").replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        return c.isEmpty ? fallbackScope.title : (c.count > 160 ? String(c.prefix(160)) : c)
    }

    private func persist<T: Encodable>(_ value: T, to url: URL) {
        do {
            let fm = FileManager.default
            try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
            var excluded = folder; var values = URLResourceValues(); values.isExcludedFromBackup = true; try? excluded.setResourceValues(values)
            let marker = folder.appending(path: ".metadata_never_index")
            if !fm.fileExists(atPath: marker.path) { fm.createFile(atPath: marker.path, contents: Data(), attributes: [.posixPermissions: 0o600]) }
            let enc = JSONEncoder(); enc.dateEncodingStrategy = .iso8601; enc.outputFormatting = [.prettyPrinted, .sortedKeys]
            try Places.writeOwnerOnlyAtomically(try enc.encode(value), to: url, excludeFromBackup: true)
            if url == grantsURL { grantsStamp = FileStamp.read(grantsURL) } else if url == auditURL { auditStamp = FileStamp.read(auditURL) }
            lastPersistenceError = nil
        } catch {
            logger.error("failed to persist \(url.lastPathComponent, privacy: .public): \(error.localizedDescription, privacy: .public)")
            lastPersistenceError = "Couldn't save \(url.lastPathComponent): \(error.localizedDescription)"
        }
    }
}
