import CloakControl
import CloakFFI
import CloakHost
import Darwin
import Foundation
import Observation
import os
import Synchronization

@MainActor @Observable
public final class Supervisor {
    public enum StartStep: Int, CaseIterable, Sendable, Equatable, Identifiable {
        case checking = 0, tor = 1, rewriter = 2, guest = 3, verifying = 4
        public var id: Int { rawValue }
        public var menuTitle: String {
            switch self {
            case .checking: "Checking files…"; case .tor: "Connecting Tor…"
            case .rewriter: "Loading rewriter…"; case .guest: "Starting…"; case .verifying: "Verifying checks…"
            }
        }
        public func detail(cover: Bool) -> String {
            switch self {
            case .checking: "Checking Mac hardware and verified binaries."
            case .tor: "Connecting to the Tor network."
            case .rewriter: "Loading local prompt rewriter model into memory."
            case .guest: cover ? "Starting the isolated Linux system and cover traffic." : "Starting the isolated Linux system."
            case .verifying: "Verifying Tor routing, prompt rewriting, and isolation."
            }
        }
    }

    public enum WorkLeaseKind: String, CaseIterable, Codable, Hashable, Sendable {
        case darkbloom
        case antseed
        case malibu
        case p2pSeeding
        case speculativePreload
        case sealedVm
        case notebook
        case prover
        case loraTraining
    }

    public enum MemoryGovernorReadiness: Equatable, Sendable {
        case ready(budgetBytes: UInt64)
        case unavailable(reason: String)
        case ungovernedForTesting
    }

    public enum WorkLeaseOutcome: Equatable, Sendable {
        case acquired(leaseId: UInt64, preemptWorkLeases: [String])
        case denied(reason: String)
        case unavailable(reason: String)
    }

    public struct LoadedLocalModel: Sendable, Equatable {
        public let name, label: String; public let pid: Int32; public let estimatedMemoryBytes: UInt64
    }

    public private(set) var phase: Phase = .paused; public private(set) var startStep: StartStep?; public private(set) var cover: Bool?
    public let coverLog = CoverLog()
    public var coverPreferred: Bool { wantsCover() }
    public private(set) var check: StatusDocument.Check?; public private(set) var problem: String?
    public private(set) var resting = false; public private(set) var commands: [[String]] = []; public private(set) var lastMemoryPressureUnload: Date?
    public private(set) var memoryGovernorReadiness: MemoryGovernorReadiness
    public var memoryGovernorUnavailableReason: String? {
        if case .unavailable(let reason) = memoryGovernorReadiness { return reason }
        return nil
    }
    public let manifest: Manifest; public let runtimePacks: RuntimePackManager
    @ObservationIgnored public let memoryGovernor: CloakFFIHandle?
    /// Shared Seatbelt-confined managed `mlx-serve` runtime actor sharing `memoryGovernor`
    /// for interactive dispatch, mutual exclusion, idle rest, and shutdown quiescence.
    @ObservationIgnored public let managedMlxServe: MlxServeManagedRuntime
    @ObservationIgnored public var door: ((Int32) -> Void)?
    public var allowStart: () -> Bool = { true }; public var allowDirectCloud: () -> Bool = { true }
    public var isParanoidModeLocked: @MainActor () -> Bool = { false }
    public var persistEncryptedKVCache: () -> Bool = { false }
    public var preferredMlxEngine: () -> ManagedMlxEnginePreference = { .vmlxWorker }
    public var localSpeculativeStrategy: () -> String = { LocalSpeculativeStrategy.dflashMtp.rawValue }
    public var isHistorySaved: () -> Bool = { true }

    public func evaluateKvSpillSnapshot(ssdReadMbS: UInt32?, unsavedThread: Bool = false) -> MacKvSpillSnapshot {
        MacHardwareProfile.evaluateKvSpill(
            ssdReadMbS: ssdReadMbS,
            unsavedRamOnly: unsavedThread || !isHistorySaved() || isParanoidModeLocked()
        )
    }

    private func specCacheKey(modelName: String, engineBuild: String, hardwareID: String) -> String {
        "\(modelName)|\(engineBuild)|\(hardwareID)"
    }

    private func ensureSpecLaunchCacheLoaded() {
        guard !specCacheLoaded else { return }
        specCacheLoaded = true
        let dataDir = layout.support.path
        Task.detached(priority: .utility) { [weak self] in
            guard let entries = try? CloakFFI.listSpecLaunchCache(dataDir: dataDir) else { return }
            let rolled = Set(entries.filter(\.rolledBack).map {
                "\($0.key.modelSha256)|\($0.key.engineBuild)|\($0.key.hardwareId)"
            })
            await MainActor.run {
                self?.rolledBackSpecKeys.formUnion(rolled)
            }
        }
    }

    private func effectiveSpecMode(for model: Manifest.Model) -> String {
        ensureSpecLaunchCacheLoaded()
        let requested = localSpeculativeStrategy()
        if requested == LocalSpeculativeStrategy.off.rawValue { return requested }
        let key = specCacheKey(
            modelName: model.name,
            engineBuild: "\(model.engine.rawValue)-\(manifest.build)",
            hardwareID: MacHardwareProfile.current.brandString
        )
        if rolledBackSpecKeys.contains(key) {
            return LocalSpeculativeStrategy.off.rawValue
        }
        return requested
    }

    public nonisolated static func llamaMetalEnvironment(osMajorVersion: Int = ProcessInfo.processInfo.operatingSystemVersion.majorVersion) -> [String: String] {
        var env = ["GGML_METAL_NO_RESIDENCY": "1"]
        if osMajorVersion > 0 && osMajorVersion < 26 { env["GGML_METAL_BF16_DISABLE"] = "1" }
        return env
    }

    @discardableResult
    public func shredEncryptedKVCache(force: Bool = false) -> Int {
        guard force || !persistEncryptedKVCache() else { return 0 }
        let n = (try? CloakFFI.shredKVCache()) ?? 0
        if n > 0 { logger.notice("shredded \(n, privacy: .public) encrypted KV prefix cache entry/entries") }
        return n
    }

