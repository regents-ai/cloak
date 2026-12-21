import CloakChat
import CloakControl
import CloakFFI
import Foundation
import Observation
import UniformTypeIdentifiers

struct VisaBrief: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let title: String
    let description: String
    let flagged: Bool
    let source: String?
    let reward: UInt64?
    let due: Int64?
    let reviewSeconds: UInt64?
}

extension VisaBrief {
    init(_ task: TMRichTaskSummary) {
        id = task.id
        source = nil
        title = task.displayTitle
        description = task.descriptionPreview
        flagged = task.briefSafety.flagged
        reward = task.rewardMicroUsd
        // An old Taskmarket snapshot cannot establish a current deadline.
        due = nil
        reviewSeconds = task.settlement.reviewWindowSecs
    }
}

struct VisaSnapshot: Decodable, Sendable {
    struct Account: Decodable, Sendable {
        let agent: String
        let name: String
        let wallet: String
        let directory: String
        let balance: UInt64?
        let allowance: UInt64?
        let refreshed: Int64
    }

    struct Inspection: Decodable, Equatable, Sendable {
        enum RuntimeState: String, Decodable, Equatable, Sendable {
            case ready
            case notInstalled
            case nodeMissing
            case nodeUnverified
            case wrongVersion
            case entryMismatch
            case dependenciesDrifted
            case unsupportedPlatform
            case error
        }

        let state: RuntimeState
        let version: String?
        let expectedVersion: String
        let fingerprint: String?
        let nodeVerified: Bool
        let entryVerified: Bool
        let dependenciesVerified: Bool
        let canInstall: Bool
        let ready: Bool
        let detail: String
    }

    struct Artifact: Decodable, Sendable {
        let name: String
        let mime: String
        let digest: String
        let size: Int64
        let flagged: Bool
        let scrubbed: Bool
    }

    struct Draft: Decodable, Sendable {
        let files: [Artifact]
        let task: VisaBrief
        let text: String
        let revision: UInt64
        let updated: Int64
    }

    struct Listing: Decodable, Sendable {
        let task: VisaBrief
        let deposit: UInt64?
        let feeCap: UInt64?
        let visibility: String?
        let verifiedWorker: Bool
        let eligible: Bool
    }

    struct Project: Decodable, Sendable {
        let drafts: [String: Draft]
        var recordedPayouts: [String: UInt64]? = nil
        let results: [Listing]
        let searched: Int64?
        let query: String
        let alternative: Bool
        let partial: Bool
        let unrestricted: Bool
    }

    struct Event: Decodable, Sendable {
        let title: String
        let time: Int64
    }

    struct Submission: Decodable, Identifiable, Sendable {
        enum Outcome: String, Decodable, Sendable {
            case unknown
            case waiting
            case submitted
            case declined

            var label: String {
                switch self {
                case .unknown: "Outcome unknown. Check the original submission."
                case .waiting: "Waiting for your approval in Visa"
                case .submitted: "Submitted. Payout unconfirmed."
                case .declined: "Declined"
                }
            }
        }

        let id: UUID
        let task: String
        let title: String
        let updated: Int64
        let outcome: Outcome
        var matchesAccount: Bool? = nil

        var belongsToAccount: Bool {
            matchesAccount ?? true
        }
    }

    struct Proposal: Decodable, Identifiable, Equatable, Sendable {
        let id: String
        let project: String
        let taskId: String
        let taskTitle: String
        let draftRevision: UInt64
        let draftSha256: String
        let termsSha256: String
        let exactEffect: String
        let rationale: String
        let proposedBy: String
        let status: String
        let createdAt: String
        let expiresAt: String
        let policyEpoch: UInt64
        let postureHash: String
        let maxCostMicroUsd: UInt64
    }

    let reviewClean: Bool?
    let settingUp: Bool
    var link: URL?
    let enabled: Bool
    let disclosure: Int?
    let workspace: Project
    let account: Account?
    let inspection: Inspection?
    let message: String?
    let activity: [Event]
    let submissions: [Submission]
    let proposals: [Proposal]
    let policyEpoch: UInt64
    let postureHash: String
}

@MainActor @Observable
final class VisaWorkspace {
    enum Page: String, CaseIterable, Identifiable {
        case overview = "Overview"
        case tasks = "Tasks"
        case activity = "Activity"
        var id: Self { self }
    }

    enum Action: String, Encodable, Sendable {
        case state
        case inspect
        case install
        case enable
        case disable
        case disconnect
        case connect
        case refresh
        case find
        case includeAll
        case save
        case review
        case compose
        case stage
        case clearFiles
        case submit
        case check
        case recordPayout
        case dismissProposal
    }

    private struct FileSelection: Encodable, Sendable {
        let name: String
        let mime: String
        let bytes: Data

        nonisolated static func read(_ urls: [URL]) throws -> [Self] {
            var remaining = 8 * 1024 * 1024
            return try urls.map { url in
                let access = url.startAccessingSecurityScopedResource()
                defer { if access { url.stopAccessingSecurityScopedResource() } }
                let properties = try url.resourceValues(forKeys: [
                    .isRegularFileKey,
                    .isSymbolicLinkKey,
                    .contentTypeKey,
                    .fileSizeKey,
                ])
                guard properties.isRegularFile == true,
                      properties.isSymbolicLink != true,
                      !url.lastPathComponent.hasPrefix("."),
                      let length = properties.fileSize,
                      length <= remaining
                else {
                    throw CloakFFIError(
                        code: "files",
                        message: "Choose ordinary files up to 8 MB in total."
                    )
                }
                let file = try FileHandle(forReadingFrom: url)
                defer { try? file.close() }
                let bytes = try file.read(upToCount: remaining + 1) ?? Data()
                guard bytes.count == length else {
                    throw CloakFFIError(
                        code: "files",
                        message: "A file changed while opening. Choose the files again."
                    )
                }
                remaining -= bytes.count
                return Self(
                    name: url.lastPathComponent,
                    mime: properties.contentType?.preferredMIMEType ?? "application/octet-stream",
                    bytes: bytes
                )
            }
        }
    }

    private struct Request: Encodable, Sendable {
        var files: [FileSelection]?
        let project: UUID?
        let profile: String
        let offline: Bool
        let terms: Bool
        let command: Action
        var epoch: UInt64?
        var agent: String?
        var wallet: String?
        let operation: UUID?
        let proposalId: String?
        let expectedPolicyEpoch: UInt64?
        let task: VisaBrief?
        let text: String?
        let revision: UInt64?
        let query: String?
        let disclosure: Int?
    }

    private struct Change {
        var text: String
        let revision: UInt64
        let task: VisaBrief
    }

    struct Handoff: Identifiable {
        let id = UUID()
        let url: URL
        let project: UUID?
        let agent: String?
        let expires = ContinuousClock.now.advanced(by: .seconds(90))
    }

    var page: Page = .overview
    var reviewClean: Bool?
    var query = ""
    var mine = false
    var activeProposalID: String?
    var selected: VisaBrief? {
        didSet {
            if oldValue != selected {
                failure = nil
                notice = nil
                reviewClean = nil
                if selected?.id != oldValue?.id {
                    activeProposalID = nil
                }
            }
        }
    }
    var handoff: Handoff?
    var notice: String?
    var failure: String?
    private(set) var data: VisaSnapshot?
    private(set) var inspection: VisaSnapshot.Inspection?
    private(set) var busy: Action?
    private var changes: [String: Change] = [:]
    private var suspendedDrafts: [UUID?: [String: Change]] = [:]
    private(set) var project: UUID?
    private var generation: UInt64 = 0
    private var call: Task<Void, Never>?

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private(set) var previewing = false

    func preview(_ snapshot: VisaSnapshot, project: UUID?) {
        previewing = true
        self.project = project
        data = snapshot
        inspection = snapshot.inspection
    }
    #endif

    var text: String {
        get {
            guard let id = selected?.id else { return "" }
            return changes[id]?.text ?? data?.workspace.drafts[id]?.text ?? ""
        }
        set {
            guard let task = selected else { return }
            let version = changes[task.id]?.revision
                ?? data?.workspace.drafts[task.id]?.revision
                ?? 0
            if busy != .save,
               let saved = data?.workspace.drafts[task.id],
               saved.text == newValue && saved.task == task
            {
                changes[task.id] = nil
            } else {
                changes[task.id] = Change(text: newValue, revision: version, task: task)
            }
            reviewClean = nil
            notice = nil
        }
    }