    private var localWorker = LocalWorker.none
    private var managedMlxSnapshot: MlxServeManagedRuntime.RuntimeSnapshot?
    @ObservationIgnored private var managedMlxStateGeneration: UInt64 = 0
    @ObservationIgnored private var rolledBackSpecKeys: Set<String> = []
    @ObservationIgnored private var specCacheLoaded = false
    @ObservationIgnored private var workLeasePreemptionHandlers: [WorkLeaseKind: @MainActor @Sendable (UInt64) async -> Bool] = [:]
    @ObservationIgnored private var auxiliaryEvictionHandlers: [String: @MainActor @Sendable () async -> Bool] = [:]
    @ObservationIgnored private var sealedVmLeaseId: UInt64?
    @ObservationIgnored private let layout: Layout; @ObservationIgnored private let hardware: Checks.Hardware
    @ObservationIgnored private let wantsCover: @MainActor () -> Bool; @ObservationIgnored private let restAfter: @Sendable () -> Duration?
    @ObservationIgnored private var stack = Stack(); @ObservationIgnored private var preparation: Task<Void, Never>?
    @ObservationIgnored private var quitting: (() -> Void)?; @ObservationIgnored private var local: Local?; @ObservationIgnored private var localEnding: Task<Void, Never>?
    @ObservationIgnored private lazy var coverTraffic = CoverTraffic(log: coverLog)
    @ObservationIgnored private lazy var directSender = DirectSender(manifest: manifest, layout: layout)
    @ObservationIgnored private var memoryPressureSource: (any DispatchSourceMemoryPressure)?; @ObservationIgnored private var lastMemory: Memory?
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "supervisor")

    public var loadedLocalModel: LoadedLocalModel? {
        if let snap = managedMlxSnapshot, !snap.isLoading,
           let m = manifest.answerModels.first(where: { $0.name == snap.modelID }) {
            return LoadedLocalModel(name: m.name, label: "\(m.label) · mlx-serve", pid: snap.pid, estimatedMemoryBytes: m.memory)
        }
        if case .up(let pid) = localWorker, let active = local, let m = manifest.answerModels.first(where: { $0.name == active.model }) {
            return LoadedLocalModel(name: m.name, label: m.label, pid: pid, estimatedMemoryBytes: m.memory)
        }
        if phase == .running, !resting, let worker = stack.worker {
            let m = manifest.rewordingModel
            return LoadedLocalModel(name: m.name, label: m.label, pid: worker.processIdentifier, estimatedMemoryBytes: m.memory)
        }
        return nil
    }

    /// The label of the model a Local chat is loading, until its worker is ready.
    public var loadingLocalModel: String? {
        if let snap = managedMlxSnapshot, snap.isLoading {
            return manifest.answerModels.first { $0.name == snap.modelID }.map { "\($0.label) · mlx-serve" }
        }
        guard case .loading = localWorker, let local else { return nil }
        return manifest.answerModels.first { $0.name == local.model }?.label
    }

    private struct Stack {
        var tor: Tor?; var worker: WorkerChannel?; var relay: Relay?; var verification: Verification?; var guest: Guest?
        var watches: [Task<Void, Never>] = []; var tasks = AgentTasks()
        /// SHA-256 of each Sealed VM piece the start check verified, by name, for job records.
        var environment: [String: String] = [:]
    }
    private struct Local { let id: UUID; let model: String; let lora: String?; let relay: Relay; let ending: Ending; let follower: Task<Void, Never> }
    internal final class Ending: Sendable {
        private let reason = Mutex<AnswerStop?>(nil)
        func record(_ stop: AnswerStop) { reason.withLock { $0 = $0 ?? stop } }
        var recorded: AnswerStop? { reason.withLock { $0 } }
    }
    private enum LocalChange: Sendable { case loading, relay(Relay.Change) }
    private enum LocalWorker: Equatable { case none, loading, up(Int32) }

    public convenience init(manifest: Manifest, layout: Layout, cover: @escaping @MainActor () -> Bool, restAfter: @escaping @Sendable () -> Duration?) throws {
        try self.init(manifest: manifest, layout: layout, hardware: .current, cover: cover, restAfter: restAfter)
    }

    init(
        manifest: Manifest,
        layout: Layout,
        hardware: Checks.Hardware,
        cover: @escaping @MainActor () -> Bool,
        restAfter: @escaping @Sendable () -> Duration?,
        allowUngovernedForTesting: Bool = false
    ) throws {
        self.manifest = manifest; self.layout = layout; self.runtimePacks = RuntimePackManager(manifest: manifest, layout: layout)
        self.hardware = hardware; wantsCover = cover; self.restAfter = restAfter
        if allowUngovernedForTesting {
            self.memoryGovernor = nil
            self.memoryGovernorReadiness = .ungovernedForTesting
            self.managedMlxServe = MlxServeManagedRuntime(
                memoryGovernor: nil,
                allowUngovernedForTesting: true,
                restAfter: restAfter
            )
        } else {
            struct BudgetReq: Encodable { let usableRam, sealedVmBytes, darkbloomReserve, marginBytes: UInt64 }
            struct BudgetRes: Decodable { let updated: Bool }
            var readyGov: CloakFFIHandle?
            let readiness: MemoryGovernorReadiness
            let usable = MacHardwareProfile.current.authoritativeUsableMemoryBytes
            if usable == 0 {
                readiness = .unavailable(reason: "Could not determine usable unified memory budget for this Mac.")
            } else {
                do {
                    let gov = try CloakFFIHandle(kind: "memory_governor", config: ["heavyIdleTimeoutSecs": 120])
                    let res: BudgetRes = try gov.call(
                        "set_memory_budget",
                        params: BudgetReq(usableRam: usable, sealedVmBytes: 0, darkbloomReserve: 0, marginBytes: 0)
                    )
                    if res.updated {
                        readyGov = gov
                        readiness = .ready(budgetBytes: usable)
                    } else {
                        readiness = .unavailable(reason: "Memory coordinator rejected budget configuration.")
                    }
                } catch {
                    readiness = .unavailable(reason: "Memory coordinator initialization failed: \(error.localizedDescription)")
                }
            }
            self.memoryGovernor = readyGov
            self.memoryGovernorReadiness = readiness
            if case .unavailable(let reason) = readiness {
                logger.error("MemoryGovernor unavailable at startup: \(reason, privacy: .public)")
            }
            self.managedMlxServe = MlxServeManagedRuntime(
                memoryGovernor: readyGov,
                allowUngovernedForTesting: false,
                restAfter: restAfter
            )
        }
        try Places.makeOwnerOnly(layout.bootFiles); try Guest.removeBootFiles(in: layout.bootFiles)
        installMemoryPressureMonitor()
        let mlx = self.managedMlxServe
        Task { [weak self] in
            await mlx.setStateObserver { [weak self] generation, snap in
                self?.applyManagedMlxState(generation: generation, snapshot: snap)
            }
            await mlx.setAdmissionPlanObserver { [weak self] plan in
                guard let self else { return false }
                return await self.executeAdmissionPlan(plan, excludingManagedMlxServe: true)
            }
        }
    }

    public func registerWorkLeasePreemptionHandler(
        for kind: WorkLeaseKind,
        handler: @escaping @MainActor @Sendable (UInt64) async -> Bool
    ) {
        workLeasePreemptionHandlers[kind] = handler
    }

    public func registerAuxiliaryEvictionHandler(
        for kind: String,
        handler: @escaping @MainActor @Sendable () async -> Bool
    ) {
        auxiliaryEvictionHandlers[kind] = handler
    }

    private func restoreUnconfirmedEvictions(
        heavy: [MlxServeManagedRuntime.EvictedModelReservation],
        auxiliaries: [MlxServeManagedRuntime.EvictedAuxiliaryReservation]
    ) {
        guard let gov = memoryGovernor, (!heavy.isEmpty || !auxiliaries.isEmpty) else { return }
        struct RestoreReq: Encodable {
            let heavy: [MlxServeManagedRuntime.EvictedModelReservation]
            let auxiliaries: [MlxServeManagedRuntime.EvictedAuxiliaryReservation]
        }
        let _: [String: Bool]? = try? gov.call("restore_unconfirmed_evictions", params: RestoreReq(heavy: heavy, auxiliaries: auxiliaries))
    }

    /// Unified admission-plan executor shared by Heavy, Work, and Auxiliary paths.
    /// Executes and confirms every planned model unload, auxiliary unload, and work preemption;
    /// retains conservative accounting in MemoryGovernor for any unconfirmed unload.
    ///
    /// Pass `excludingManagedMlxServe: true` when called on behalf of `MlxServeManagedRuntime.start()`
    /// (which executes inside `pendingStart.task` and already ran `stopActiveProcess()` before
    /// `acquire_heavy`), avoiding a self-deadlock on `managedMlxServe.stop()`.
    internal func executeAdmissionPlan(
        _ plan: MlxServeManagedRuntime.AdmissionEvictionPlan,
        excludingManagedMlxServe: Bool = false
    ) async -> Bool {
        guard !plan.isEmpty else { return true }
        var unconfirmedHeavy: [MlxServeManagedRuntime.EvictedModelReservation] = []
        for model in plan.evictModels {
            guard !Task.isCancelled else {
                unconfirmedHeavy.append(model)
                continue
            }
            switch model.kind {
            case "localChat":
                let evictedId = model.modelId
                if !excludingManagedMlxServe {
                    let activeId: String?
                    if let snapId = managedMlxSnapshot?.modelID {
                        activeId = snapId
                    } else {
                        activeId = await managedMlxServe.activeModelID
                    }
                    let pendingId = await managedMlxServe.pendingModelID
                    let mlxMatches = evictedId.isEmpty
                        || activeId == evictedId
                        || pendingId == evictedId
                    let mlxNeedsStop: Bool
                    if !mlxMatches {
                        mlxNeedsStop = false
                    } else if managedMlxSnapshot != nil {
                        mlxNeedsStop = true
                    } else {
                        mlxNeedsStop = await managedMlxServe.isActiveOrStarting
                    }
                    if mlxNeedsStop {
                        await managedMlxServe.stop()
                        clearManagedMlxSnapshotLocally()
                    }
                }
                if let currentLocal = local, evictedId.isEmpty || currentLocal.model == evictedId {
                    endLocal(.interrupted)
                }
                await localEnding?.value
                let localStillMatches = local.map { evictedId.isEmpty || $0.model == evictedId } ?? false
                let mlxStillMatches: Bool
                if excludingManagedMlxServe {
                    let activeId = await managedMlxServe.activeModelID
                    mlxStillMatches = activeId.map { evictedId.isEmpty || $0 == evictedId } ?? false
                } else {
                    let activeId: String?
                    if let snapId = managedMlxSnapshot?.modelID {
                        activeId = snapId
                    } else {
                        activeId = await managedMlxServe.activeModelID
                    }
                    let pendingId = await managedMlxServe.pendingModelID
                    mlxStillMatches = (activeId.map { evictedId.isEmpty || $0 == evictedId } ?? false)
                        || (pendingId.map { evictedId.isEmpty || $0 == evictedId } ?? false)
                }
                if localStillMatches || mlxStillMatches || Task.isCancelled {
                    unconfirmedHeavy.append(model)
                }
            case "rewriter":
                if let relay = stack.relay {
                    await relay.restNow()
                }
                if stack.worker != nil || Task.isCancelled {
                    unconfirmedHeavy.append(model)
                }
            default:
                unconfirmedHeavy.append(model)
            }
        }
        var unconfirmedAux: [MlxServeManagedRuntime.EvictedAuxiliaryReservation] = []
        for aux in plan.evictAuxiliaries {
            guard !Task.isCancelled, let handler = auxiliaryEvictionHandlers[aux.kind] else {
                unconfirmedAux.append(aux)
                continue
            }
            let confirmed = await handler()
            if !confirmed || Task.isCancelled { unconfirmedAux.append(aux) }
        }
        let preemptOk = plan.preemptWorkLeases.isEmpty
            ? true
            : await preemptWorkLeasesAndAwaitConfirmation(plan.preemptWorkLeases)
        if !unconfirmedHeavy.isEmpty || !unconfirmedAux.isEmpty {
            restoreUnconfirmedEvictions(heavy: unconfirmedHeavy, auxiliaries: unconfirmedAux)
            return false
        }
        return preemptOk && !Task.isCancelled
    }

    private struct GovernorDeniedPayload: Decodable {
        let reason: String
        let awaitingWorkPreemption: [MlxServeManagedRuntime.WorkPreemptionTarget]?
        let evictModelReservations: [MlxServeManagedRuntime.EvictedModelReservation]?
        let evictAuxiliaryReservations: [MlxServeManagedRuntime.EvictedAuxiliaryReservation]?
        var pendingPlan: MlxServeManagedRuntime.AdmissionEvictionPlan {
            .init(evictModels: evictModelReservations ?? [], evictAuxiliaries: evictAuxiliaryReservations ?? [], preemptWorkLeases: awaitingWorkPreemption ?? [])
        }
    }

    private struct GovernorPlanPayload: Decodable {
        let leaseId: UInt64?
        let preemptWorkLeases: [String]?
        let evictModelReservations: [MlxServeManagedRuntime.EvictedModelReservation]?
        let evictAuxiliaryReservations: [MlxServeManagedRuntime.EvictedAuxiliaryReservation]?
        let preemptWorkLeaseTokens: [MlxServeManagedRuntime.WorkPreemptionTarget]?
        var evictionPlan: MlxServeManagedRuntime.AdmissionEvictionPlan {
            .init(evictModels: evictModelReservations ?? [], evictAuxiliaries: evictAuxiliaryReservations ?? [], preemptWorkLeases: preemptWorkLeaseTokens ?? [])
        }
    }

    public func acquireWorkLease(_ kind: WorkLeaseKind, estimatedBytes: UInt64, priority: String = "backgroundWork", preemptibility: String = "checkpointable") async -> WorkLeaseOutcome {
        switch memoryGovernorReadiness {
        case .ungovernedForTesting: return .acquired(leaseId: 0, preemptWorkLeases: [])
        case .unavailable(let reason): return .unavailable(reason: reason)
        case .ready: break
        }
        guard let gov = memoryGovernor else { return .unavailable(reason: "Memory coordinator handle is unavailable.") }
        struct Req: Encodable { let kind: String; let estimatedBytes: UInt64; let priority, preemptibility: String }
        struct Res: Decodable { let acquired: Bool; let leaseId: UInt64?; let plan: GovernorPlanPayload?; let denied: GovernorDeniedPayload? }
        let call: () throws -> Res = { try gov.call("try_acquire_work_lease", params: Req(kind: kind.rawValue, estimatedBytes: estimatedBytes, priority: priority, preemptibility: preemptibility)) }
        do {
            var res = try call()
            if !res.acquired, let d = res.denied, !(d.awaitingWorkPreemption ?? []).isEmpty {
                guard await executeAdmissionPlan(d.pendingPlan) else { return .denied(reason: "Required unload or background shutdown was not confirmed before starting \(kind.rawValue).") }
                res = try call()
            }
            if res.acquired {
                guard let leaseId = res.leaseId ?? res.plan?.leaseId, leaseId > 0 else { return .unavailable(reason: "Memory coordinator returned an invalid lease token.") }
                if let post = res.plan?.evictionPlan, !post.isEmpty, !(await executeAdmissionPlan(post)) {
                    _ = releaseWorkLease(kind, leaseId: leaseId)
                    return .denied(reason: "Required memory eviction could not be confirmed before starting \(kind.rawValue).")
                }
                return .acquired(leaseId: leaseId, preemptWorkLeases: res.plan?.preemptWorkLeases ?? [])
            }
            return .denied(reason: res.denied?.reason ?? "Another GPU-serving workload or memory budget limit is active on this Mac.")
        } catch {
            return .unavailable(reason: "Memory coordinator RPC failed: \(error.localizedDescription)")
        }
    }

    @discardableResult
    public func releaseWorkLease(_ kind: WorkLeaseKind, leaseId: UInt64? = nil) -> Bool {
        guard let gov = memoryGovernor else { return false }
        struct Req: Encodable { let kind: String; let leaseId: UInt64? }; struct Res: Decodable { let released: Bool }
        return (try? gov.call("release_work_lease", params: Req(kind: kind.rawValue, leaseId: leaseId)) as Res)?.released ?? false
    }

    @discardableResult
    public func abortWorkLeasePreemption(_ kind: WorkLeaseKind, leaseId: UInt64? = nil) -> Bool {
        guard let gov = memoryGovernor else { return false }
        struct Req: Encodable { let kind: String; let leaseId: UInt64? }; struct Res: Decodable { let aborted: Bool }
        return (try? gov.call("abort_work_lease_preemption", params: Req(kind: kind.rawValue, leaseId: leaseId)) as Res)?.aborted ?? false
    }

    @discardableResult
    public func tryAcquireAuxiliary(kind: String, estimatedBytes: UInt64, priority: String = "foregroundUser") async -> WorkLeaseOutcome {
        switch memoryGovernorReadiness {
        case .ungovernedForTesting: return .acquired(leaseId: 0, preemptWorkLeases: [])
        case .unavailable(let reason): return .unavailable(reason: reason)
        case .ready: break
        }
        guard let gov = memoryGovernor else { return .unavailable(reason: "Memory coordinator handle is unavailable.") }
        struct Req: Encodable { let kind: String; let estimatedBytes: UInt64; let priority: String }
        struct Res: Decodable {
            let acquired: Bool; let preemptWorkLeases: [String]?
            let evictModelReservations: [MlxServeManagedRuntime.EvictedModelReservation]?
            let evictAuxiliaryReservations: [MlxServeManagedRuntime.EvictedAuxiliaryReservation]?
            let preemptWorkLeaseTokens: [MlxServeManagedRuntime.WorkPreemptionTarget]?
            let denied: GovernorDeniedPayload?
        }
        let call: () throws -> Res = { try gov.call("acquire_auxiliary", params: Req(kind: kind, estimatedBytes: estimatedBytes, priority: priority)) }
        do {
            var res = try call()
            if !res.acquired, let d = res.denied, !(d.awaitingWorkPreemption ?? []).isEmpty {
                guard await executeAdmissionPlan(d.pendingPlan) else { return .denied(reason: "Required unload or background shutdown was not confirmed for \(kind).") }
                res = try call()
            }
            if res.acquired {
                let post = MlxServeManagedRuntime.AdmissionEvictionPlan(evictModels: res.evictModelReservations ?? [], evictAuxiliaries: res.evictAuxiliaryReservations ?? [], preemptWorkLeases: res.preemptWorkLeaseTokens ?? [])
                if !post.isEmpty, !(await executeAdmissionPlan(post)) {
                    _ = releaseAuxiliary(kind: kind)
                    return .denied(reason: "Required memory eviction could not be confirmed for auxiliary \(kind).")
                }
                return .acquired(leaseId: 0, preemptWorkLeases: res.preemptWorkLeases ?? [])
            }
            return .denied(reason: res.denied?.reason ?? "Insufficient unified memory for auxiliary runtime \(kind).")
        } catch {
            return .unavailable(reason: "Memory coordinator RPC failed for auxiliary \(kind): \(error.localizedDescription)")
        }
    }

    @discardableResult
    public func releaseAuxiliary(kind: String) -> Bool {
        guard let gov = memoryGovernor else { return false }
        struct Req: Encodable { let kind: String }; struct Res: Decodable { let evictImmediately: Bool }
        return (try? gov.call("release_auxiliary", params: Req(kind: kind)) as Res)?.evictImmediately ?? false
    }

    /// Requests confirmed shutdown from every preempted background work runtime without holding
    /// any governor lock across asynchronous waits. Fails closed on missing handlers, stop failure,
    /// timeout, or task cancellation while preserving unconfirmed reservations in MemoryGovernor.
    internal func preemptWorkLeasesAndAwaitConfirmation(
        _ targets: [MlxServeManagedRuntime.WorkPreemptionTarget]
    ) async -> Bool {
        guard !targets.isEmpty else { return false }
        var allConfirmed = true
        for target in targets {
            guard !Task.isCancelled,
                  let kind = WorkLeaseKind(rawValue: target.kind),
                  let handler = workLeasePreemptionHandlers[kind] else {
                allConfirmed = false
                break
            }
            logger.notice("MemoryGovernor awaiting confirmed shutdown of \(target.kind, privacy: .public) (lease \(target.leaseId))")
            let confirmed = await handler(target.leaseId)
            if !confirmed || Task.isCancelled {
                allConfirmed = false
                break
            }
        }
        if !allConfirmed {
            for target in targets {
                if let kind = WorkLeaseKind(rawValue: target.kind) {
                    _ = abortWorkLeasePreemption(kind, leaseId: target.leaseId)
                }
            }
        }
        return allConfirmed
    }

    private func acquireHeavyForegroundLease(
        modelId: String,
        estimatedBytes: UInt64
    ) async throws(AnswerStop) -> UInt64? {
        switch memoryGovernorReadiness {
        case .ungovernedForTesting: return nil
        case .unavailable(let reason):
            problem = "Memory coordinator unavailable: \(reason)"
            logger.error("MemoryGovernor unavailable; refusing localChat load for \(modelId, privacy: .public): \(reason, privacy: .public)")
            throw .failed(.workerUnavailable)
        case .ready: break
        }
        guard let gov = memoryGovernor else {
            problem = "Memory coordinator unavailable."
            throw .failed(.workerUnavailable)
        }
        struct AcqReq: Encodable { let kind, modelId: String; let estimatedBytes: UInt64 }
        struct AcqRes: Decodable {
            let leaseId: UInt64?
            let blockedByInFlight: String?
            let awaitingWorkPreemption: Bool?
            let evictModelReservations: [MlxServeManagedRuntime.EvictedModelReservation]?
            let evictAuxiliaryReservations: [MlxServeManagedRuntime.EvictedAuxiliaryReservation]?
            let preemptWorkLeaseTokens: [MlxServeManagedRuntime.WorkPreemptionTarget]?
        }
        func callAcquire() throws(AnswerStop) -> AcqRes {
            do { return try gov.call("acquire_heavy", params: AcqReq(kind: "localChat", modelId: modelId, estimatedBytes: estimatedBytes)) }
            catch {
                problem = "Memory coordinator unavailable: \(error.localizedDescription)"
                logger.error("MemoryGovernor acquire_heavy RPC failed: \(error.localizedDescription, privacy: .public)")
                throw .failed(.workerUnavailable)
            }
        }
        var plan = try callAcquire()
        if plan.awaitingWorkPreemption == true {
            let pending = MlxServeManagedRuntime.AdmissionEvictionPlan(
                evictModels: plan.evictModelReservations ?? [],
                evictAuxiliaries: plan.evictAuxiliaryReservations ?? [],
                preemptWorkLeases: plan.preemptWorkLeaseTokens ?? []
            )
            let confirmed = await executeAdmissionPlan(pending)
            if Task.isCancelled { throw .stopped }
            if !confirmed {
                problem = "Insufficient unified memory: background workload or required unload did not confirm shutdown."
                throw .failed(.workerUnavailable)
            }
            plan = try callAcquire()
        }
        if plan.awaitingWorkPreemption == true || plan.blockedByInFlight != nil {
            let blocker = plan.blockedByInFlight ?? "active workload"
            problem = "Insufficient unified memory: \(blocker) is currently occupying the budget."
            throw .failed(.workerUnavailable)
        }
        guard let leaseId = plan.leaseId, leaseId > 0 else {
            problem = "Memory coordinator returned an invalid lease token."
            throw .failed(.workerUnavailable)
        }
        let postEvictions = MlxServeManagedRuntime.AdmissionEvictionPlan(
            evictModels: plan.evictModelReservations ?? [],
            evictAuxiliaries: plan.evictAuxiliaryReservations ?? [],
            preemptWorkLeases: plan.preemptWorkLeaseTokens ?? []
        )
        if !postEvictions.isEmpty, !(await executeAdmissionPlan(postEvictions)) {
            struct RelReq: Encodable { let kind, modelId: String; let leaseId: UInt64 }
            let _: [String: Bool]? = try? gov.call("release_heavy", params: RelReq(kind: "localChat", modelId: modelId, leaseId: leaseId))
            if Task.isCancelled { throw .stopped }
            problem = "Insufficient unified memory: required model or auxiliary unload could not be confirmed."
            throw .failed(.workerUnavailable)
        }
        return leaseId
    }

    internal func applyManagedMlxState(generation: UInt64, snapshot: MlxServeManagedRuntime.RuntimeSnapshot?) {
        guard generation > managedMlxStateGeneration else { return }
        managedMlxStateGeneration = generation
        managedMlxSnapshot = snapshot
    }

    private func clearManagedMlxSnapshotLocally() {
        managedMlxStateGeneration = managedMlxServe.bumpStateGeneration()
        managedMlxSnapshot = nil
    }

    /// Returns a binding refusal message when the user explicitly chose Managed `mlx-serve`
    /// for a built-in `.vmlx` model whose runtime prerequisites are not met (never silently switches).
    public func managedMlxServeBlockReason(
        for model: Manifest.Model,
        lora: Manifest.Model.Adapter? = nil,
        supportsPlatform: Bool = MacHardwareProfile.supportsManagedMlxServe
    ) -> String? {
        guard model.engine == .vmlx, preferredMlxEngine() == .managedMlxServe else { return nil }
        if !supportsPlatform {
            return "Managed mlx-serve requires Apple Silicon and macOS 26.2 or later. Switch MLX engine back to vmlx-worker."
        }
        if lora != nil {
            return "Managed mlx-serve does not mount built-in Unfiltered LoRA adapters. Turn off Unfiltered or switch MLX engine to vmlx-worker."
        }
        guard manifest.pack(.mlxServe) != nil else {
            return "This Cloak build does not include a signed mlx-serve runtime pack. Switch MLX engine to vmlx-worker."
        }
        if !runtimePacks.state(for: .mlxServe).isReady {
            return "Install or update the SHA-256-verified mlx-serve runtime pack in Local Models, or switch MLX engine to vmlx-worker."
        }
        return nil
    }

    public func usesManagedMlxServe(for model: Manifest.Model, lora: Manifest.Model.Adapter? = nil) -> Bool {
        model.engine == .vmlx && preferredMlxEngine() == .managedMlxServe && managedMlxServeBlockReason(for: model, lora: lora) == nil
    }

    public func unloadLocalModels() {
        endLocal(.interrupted)
        clearManagedMlxSnapshotLocally()
        let mlx = managedMlxServe
        Task { await mlx.stop() }
        if let relay = stack.relay { Task { await relay.restNow() } }
        shredEncryptedKVCache()
        logger.notice("unloaded resident local model worker(s) to free unified memory")
    }

    private func installMemoryPressureMonitor() {
        let source = DispatchSource.makeMemoryPressureSource(eventMask: [.warning, .critical], queue: .main)
        source.setEventHandler { [weak self] in
            let flags = source.data
            MainActor.assumeIsolated {
                guard let self, let loaded = self.loadedLocalModel else { return }
                let critical = flags.contains(.critical)
                if critical || (flags.contains(.warning) && loaded.estimatedMemoryBytes >= (4 << 30)) {
                    self.logger.notice("macOS memory pressure (\(critical ? "critical" : "warning", privacy: .public)): unloading \(loaded.label, privacy: .public)")
                    self.lastMemoryPressureUnload = .now; self.unloadLocalModels()
                }
            }
        }
        source.resume(); memoryPressureSource = source
    }

    public func stopDirectSender() { Task { await directSender.stop() } }

    @discardableResult
    public func send(_ event: Phase.Event) -> Refusal? {
        switch event {
        case .start, .resume, .restart, .verify:
            if !allowStart() {
                logger.notice("refused \(String(describing: event), privacy: .public): security profile is Local only")
                return .localOnly
            }
        default: break
        }
        guard var next = phase.after(event) else { return phase.refusal(of: event) }
        let previous = phase
        if next == .running, !allowStart() {
            logger.notice("diverted prepared -> stopping(.paused): security profile became Local only during prepare")
            return send(.pause)
        }
        if case .stopping(.restart) = previous, event == .stopped, !allowStart() {
            logger.notice("diverted stopping(.restart) -> paused: security profile became Local only during restart")
            next = .paused
        }
        phase = next
        logger.notice("\(String(describing: previous), privacy: .public) --\(String(describing: event), privacy: .public)--> \(String(describing: next), privacy: .public)")
        switch (previous, next) {
        case (.preparing, .preparing), (.stopping, .stopping): break
        case (_, .preparing): problem = nil; commands = []; startStep = .checking; preparation = Task { await prepare() }
        case (_, .stopping): startStep = nil; shutDown()
        case (_, .running): startStep = nil; syncCover()
        default: break
        }
        return nil
    }

    public func quit(then done: @escaping () -> Void) { quitting = done; send(.quit) }
    public func settled() async -> Phase { for await phase in Observations({ self.phase }) where phase.isSettled { return phase }; return phase }

    public var coverSessionState: CoverTraffic.SessionState { coverTraffic.sessionState }
    public var coverSessionStats: (bytes: Int, maxBytes: Int, requests: Int, maxRequests: Int, failures: Int) {
        (coverTraffic.sessionBytes, coverTraffic.maxBytesPerSession, coverTraffic.sessionRequests, coverTraffic.maxRequestsPerSession, coverTraffic.sessionFailures)
    }
    public func setCoverSessionCap(megabytes: Int) {
        coverTraffic.setSessionLimits(maxBytes: max(megabytes, 1) * 1024 * 1024, maxRequests: coverTraffic.maxRequestsPerSession)
        syncCover()
    }
    @discardableResult
    public func endProtectedCoverSession() -> Bool {
        guard !isParanoidModeLocked() else { return false }
        coverTraffic.endProtectedSession()
        cover = false
        return true
    }
    public func restartProtectedCoverSession() {
        if coverTraffic.sessionState == .stoppedSessionEnded { coverTraffic.stop(nextState: .off) }
        syncCover()
    }

    public func syncCover() {
        guard phase == .running, let socket = torSocket else {
            coverTraffic.stop(nextState: .pausedTorDown)
            cover = nil
            return
        }
        if coverTraffic.sessionState == .stoppedSessionEnded {
            if isParanoidModeLocked() {
                coverTraffic.stop(nextState: .off)
            } else {
                cover = false
                return
            }
        }
        let on = wantsCover() || isParanoidModeLocked()
        if on { coverTraffic.start(torSocket: socket) } else { coverTraffic.stop(nextState: .off) }
        cover = on && coverTraffic.sessionState == .active
    }

    public static func followCover(changed: @escaping @MainActor () -> Bool, underWay: @escaping @MainActor () -> Bool, restart: @escaping @MainActor () -> Void) async {
        for await due in Observations({ changed() && !underWay() }) where due { restart() }
    }

    public func handle(_ request: Request) async -> Response {
        let event: Phase.Event
        switch request.command {
        case .status: return Response(refusal: nil, status: status)
        case .doctor: return Response(refusal: nil, status: status, findings: await Checks.run(manifest, layout, hardware: hardware, for: .doctor).map(\.0))
        case .start: event = .start; case .resume: event = .resume; case .pause: event = .pause; case .stop: event = .stop; case .verify: event = .verify
        }
        if let refusal = send(event) { return Response(refusal: refusal, status: status) }
        _ = await settled()
        return Response(refusal: nil, status: status)
    }

    public func rewrite(_ texts: [String]) async throws(RewriteStop) -> [String] {
        let relay: Relay
        if case .running = phase, let r = stack.relay { relay = r }
        else {
            _ = await settled(); guard !Task.isCancelled else { throw .cancelled }
            relay = (phase == .running ? stack.relay : nil) ?? openLocal(manifest.rewordingModel, lora: nil).0
        }
        let started = ContinuousClock.now
        do {
            let out = try await Rewrite.run(texts, model: manifest.model, relay: relay, deadline: Rewrite.deadline(characters: Rewrite.characters(texts)))
            logger.info("rewrite reworded in \(started.duration(to: .now), privacy: .public)"); return out
        } catch {
            logger.info("rewrite \(String(describing: error), privacy: .public) after \(started.duration(to: .now), privacy: .public)"); throw error
        }
    }

    public func details(for draft: String) async throws(RewriteStop) -> [Detail] {
        guard case .running = phase, let relay = stack.relay else { throw .stopped }
        let started = ContinuousClock.now
        do {
            let out = try await Details.run(draft, model: manifest.model, relay: relay, deadline: Details.deadline)
            logger.info("details answered in \(started.duration(to: .now), privacy: .public)"); return out
        } catch {
            logger.info("details \(String(describing: error), privacy: .public) after \(started.duration(to: .now), privacy: .public)"); throw error
        }
    }

    public var activeManagedMlxEndpoint: (modelID: String, baseURL: URL)? {
        guard let snap = managedMlxSnapshot, !snap.isLoading, let baseURL = snap.baseURL else { return nil }
        return (snap.modelID, baseURL)
    }

    /// Starts an already-downloaded verified Cloak MLX model inside Seatbelt-confined `mlx-serve`
    /// so Work modules (Antseed Colony / Seller) can reuse local weights with zero duplicate download.
    public func startManagedMlxForWork(modelID: String) async throws -> (modelID: String, baseURL: URL) {
        guard let model = manifest.answerModels.first(where: { $0.name == modelID }) else {
            throw MlxServeManagedError.spawnFailed("Model '\(modelID)' is not in Cloak's local manifest.")
        }
        if let reason = managedMlxServeBlockReason(for: model, lora: nil) {
            throw MlxServeManagedError.spawnFailed(reason)
        }
        for case (_, let failure?) in [
            manifest.answerCheck(model, hardware: hardware),
            Checks.modelCheck(model, in: layout.model(model)),
        ] {
            throw MlxServeManagedError.spawnFailed(failure.detail)
        }
        if local != nil { endLocal(.interrupted) }
        await localEnding?.value
        await stack.relay?.restNow()
        let target = try await managedMlxServe.ensureRunning(
            manifest: manifest,
            layout: layout,
            modelPath: layout.model(model),
            modelID: model.name,
            estimatedBytes: model.memory
        )
        return (target.servedModelID, target.baseURL)
    }

    public nonisolated func isModelInstalled(_ model: Manifest.Model) -> Bool {
        Checks.modelCheck(model, in: layout.model(model)).1 == nil
    }

    public func isLocalModelLoading(_ model: Manifest.Model, lora: Manifest.Model.Adapter? = nil) -> Bool {
        if let snap = managedMlxSnapshot, snap.isLoading, snap.modelID == model.name, lora == nil { return true }
        return localWorker == .loading && local?.model == model.name && local?.lora == lora?.name
    }

    public func isLocalModelWarm(_ model: Manifest.Model, lora: Manifest.Model.Adapter? = nil) -> Bool {
        if usesManagedMlxServe(for: model, lora: lora) {
            return managedMlxSnapshot?.isLoading == false && managedMlxSnapshot?.modelID == model.name
        }
        if phase == .running && model.name == manifest.model && lora == nil { return !resting && stack.worker != nil }
        guard let local, local.model == model.name, local.lora == lora?.name, case .up = localWorker else { return false }
        return true
    }

    public func answer(
        _ messages: [LocalMessage], with model: Manifest.Model, lora: Manifest.Model.Adapter? = nil,
        reasoningEffort: LocalReasoningEffort? = nil, toolsJSON: String? = nil,
        onStage: (@Sendable (LocalAnswerStage) -> Void)? = nil, onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws(AnswerStop) -> LocalAnswer {
        if model.engine == .vmlx, preferredMlxEngine() == .managedMlxServe {
            return try await answerViaManagedMlxServe(
                messages, with: model, lora: lora,
                reasoningEffort: reasoningEffort, toolsJSON: toolsJSON,
                onStage: onStage, onPartial: onPartial
            )
        }
        guard let request = LocalLlama.request(messages, reasoningEffort: reasoningEffort, toolsJSON: toolsJSON) else { throw .tooLong }
        _ = await settled(); guard !Task.isCancelled else { throw .stopped }
        let mlxNeedsStop: Bool
        if managedMlxSnapshot != nil {
            mlxNeedsStop = true
        } else {
            mlxNeedsStop = await managedMlxServe.isActiveOrStarting
        }
        if mlxNeedsStop {
            await managedMlxServe.stop()
            clearManagedMlxSnapshotLocally()
            guard !Task.isCancelled else { throw .stopped }
        }
        let acquiredLeaseId = try await acquireHeavyForegroundLease(
            modelId: model.name,
            estimatedBytes: model.memory
        )
        defer {
            if let leaseId = acquiredLeaseId, let gov = memoryGovernor {
                struct RelReq: Encodable {
                    let kind, modelId: String
                    let leaseId: UInt64
                }
                let _: [String: Bool]? = try? gov.call(
                    "release_heavy",
                    params: RelReq(kind: "localChat", modelId: model.name, leaseId: leaseId)
                )
            }
        }
        guard !Task.isCancelled else { throw .stopped }
        let (relay, ending): (Relay, Ending?) = (phase == .running && model.name == manifest.model && lora == nil)
            ? stack.relay.map { ($0, nil) } ?? openLocal(model, lora: lora)
            : openLocal(model, lora: lora)
        let activeSpecMode = effectiveSpecMode(for: model)
        let started = ContinuousClock.now
        struct DecodeTiming {
            var wokeCold = false
            var firstTokenAt: ContinuousClock.Instant?
        }
        let timing = OSAllocatedUnfairLock(initialState: DecodeTiming())
        let forward: (@Sendable (Data) -> Void)? = onPartial.map { h in
            { @Sendable (chunk: Data) in
                let t = String(decoding: chunk, as: UTF8.self)
                if !t.isEmpty {
                    timing.withLock { st in
                        if st.firstTokenAt == nil { st.firstTokenAt = .now }
                    }
                    h(t)
                }
            }
        }
        let onWaking: @Sendable () -> Void = {
            timing.withLock { $0.wokeCold = true }
            onStage?(.startingModel)
        }
        let raw = await relay.answer(
            to: request, as: .conversation,
            onWaking: onWaking,
            onReady: onStage.map { h in { @Sendable in h(.answering) } }, onPartial: forward)
        do throws(AnswerStop) {
            let reply = try Self.reply(of: raw, cancelled: Task.isCancelled, ending: ending)
            let elapsed = started.duration(to: .now)
            logger.info("Local Llama answered in \(elapsed, privacy: .public)")
            let snap = timing.withLock { $0 }
            let totalChars = reply.text.count + (reply.thinking?.count ?? 0)
            let estTokens = totalChars / 4
            if !snap.wokeCold, let firstAt = snap.firstTokenAt, estTokens >= 32 {
                let decodeElapsed = firstAt.duration(to: .now)
                let secs = Double(decodeElapsed.components.seconds) + Double(decodeElapsed.components.attoseconds) / 1e18
                if secs > 0.1 {
                    let tps = Double(estTokens) / secs
                    if tps.isFinite && tps > 0 {
                        let dataDir = layout.support.path
                        let modelName = model.name
                        let engineBuild = "\(model.engine.rawValue)-\(manifest.build)"
                        let hwID = MacHardwareProfile.current.brandString
                        let isBaseline = activeSpecMode == LocalSpeculativeStrategy.off.rawValue
                        Task.detached(priority: .utility) { [weak self] in
                            let rec = try? CloakFFI.recordSpecLaunchCache(
                                dataDir: dataDir,
                                modelID: modelName,
                                engineBuild: engineBuild,
                                hardwareID: hwID,
                                measuredTps: tps,
                                isBaseline: isBaseline
                            )
                            if rec?.rolledBackNow == true {
                                await MainActor.run {
                                    guard let self else { return }
                                    let k = self.specCacheKey(modelName: modelName, engineBuild: engineBuild, hardwareID: hwID)
                                    self.rolledBackSpecKeys.insert(k)
                                    self.logger.notice("Auto-rolled back speculative decoding for \(modelName, privacy: .public)")
                                    self.unloadLocalModels()
                                }
                            }
                        }
                    }
                }
            }
            return reply
        } catch {
            logger.info("Local Llama \(String(describing: error), privacy: .public) after \(started.duration(to: .now), privacy: .public)"); throw error
        }
    }

    private func answerViaManagedMlxServe(
        _ messages: [LocalMessage], with model: Manifest.Model, lora: Manifest.Model.Adapter?,
        reasoningEffort: LocalReasoningEffort?, toolsJSON: String?,
        onStage: (@Sendable (LocalAnswerStage) -> Void)?, onPartial: (@Sendable (String) -> Void)?
    ) async throws(AnswerStop) -> LocalAnswer {
        if let reason = managedMlxServeBlockReason(for: model, lora: lora) {
            logger.warning("Managed mlx-serve preflight blocked: \(reason, privacy: .public)")
            throw .failed(.workerUnavailable)
        }
        _ = await settled(); guard !Task.isCancelled else { throw .stopped }
        for case (_, let failure?) in [manifest.answerCheck(model, hardware: hardware), Checks.modelCheck(model, in: layout.model(model))] {
            logger.error("Managed mlx-serve check failed: \(failure.detail, privacy: .public)")
            throw .failed(failure.reason)
        }
        // Strict mutual exclusion: drain any resident vmlx/llama worker & rest rewriter before
        // acquiring unified memory for Seatbelt-confined mlx-serve.
        if local != nil { endLocal(.interrupted) }
        await localEnding?.value
        await stack.relay?.restNow()
        guard !Task.isCancelled else { throw .stopped }

        let started = ContinuousClock.now
        if managedMlxSnapshot?.modelID != model.name || managedMlxSnapshot?.isLoading != false {
            onStage?(.startingModel)
        }
        do {
            let reply = try await managedMlxServe.answer(
                messages,
                manifest: manifest,
                layout: layout,
                modelPath: layout.model(model),
                modelID: model.name,
                estimatedBytes: model.memory,
                reasoningEffort: reasoningEffort,
                toolsJSON: toolsJSON,
                onStage: onStage,
                onPartial: onPartial
            )
            logger.info("Managed mlx-serve answered in \(started.duration(to: .now), privacy: .public)")
            return reply
        } catch is CancellationError {
            throw .stopped
        } catch MlxServeManagedError.requestTooLong {
            throw .tooLong
        } catch let ffi as CloakFFIError where ffi.code == "local_thinking_limit" {
            throw .thinkingLimit
        } catch let ffi as CloakFFIError where ffi.code == "local_empty_reply" {
            throw .emptyAnswer
        } catch {
            logger.error("Managed mlx-serve failed: \(String(describing: error), privacy: .public)")
            throw .failed(.workerUnavailable)
        }
    }

    internal static func reply(of answer: Data?, cancelled: Bool, ending: Ending?) throws(AnswerStop) -> LocalAnswer {
        if let answer, answer.prefix(2) == Data([0, 200]), let reply = LocalLlama.answer(answer.dropFirst(2)) { return reply }
        if cancelled { throw .stopped }
        if let stop = ending?.recorded { throw stop }
        guard let answer, answer.count >= 2 else { throw ending == nil ? .interrupted : .failed(.workerStopped) }
        switch UInt16(answer[answer.startIndex]) << 8 | UInt16(answer[answer.startIndex + 1]) {
        case LocalLlama.tooLongStatus: throw .tooLong
        case LocalLlama.thinkingLimitStatus: throw .thinkingLimit
        case Rewrite.cancelledStatus: throw .interrupted
        default: throw .failed(.workerStopped)
        }
    }

    private func openLocal(_ model: Manifest.Model, lora: Manifest.Model.Adapter?) -> (Relay, Ending?) {
        if let local { if local.model == model.name, local.lora == lora?.name { return (local.relay, local.ending) }; endLocal(.interrupted) }
        let ending = Ending(), (changes, change) = AsyncStream.makeStream(of: LocalChange.self), rewriterRelay = stack.relay
        let initialSpecMode = effectiveSpecMode(for: model)
        let engineBuild = "\(model.engine.rawValue)-\(manifest.build)"
        let hwID = MacHardwareProfile.current.brandString
        let start: @Sendable () async throws -> WorkerChannel = {
            [before = localEnding, manifest, layout, runtimePacks, hardware, logger, rewriterRelay, initialSpecMode, engineBuild, hwID] in
            change.yield(.loading); await before?.value; await rewriterRelay?.restNow()
            var specMode = initialSpecMode
            if specMode != LocalSpeculativeStrategy.off.rawValue,
               let entries = try? CloakFFI.listSpecLaunchCache(dataDir: layout.support.path),
               entries.contains(where: {
                   $0.key.modelSha256 == model.name && $0.key.engineBuild == engineBuild && $0.key.hardwareId == hwID && $0.rolledBack
               })
            {
                specMode = LocalSpeculativeStrategy.off.rawValue
            }
            do {
                var checks = [manifest.answerCheck(model, hardware: hardware), Checks.modelCheck(model, in: layout.model(model))]
                if let lora {
                    let ok = Checks.isInPlace(lora.file, in: layout.adapter(lora)), d = "\(layout.adapterFile(lora).path): \(ok ? "in place" : "missing or incomplete")"
                    checks.append((Finding(name: "adapter", passed: ok, detail: d), ok ? nil : Failure(.modelMissing, d)))
                }
                for case (_, let failure?) in checks { throw failure }
                let executable: URL; var args = ["--name", model.name, "--dir", layout.model(model).path]; var env: [String: String]?
                switch model.engine {
                case .llama:
                    try await Self.placePins([(.worker, layout.worker, 0o755)], missingMessage: "worker: not pinned in manifest", manifest: manifest, layout: layout)
                    var llamaEnv = Self.llamaMetalEnvironment()
                    llamaEnv["CLOAK_LOCAL_SPEC_MODE"] = specMode
                    env = llamaEnv
                    executable = layout.worker; if let lora { args += ["--lora", layout.adapterFile(lora).path] }
                case .vmlx:
                    try await runtimePacks.ensureInstalled(.vmlx)
                    try await Self.placePins([(.vmlxMetallib, layout.vmlxMetallib, 0o644), (.vmlxWorker, layout.vmlxWorker, 0o755)], missingMessage: "vmlx_worker: not bundled in this build", manifest: manifest, layout: layout)
                    env = ["CLOAK_LOCAL_SPEC_MODE": specMode]
                    executable = layout.vmlxWorker
                case .nano:
                    try await Self.placePins([(.nanoPreset, layout.nanoPreset, 0o644), (.nanoEngine, layout.nanoEngine, 0o755), (.nanoWorker, layout.nanoWorker, 0o755)], missingMessage: "nano_worker: not bundled in this build", manifest: manifest, layout: layout)
                    executable = layout.nanoWorker
                }
                try Task.checkCancellation()
                do { return try await WorkerChannel.start(executable: executable, arguments: args, environment: env) }
                catch is CancellationError { throw CancellationError() } catch { throw Self.cannotStart(error) }
            } catch let failure as Failure {
                logger.error("Local Llama: \(failure.reason.rawValue, privacy: .public): \(failure.detail, privacy: .public)")
                ending.record(.failed(failure.reason)); throw failure
            }
        }
        let relay = Relay(resting: .init(after: restAfter, start: start, changed: { change.yield(.relay($0)) }))
        let localID = UUID()
        let follower = Task { for await c in changes { guard !Task.isCancelled else { return }; followLocal(id: localID, change: c) } }
        local = Local(id: localID, model: model.name, lora: lora?.name, relay: relay, ending: ending, follower: follower)
        return (relay, ending)
    }

    private func followLocal(id: UUID, change: LocalChange) {
        // SM-1: Ignore stale teardown callbacks from a replaced local worker instance.
        guard local?.id == id else { return }
        switch change {
        case .loading: localWorker = .loading
        case .relay(.woke(let w)): logger.info("a worker is ready for Local chats"); localWorker = .up(w.processIdentifier)
        case .relay(.rested): logger.info("the worker for Local chats rested"); localWorker = .none
        case .relay(.cannotWake): endLocal()
        case .relay(.exited(let end)): logger.error("the worker for Local chats ended (\(String(describing: end), privacy: .public))"); endLocal()
        }
    }

    private func endLocal(_ reason: AnswerStop? = nil) {
        guard let local else { return }
        self.local = nil; localWorker = .none; if let reason { local.ending.record(reason) }; local.follower.cancel()
        if let gov = memoryGovernor {
            struct BeginReq: Encodable { let kind, modelId: String }
            let _: [String: Bool]? = try? gov.call("begin_cancel", params: BeginReq(kind: "localChat", modelId: local.model))
        }
        localEnding = Task { [before = localEnding, relay = local.relay, gov = memoryGovernor, modelName = local.model] in
            await before?.value
            await relay.finish()
            if let gov {
                struct AdvReq: Encodable { let kind, modelId, phase: String }
                let _: [String: Bool]? = try? gov.call("advance_cancel_phase", params: AdvReq(kind: "localChat", modelId: modelName, phase: "computeQuiescent"))
            }
        }
    }

    private func requireDirectAllowed() throws {
        guard allowStart(), allowDirectCloud() else { throw Sender.Failure(description: "Direct cloud traffic is blocked by the current security profile") }
    }
    private func streamGuest(_ request: Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error> {
        guard case .running = phase, let guest = stack.guest else { throw Sender.Failure(description: "Cloak is not running") }
        return Sender.stream(try await guest.connect(to: Sender.port), request: request)
    }
    private func streamDirect(_ request: Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error> {
        try requireDirectAllowed()
        let conn = try await directSender.connect()
        return Sender.stream(conn.fd, authToken: conn.authToken, request: request)
    }

    public func exchange(request: @escaping @Sendable () throws -> Data, keep: @escaping @Sendable (Data) throws -> Void) async throws -> Data {
        guard case .running = phase, let guest = stack.guest else { throw Sender.Failure(description: "Cloak is not running") }
        let started = ContinuousClock.now
        defer { logger.info("sender exchange ended after \(started.duration(to: .now), privacy: .public)") }
        return try await Sender.exchange(try await guest.connect(to: Sender.port), request: request, keep: keep)
    }
    public func exchangeDirect(request: @escaping @Sendable () throws -> Data, keep: @escaping @Sendable (Data) throws -> Void) async throws -> Data {
        try requireDirectAllowed()
        let started = ContinuousClock.now
        defer { logger.info("direct sender exchange ended after \(started.duration(to: .now), privacy: .public)") }
        let conn = try await directSender.connect()
        return try await Sender.exchange(conn.fd, authToken: conn.authToken, request: request, keep: keep)
    }

    public func venice(_ request: Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error> { try await streamGuest(request) }
    public func veniceDirect(_ request: Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error> { try await streamDirect(request) }
    public func surplus(_ request: Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error> { try await streamGuest(request) }
    public func surplusDirect(_ request: Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error> { try await streamDirect(request) }

    public func pay(_ ask: Pay.Ask, _ payload: Data) async throws -> AsyncThrowingStream<Pay.Event, any Error> {
        guard case .running = phase, let guest = stack.guest else { throw Pay.Failure(description: "Cloak is not running") }
        return Pay.exchange(try await guest.connect(to: Pay.port), ask, payload)
    }
    public func run(_ request: Runner.Request) -> AsyncThrowingStream<Runner.Event, any Error> {
        guard case .running = phase, let guest = stack.guest else { return AgentTasks.refused(.notRunning) }
        guest.restoreFullMemory()
        return stack.tasks.run(request, environment: stack.environment, dataFolder: layout.support) { try await guest.connect(to: Runner.port) }
    }

    public var status: StatusDocument { manifest.status(of: phase, check: check, detail: detail) }
    public var torSocket: String? { phase == .running ? stack.tor?.socket : nil }
    public var torPID: pid_t? { stack.tor?.processIdentifier }
    public func memory() -> Memory { let r = Memory.read(guest: stack.guest != nil); lastMemory = r; return r }
    public func readMemory() async -> Memory { let r = await Memory.readAsync(guest: stack.guest != nil); lastMemory = r; return r }

    public var detail: String {
        var lines = [String]()
        let localSuffix = localWorker == .none ? "" : ", but for the worker, which runs for Local chats"
        switch phase {
        case .running:
            lines.append("Running: tor is up, the worker is up or resting, the guest opened its payment disk for the Anon Inference payer, the startup check sent a rewrite through the guest, the daemon and the worker, and the sender is ready for Private Cloud.")
            lines.append(cover == false ? "Cover traffic is off: toggles live on the host without restarting Cloak." : "Cover traffic runs live on the host over Tor (about three fetches a minute, each on a fresh Tor circuit) and toggles without restarting Cloak.")
        case .ready: lines.append("Ready: the startup check passed and everything has stopped again\(localSuffix).")
        case .paused: lines.append(localWorker == .none ? "Paused: nothing is running, and nothing starts by itself." : "Paused: only the worker is running, for Local chats, and nothing else starts by itself.")
        case .preparing: lines.append(startStep.map { "Starting: \($0.detail(cover: wantsCover()))" } ?? "Starting: checking the parts, then starting tor, the worker and the guest, which opens its payment disk, runs the startup check and then starts the sender and the payer.")
        case .stopping(.restart): lines.append("Restarting: stopping the guest, the worker and tor, in that order, then starting again.")
        case .stopping: lines.append("Stopping: the guest, the worker and tor, in that order.")
        case .needsAttention(let r): lines.append("Needs attention (\(r.rawValue)): everything has stopped\(localWorker == .none ? ", and" : " but the worker, which runs for Local chats, and") nothing is tried again until Start.")
        }
        if let problem { lines.append(problem) }; if let check { lines.append("Last check \(check.passed ? "passed" : "failed"): \(check.detail)") }
        if let tor = stack.tor { lines.append("tor: process \(tor.processIdentifier)") }
        if let w = stack.worker { lines.append("worker: process \(w.processIdentifier)") } else if resting { lines.append("worker: resting; the model is out of memory until the next request") }
        if case .loading = localWorker { lines.append("worker: loading the model for a Local chat") }
        else if case .up(let pid) = localWorker { lines.append("worker: process \(pid), for Local chats; it rests as a run's does") }
        if let lastMemory { lines.append(lastMemory.detail) }
        let m = manifest.rewordingModel; lines += ["release \(manifest.release), build \(manifest.build)", "model: \(m.name), \(m.label), in \(layout.model(m).path)"]
        return lines.joined(separator: "\n")
    }

    private func prepare() async {
        startStep = .checking; endLocal(.interrupted); await localEnding?.value
        do {
            var bootstrappedTor: Tor?
            let needsTorFirstLinuxVM: Bool
            if !allowDirectCloud(), manifest.pack(.linuxVM) != nil {
                needsTorFirstLinuxVM = !(await runtimePacks.isVerifiedOnDisk(.linuxVM))
            } else {
                needsTorFirstLinuxVM = false
            }
            try Task.checkCancellation()
            if needsTorFirstLinuxVM {
                // Slim release in Anon only: verify bundled Tor/libevent pins and bootstrap Tor first,
                // then download the linux_vm pack explicitly over Tor's Unix SOCKS5 socket so startup
                // never deadlocks on `supervisor.torSocket` (which is nil while `phase != .running`).
                let preFindings = await Checks.run(manifest, layout, hardware: hardware, for: .torBootstrap)
                for case (_, let failure?) in preFindings { throw failure }
                try Task.checkCancellation()

                startStep = .tor
                let startedTor: Tor
                do { startedTor = try await Tor.start(executable: layout.url(.tor, in: manifest), data: layout.torData) }
                catch { throw Failure(.torUnavailable, "cannot start tor: \(error)") }
                stack.tor = startedTor; commands.append(startedTor.command); watch("tor", as: .torStopped) { await startedTor.exited() }
                guard startedTor.bootstrapped else { throw Failure(.torUnavailable, "tor did not bootstrap within 90 seconds of its start, or exited first") }
                bootstrappedTor = startedTor
                try Task.checkCancellation()

                startStep = .checking
                try await runtimePacks.ensureInstalled(.linuxVM, transport: .torUnixSocket(path: startedTor.socket))
                try Task.checkCancellation()
            } else {
                try await runtimePacks.ensureInstalled(.linuxVM); try Task.checkCancellation()
            }
            let findings = await Checks.run(manifest, layout, hardware: hardware, for: .torStartup)
            for case (_, let failure?) in findings { throw failure }
            let verified = Set(findings.map(\.0.name))
            for pin in manifest.pins where [Manifest.Part.kernel, .initrd].contains(pin.part) && verified.contains(pin.part.rawValue) {
                stack.environment[pin.part.rawValue] = pin.sha256
            }
            try await Self.placePins([(.worker, layout.worker, 0o755)], missingMessage: "worker: not pinned in manifest", manifest: manifest, layout: layout)
            try Task.checkCancellation()

            let tor: Tor
            if let existingTor = bootstrappedTor {
                tor = existingTor
            } else {
                startStep = .tor
                do { tor = try await Tor.start(executable: layout.url(.tor, in: manifest), data: layout.torData) }
                catch { throw Failure(.torUnavailable, "cannot start tor: \(error)") }
                stack.tor = tor; commands.append(tor.command); watch("tor", as: .torStopped) { await tor.exited() }
                guard tor.bootstrapped else { throw Failure(.torUnavailable, "tor did not bootstrap within 90 seconds of its start, or exited first") }
                try Task.checkCancellation()
            }

            startStep = .rewriter
            let start: @Sendable () async throws -> WorkerChannel = { [executable = layout.worker, args = ["--name", manifest.model, "--dir", layout.model(manifest.rewordingModel).path]] in
                return try await WorkerChannel.start(executable: executable, arguments: args, environment: Self.llamaMetalEnvironment())
            }
            let worker: WorkerChannel
            do { worker = try await start() } catch { throw Self.cannotStart(error) }
            commands.append(worker.command)
            let (changes, change) = AsyncStream.makeStream(of: Relay.Change.self)
            let relay = Relay(worker: worker, resting: .init(after: restAfter, start: start, changed: { change.yield($0) }))
            stack.worker = worker; stack.relay = relay
            stack.watches.append(Task { for await c in changes { guard !Task.isCancelled else { return }; follow(c) } })
            try Task.checkCancellation()

            startStep = .guest
            let disk = try await PaymentDisk.attach(layout.paymentDisk); try Task.checkCancellation()
            let verification = Verification(); stack.verification = verification
            let reservedVmLeaseId: UInt64?
            switch await acquireWorkLease(
                .sealedVm,
                estimatedBytes: Guest.defaultMemorySize,
                priority: "explicitCompute",
                preemptibility: "nonPreemptible"
            ) {
            case .acquired(let leaseId, _):
                reservedVmLeaseId = leaseId > 0 ? leaseId : nil
                sealedVmLeaseId = reservedVmLeaseId
            case .denied(let reason):
                throw Failure(.guestFailed, "Insufficient unified memory for Sealed VM: \(reason)")
            case .unavailable(let reason):
                throw Failure(.guestFailed, "Memory coordinator unavailable for Sealed VM: \(reason)")
            }
            let guest: Guest
            do {
                try Task.checkCancellation()
                guest = try Guest(kernel: layout.url(.kernel, in: manifest), console: verification.console.fileHandleForWriting, bootFolder: layout.bootFiles, disk: disk)
                try await guest.prepare(base: layout.url(.initrd, in: manifest), cases: Verification.cases, model: manifest.model, relay: relay, tor: tor, cover: false, serve: true, door: door)
                try await guest.start { verification.ended($0) }
                stack.guest = guest
            } catch {
                if stack.guest == nil, let id = reservedVmLeaseId {
                    _ = releaseWorkLease(.sealedVm, leaseId: id)
                    if sealedVmLeaseId == id { sealedVmLeaseId = nil }
                }
                if error is CancellationError { throw error }
                throw Failure(.guestFailed, "cannot start the guest: \(error)")
            }

            startStep = .verifying
            let detail: String
            do { detail = try await verification.passed() }
            catch let failure as Failure { check = .init(passed: false, at: .now, detail: failure.detail); throw failure }
            check = .init(passed: true, at: .now, detail: detail)
            guest.reclaimIdleMemory()
            stack.watches.append(Task {
                let end = await verification.end(); guard !Task.isCancelled else { return }
                fail(Failure(.guestFailed, "the guest ended (\(end.map { "\($0)" } ?? "its console closed"))"))
            })
            send(.prepared)
        } catch let failure as Failure { fail(failure) }
        catch is CancellationError { startStep = nil }
        catch { fail(Failure(.guestFailed, "cannot start Cloak: \(error)")) }
    }

    @concurrent private static func placePins(_ items: [(Manifest.Part, URL, Int)], missingMessage: String, manifest: Manifest, layout: Layout) async throws(Failure) {
        let resolved = items.compactMap { part, target, perms in manifest.pin(for: part).map { ($0, target, perms) } }
        guard resolved.count == items.count else { throw Failure(.partMissing, missingMessage) }
        for (pin, target, perms) in resolved { try await placeFile(pin: pin, bundled: layout.url(pin), target: target, permissions: perms) }
    }

    @concurrent private static func placeFile(pin: Manifest.Pin, bundled: URL, target: URL, permissions: Int) async throws(Failure) {
        if (try? await Checks.sha256(target)) == pin.sha256 { return }
        let folder = target.deletingLastPathComponent(), partial = folder.appending(path: ".\(UUID().uuidString).partial")
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: bundled, to: partial)
            try FileManager.default.setAttributes([.posixPermissions: permissions], ofItemAtPath: partial.path)
            guard rename(partial.path, target.path) == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        } catch {
            try? FileManager.default.removeItem(at: partial)
            throw Failure(.partMissing, "\(pin.part.rawValue): cannot copy \(bundled.path) to \(target.path): \(error)")
        }
        if case (_, let failure?) = await Checks.pinCheck(pin, at: target) { throw failure }
    }

    nonisolated static let modelChanged = Termination(status: 3, signalled: false), modelUnreadable = Termination(status: 4, signalled: false)
    private nonisolated static func cannotStart(_ error: any Error) -> Failure {
        switch (error as? WorkerChannel.NotReady)?.ended {
        case modelChanged?: Failure(.modelChanged, "the worker could not verify the model files: \(error)")
        case modelUnreadable?: Failure(.modelUnreadable, "the worker cannot open the model's files: \(error)")
        default: Failure(.workerUnavailable, "cannot start the worker: \(error)")
        }
    }

    private func follow(_ change: Relay.Change) {
        switch change {
        case .rested: logger.info("the worker rested; the model is out of memory until the next request"); stack.worker = nil; resting = true; stack.guest?.reclaimIdleMemory()
        case .woke(let w): logger.info("a new worker is ready"); stack.worker = w; resting = false; stack.guest?.restoreFullMemory()
        case .cannotWake(let e): fail(Self.cannotStart(e))
        case .exited(let end): fail(Failure(.workerStopped, "the worker ended (\(end))"))
        }
    }

    private func watch(_ name: String, as reason: Reason, exited: @escaping @Sendable () async -> Termination) {
        stack.watches.append(Task { let end = await exited(); guard !Task.isCancelled else { return }; fail(Failure(reason, "\(name) ended (\(end))")) })
    }

    private func fail(_ failure: Failure) {
        guard phase.after(.failed(failure.reason)) != nil else { return }
        logger.error("\(failure.reason.rawValue, privacy: .public): \(failure.detail, privacy: .public)")
        problem = failure.detail; send(.failed(failure.reason))
    }

    private func shutDown() {
        coverTraffic.stop()
        if runtimePacks.state(for: .linuxVM).isBusy { runtimePacks.cancel(.linuxVM) }
        let prep = preparation; prep?.cancel(); for w in stack.watches { w.cancel() }; stack.tasks.stop(); endLocal(.interrupted)
        clearManagedMlxSnapshotLocally()
        Task {
            await prep?.value; await localEnding?.value
            await managedMlxServe.stop()
            clearManagedMlxSnapshotLocally()
            let s = self.stack; self.stack = Stack(); resting = false; cover = nil; for w in s.watches { w.cancel() }
            var guestStopped = true
            if let guest = s.guest {
                do { try await guest.stop() }
                catch {
                    guestStopped = false
                    logger.error("Sealed VM stop unconfirmed; keeping memory reservation held: \(error.localizedDescription, privacy: .public)")
                }
            }
            if guestStopped, let id = sealedVmLeaseId {
                _ = releaseWorkLease(.sealedVm, leaseId: id)
                sealedVmLeaseId = nil
            }
            s.verification?.close(); await s.relay?.finish(); await s.tor?.stop()
            if case .stopping(.quit) = phase {
                shredEncryptedKVCache()
                memoryPressureSource?.cancel(); memoryPressureSource = nil; await directSender.stop(); quitting?()
            } else {
                if !allowStart() || !allowDirectCloud() { shredEncryptedKVCache(force: !allowStart()); await directSender.stop() }
                send(.stopped)
            }
        }
    }
}

extension Manifest {
    func status(of phase: Phase, check: StatusDocument.Check?, detail: String) -> StatusDocument {
        StatusDocument(release: release, build: build, state: phase.state, status: phase.status, reason: phase.reason, nextAction: phase.nextAction, model: .init(name: rewordingModel.name, label: rewordingModel.label), check: check, detail: detail)
    }
}