    var unsaved: Bool {
        selected.map { changes[$0.id] != nil } ?? false
    }

    var localTasks: [VisaBrief] {
        var items = data?.workspace.drafts.mapValues(\.task) ?? [:]
        for (id, change) in changes {
            items[id] = change.task
        }
        return items.values.sorted {
            let order = $0.title.localizedStandardCompare($1.title)
            return order == .orderedSame ? $0.id < $1.id : order == .orderedAscending
        }
    }

    var pendingProposals: [VisaSnapshot.Proposal] {
        (data?.proposals ?? []).filter { $0.status == "pending" || $0.status == "stale" }
    }

    func openProposal(_ proposal: VisaSnapshot.Proposal) {
        let task = data?.workspace.results.first { $0.task.id == proposal.taskId }?.task
            ?? data?.workspace.drafts[proposal.taskId]?.task
        guard let task else { return }
        selected = task
        activeProposalID = proposal.id
        page = .tasks
    }

    func restoreSavedDraft() {
        if let id = selected?.id, let draft = data?.workspace.drafts[id] {
            changes[id] = nil
            selected = draft.task
            failure = nil
        }
    }

    func show(_ task: TMRichTaskSummary?, project: UUID?) {
        selectProject(project)
        page = .tasks
        mine = task == nil
        selected = task.map(VisaBrief.init)
    }

    func retainProjects(_ ids: Set<UUID>) {
        suspendedDrafts = suspendedDrafts.filter { $0.key.map(ids.contains) ?? true }
    }

    func selectProject(_ next: UUID?) {
        if next != project {
            stop()
            suspendedDrafts[project] = changes
            changes = suspendedDrafts.removeValue(forKey: next) ?? [:]
            project = next
            selected = nil
            activeProposalID = nil
            data = nil
            query = ""
            mine = false
            notice = nil
            failure = nil
            page = .overview
        }
    }

    func stop() {
        handoff = nil
        reviewClean = nil
        generation &+= 1
        call?.cancel()
        call = nil
        if let busy,
           [.install, .connect, .refresh, .find, .includeAll, .submit, .check].contains(busy)
        {
            // Only signals cancellation. Do not let a late stop cancel the next selection.
            try? CloakFFI.invokeVoid("visa.stop", params: [String: String]())
        }
        busy = nil
    }

    func send(
        _ action: Action,
        settings: AppSettings,
        operation: UUID? = nil,
        payoutMicros: UInt64? = nil,
        proposalID: String? = nil,
        urls: [URL] = [],
        continueToConnect: Bool = false,
        compose: ((String) -> Void)? = nil
    ) {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if previewing { return }
        #endif
        stop()
        let current = generation
        let editing = [.save, .review, .compose, .stage, .clearFiles, .submit].contains(action)
        let change = selected.flatMap { changes[$0.id] }
        let external = [.install, .connect, .refresh, .find, .includeAll, .submit, .check]
            .contains(action)
        let epoch: UInt64? = external ? try? CloakFFI.invoke("visa.epoch") : nil
        let resolvedProposalID = proposalID ?? (action == .submit ? activeProposalID : nil)
        let expectedPolicyEpoch = (action == .submit) ? data?.policyEpoch : nil
        let request = Request(
            project: project,
            profile: settings.effectiveSecurityProfile.rawValue,
            offline: settings.offlineSessionEnforced,
            terms: settings.walletTermsAccepted,
            command: action,
            epoch: epoch,
            agent: data?.account?.agent,
            wallet: data?.account?.wallet,
            operation: operation,
            proposalId: resolvedProposalID,
            expectedPolicyEpoch: expectedPolicyEpoch,
            task: editing ? selected : nil,
            text: action == .recordPayout ? payoutMicros.map { String($0) } : (editing ? text : nil),
            revision: change?.revision
                ?? selected.flatMap { data?.workspace.drafts[$0.id]?.revision }
                ?? 0,
            query: action == .find || action == .includeAll ? query : nil,
            disclosure: action == .enable ? 1 : nil
        )
        notice = nil
        failure = nil
        busy = action
        call = Task {
            guard current == generation else { return }
            defer {
                if current == generation {
                    busy = nil
                    call = nil
                }
            }
            do {
                if action == .submit {
                    do {
                        try await OwnerAuth.authenticateForSigning(
                            reason: "Publish this exact draft through Visa with a zero fee limit.",
                            bypassGrace: true
                        )
                    } catch {
                        if current == generation {
                            notice = "Approval cancelled. Nothing was sent."
                        }
                        return
                    }
                    guard current == generation,
                          selected == request.task,
                          text == request.text,
                          page == .tasks,
                          data?.account?.agent == request.agent,
                          data?.account?.wallet == request.wallet,
                          request.profile == settings.effectiveSecurityProfile.rawValue,
                          settings.walletTermsAccepted,
                          !settings.offlineSessionEnforced
                    else { return }
                }
                var payload = request
                if action == .stage {
                    payload.files = try await Task.detached { try FileSelection.read(urls) }.value
                }
                guard current == generation,
                      request.project == settings.activeProjectProfileID
                else { return }
                var result: VisaSnapshot = try await CloakFFI.invokeDetached(
                    "visa.work",
                    params: payload
                )
                guard current == generation,
                      request.project == settings.activeProjectProfileID
                else { return }
                if let link = result.link {
                    handoff = Handoff(url: link, project: project, agent: result.account?.agent)
                    result.link = nil
                }
                data = result
                if action == .review,
                   selected == request.task,
                   text == request.text,
                   page == .tasks
                {
                    reviewClean = result.reviewClean
                }
                if action == .submit || action == .check {
                    activeProposalID = nil
                    page = .activity
                }
                if action == .submit || action == .dismissProposal {
                    Task { await UnifiedAgentProposalsStore.shared.refresh(settings: settings) }
                }
                if let report = result.inspection {
                    inspection = report
                }
                if action == .state {
                    for (id, draft) in result.workspace.drafts
                        where changes[id]?.text == draft.text && changes[id]?.task == draft.task
                    {
                        changes[id] = nil
                    }
                }
                if action == .compose {
                    if let brief = result.message, request.task == selected, page == .tasks {
                        compose?(brief)
                    }
                    return
                }
                if action == .enable,
                   continueToConnect,
                   result.enabled,
                   result.disclosure == 1,
                   result.account == nil
                {
                    send(.connect, settings: settings)
                    return
                }
                if [.stage, .clearFiles, .save].contains(action), let task = request.task {
                    let id = task.id
                    let unchanged = changes[id] == nil
                        || (changes[id]?.text == request.text && changes[id]?.task == change?.task)
                    if unchanged {
                        changes[id] = nil
                        if selected == task {
                            notice = "Saved locally."
                        }
                    } else if let newer = changes[id], let saved = result.workspace.drafts[id] {
                        changes[id] = Change(
                            text: newer.text,
                            revision: saved.revision,
                            task: newer.task
                        )
                    }
                } else if !editing || (request.text == text && request.task == selected) {
                    notice = result.message
                }
            } catch {
                guard current == generation else { return }
                if editing && action != .submit && request.task != selected { return }
                if action == .state {
                    data = nil
                }
                if action == .submit || action == .check {
                    let reload = Request(
                        project: project,
                        profile: request.profile,
                        offline: true,
                        terms: false,
                        command: .state,
                        operation: nil,
                        proposalId: nil,
                        expectedPolicyEpoch: nil,
                        task: nil,
                        text: nil,
                        revision: nil,
                        query: nil,
                        disclosure: nil
                    )
                    let saved: VisaSnapshot? = try? await CloakFFI.invokeDetached(
                        "visa.work",
                        params: reload
                    )
                    guard current == generation else { return }
                    data = saved
                    let hasActive = saved?.submissions.contains {
                        $0.task == request.task?.id && $0.outcome != .declined
                    }
                    if hasActive == true {
                        page = .activity
                    }
                }
                failure = (error as? CloakFFIError)?.message
                    ?? "Couldn’t open Visa records. Check Activity before trying again."
            }
        }
    }
}
