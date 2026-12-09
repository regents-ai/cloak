import Foundation
import Observation

@MainActor @Observable
public final class DarkbloomMode {
    public struct Parts: Sendable {
        public var systemFits: @Sendable () -> Bool
        public var cloakMemory: @MainActor @Sendable () -> UInt64
        public var find: @Sendable () async throws(DarkbloomFailure) -> Darkbloom.Lookup
        public var discoverControl: @Sendable () throws(DarkbloomFailure) -> DarkbloomControlClient?
        public var isDaemonAlive: @Sendable () -> Bool
        public var run: @Sendable (URL, [String], String) async throws(DarkbloomFailure) -> Void
        public var install: @Sendable (@escaping @MainActor @Sendable (Int) -> Void) async throws(DarkbloomFailure) -> Void
        public var capture: @Sendable (URL, [String]) async -> String
        public var readSetup: @Sendable (Bool) async -> DarkbloomSetup
        public var fetchPricing: @Sendable () async -> DarkbloomPricing?
        public var fetchCapabilities: @Sendable (URL) async -> [String: [String]]
        public var hostSupports: @Sendable ([String]) -> Bool
        public var openURL: @MainActor @Sendable (URL) -> Void
        public var loadChosenModel: @MainActor @Sendable () -> String?
        public var saveChosenModel: @MainActor @Sendable (String?) -> Void
        public var qosPolicy: @MainActor @Sendable () -> ServingQoSPolicy
        public var hostCondition: @Sendable () -> ServingHostCondition
        public var pollInterval, reconnectDelay: Duration

        public init(
            systemFits: @escaping @Sendable () -> Bool = { Darkbloom.systemFits },
            cloakMemory: @escaping @MainActor @Sendable () -> UInt64,
            find: @escaping @Sendable () async throws(DarkbloomFailure) -> Darkbloom.Lookup = { () async throws(DarkbloomFailure) in try await Darkbloom.find() },
            discoverControl: @escaping @Sendable () throws(DarkbloomFailure) -> DarkbloomControlClient? = { () throws(DarkbloomFailure) in try DarkbloomControl.discover().map(DarkbloomControlClient.live) },
            isDaemonAlive: @escaping @Sendable () -> Bool = { Darkbloom.isDaemonAlive() },
            run: @escaping @Sendable (URL, [String], String) async throws(DarkbloomFailure) -> Void = { b, a, f throws(DarkbloomFailure) in try await Darkbloom.run(b, a, failing: f) },
            install: @escaping @Sendable (@escaping @MainActor @Sendable (Int) -> Void) async throws(DarkbloomFailure) -> Void = { s throws(DarkbloomFailure) in try await Darkbloom.install(step: s) },
            capture: @escaping @Sendable (URL, [String]) async -> String = { await Darkbloom.capture($0, $1) },
            readSetup: @escaping @Sendable (Bool) async -> DarkbloomSetup = { await Darkbloom.readSetup(listening: $0) },
            fetchPricing: @escaping @Sendable () async -> DarkbloomPricing? = { await Darkbloom.fetchPricing() },
            fetchCapabilities: @escaping @Sendable (URL) async -> [String: [String]] = { await Darkbloom.modelRequiredCapabilities($0) },
            hostSupports: @escaping @Sendable ([String]) -> Bool = { Darkbloom.hostSupports(requiredCapabilities: $0) },
            openURL: @escaping @MainActor @Sendable (URL) -> Void = { _ in },
            loadChosenModel: @escaping @MainActor @Sendable () -> String? = { UserDefaults.standard.string(forKey: DarkbloomMode.modelKey) },
            saveChosenModel: @escaping @MainActor @Sendable (String?) -> Void = { v in if let v { UserDefaults.standard.set(v, forKey: DarkbloomMode.modelKey) } else { UserDefaults.standard.removeObject(forKey: DarkbloomMode.modelKey) } },
            qosPolicy: @escaping @MainActor @Sendable () -> ServingQoSPolicy = { .default },
            hostCondition: @escaping @Sendable () -> ServingHostCondition = { ServingHostCondition(onBattery: false, thermal: .nominal, hour: 12) },
            pollInterval: Duration = .seconds(5), reconnectDelay: Duration = .seconds(3)
        ) {
            self.systemFits = systemFits; self.cloakMemory = cloakMemory; self.find = find; self.discoverControl = discoverControl
            self.isDaemonAlive = isDaemonAlive; self.run = run; self.install = install; self.capture = capture
            self.readSetup = readSetup; self.fetchPricing = fetchPricing; self.fetchCapabilities = fetchCapabilities
            self.hostSupports = hostSupports; self.openURL = openURL; self.loadChosenModel = loadChosenModel
            self.saveChosenModel = saveChosenModel; self.qosPolicy = qosPolicy; self.hostCondition = hostCondition
            self.pollInterval = pollInterval; self.reconnectDelay = reconnectDelay
        }
    }

    public enum State: Equatable, Sendable {
        case unsupported, looking, notSetUp, needsUpdate(version: String), installing(step: Int)
        case notConnected, connecting, noModel, downloading(Double?), loading, serving, stopping, stopped, failed(DarkbloomFailure)
    }

    private enum Runtime { case looking, missing, outdated(String), installing(Int), refused(DarkbloomFailure), offline, connecting, connected }

    public enum ServingMode: String, CaseIterable, Identifiable, Sendable {
        case off, localOnly, network
        public var id: Self { self }
        public var label: String { switch self { case .off: "Off"; case .localOnly: "My apps"; case .network: "Earn" } }
    }

    public enum Change: Hashable, Sendable {
        case network, open, forwards
        public var words: String {
            switch self { case .network: "Serves Darkbloom's network"; case .open: "Open beyond this Mac"; case .forwards: "Your requests can leave this Mac" }
        }
        public var start: String {
            switch self { case .network: "Darkbloom stops serving its network from this Mac."; case .open: "Its address answers only apps on this Mac."; case .forwards: "Your requests stay on this Mac." }
        }
    }

    public enum Reach: Equatable, Sendable { case thisMac, beyond, forwards, unknown }
    public static let modelKey = "darkbloomModel"

    @ObservationIgnored private let parts: Parts
    private var runtime = Runtime.looking; private var found: Darkbloom.Found?; private var failure: DarkbloomFailure?
    private var starting = false; private var asked: [String: String] = [:]
    public private(set) var snapshot: DarkbloomSnapshot?; public private(set) var pricing: DarkbloomPricing?
    public private(set) var refreshingModels = false; public private(set) var modelRefreshError: String?
    public private(set) var cloudEarnings: DarkbloomCloudEarnings?; public private(set) var cloudEarningsError: String?
    public private(set) var refreshingEarnings = false; public private(set) var earningsUpdatedAt: Date?
    public private(set) var requiredCapabilities: [String: [String]] = [:]; public private(set) var rejectedModelIDs: Set<String> = []
    public private(set) var needsModelNotice = false; public private(set) var chosenModelID: String?; public private(set) var setup = DarkbloomSetup()
    public private(set) var alsoServe = false; public private(set) var installingUpdate = false; public private(set) var lastChangeFromCLI = false
    public private(set) var connectedSince: Date?; public private(set) var lastHeartbeat: Date?
    public private(set) var diagnosticTitle: String?; public private(set) var diagnosticOutput: String?; public private(set) var runningDiagnostic = false
    public private(set) var shownKey: String?; public private(set) var qosDecision: ServingQoSDecision = .allow
    public private(set) var lastHostCondition: ServingHostCondition?; public private(set) var appliedLaunchSignature: String?
    public private(set) var pausedByQoS = false; public private(set) var localBurstYielded = false; public private(set) var lastHandoffNote: String?

    @ObservationIgnored private var localBurstResumeTask: Task<Void, Never>?; @ObservationIgnored private var qosMonitorTask: Task<Void, Never>?
    @ObservationIgnored private var qosBoundaryTask: Task<Void, Never>?; @ObservationIgnored private var qosReconcileTask: Task<Void, Never>?
    @ObservationIgnored private var following: Task<Void, Never>?; @ObservationIgnored private var pricingTask: Task<Void, Never>?
    @ObservationIgnored private var capabilitiesTask: Task<Void, Never>?; @ObservationIgnored private var modelRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var earningsTask: Task<Void, Never>?; @ObservationIgnored private var startTask: Task<Void, Never>?
    @ObservationIgnored private var qosReconcilePending = false; @ObservationIgnored private var isMonitoringQoS = false
    @ObservationIgnored private var isWindowOpen = false; @ObservationIgnored private var isFollowing = false
    @ObservationIgnored private var qosNow: @Sendable () -> Date = { .now }
    @ObservationIgnored private var lastSetupState: String?; @ObservationIgnored private var observedServingSignature: String?; @ObservationIgnored private var lastEarningsKey: String?
    @ObservationIgnored private var lastSetupReadAt: Date?; @ObservationIgnored private var lastCloakActionAt: Date?; @ObservationIgnored private var lastEarningsAt: Date?
    @ObservationIgnored private var startGeneration: UInt64 = 0; @ObservationIgnored private var followGeneration: UInt64 = 0
    @ObservationIgnored private var earningsGeneration: UInt64 = 0

    public init(parts: Parts) { self.parts = parts; self.chosenModelID = parts.loadChosenModel() }

    public var state: State {
        guard parts.systemFits() else { return .unsupported }
        switch runtime {
        case .looking: return .looking
        case .missing: return failure.map(State.failed) ?? .notSetUp
        case .outdated(let v): return failure.map(State.failed) ?? .needsUpdate(version: v)
        case .installing(let s): return .installing(step: s)
        case .refused(let f): return .failed(f)
        case .offline: return failure.map(State.failed) ?? .notConnected
        case .connecting: return .connecting
        case .connected: break
        }
        guard let snapshot else { return .connecting }
        if let failure { return .failed(failure) }
        if starting { return .loading }
        let running = snapshot.operations.first { $0.state == "running" }
        if running?.action == "stop" || snapshot.state == "draining" { return .stopping }
        if let running, running.action == "download", running.model == recommended?.id { return .downloading(running.progress) }
        switch snapshot.state {
        case "starting": return .loading
        case "running":
            let ready = setup.job?.mode == .onlyMe ? snapshot.endpoint != nil
                : (snapshot.models.contains { $0.serving && ($0.loaded || $0.registration == "routable") } || (snapshot.endpoint != nil && snapshot.providerStatus == "online"))
            return ready ? .serving : .loading
        case "stopped":
            if setup.job?.mode == .onlyMe, setup.job?.running == true { return .loading }
            return recommended?.downloaded == true ? .stopped : .noModel
        case "stale": return .failed(DarkbloomFailure("Status out of date", detail: "Darkbloom still serves, but its report is old."))
        default: return .failed(DarkbloomFailure("Unknown state", detail: "Darkbloom reports \(snapshot.state), which Cloak doesn't know."))
        }
    }

    public var isOn: Bool {
        guard let snapshot else { return false }
        return starting || ["starting", "running", "draining", "stale"].contains(snapshot.state) || setup.job?.running == true
    }

    public func isModelServing(_ model: DarkbloomSnapshot.Model) -> Bool {
        isOn && (model.serving || setup.job?.models.contains(model.id) == true)
    }

    public var version: String? { found?.version }

    public var eligibleModels: [DarkbloomSnapshot.Model] {
        guard let snapshot, let room else { return [] }
        return snapshot.models.filter { m in
            guard m.network && m.eligible && !rejectedModelIDs.contains(m.id) else { return false }
            if let caps = requiredCapabilities[m.id], !parts.hostSupports(caps) { return false }
            return Self.need(m).map { $0 <= room } == true
        }.sorted { l, r in
            if pricing != nil { let ls = earningScore(for: l), rs = earningScore(for: r); if abs(ls - rs) > 0.0001 { return ls > rs } }
            let ln = Self.need(l) ?? 0, rn = Self.need(r) ?? 0
            if abs(ln - rn) > 0.01 { return ln > rn }
            return l.displayName.localizedCaseInsensitiveCompare(r.displayName) == .orderedAscending
        }
    }

    public var hasDownloadedModel: Bool { eligibleModels.contains(where: \.downloaded) }
    public var isServingNetwork: Bool { alsoServe && (isOn || linking != nil) }
    public var servingMode: ServingMode { linking != nil ? .network : (isOn ? (alsoServe ? .network : .localOnly) : .off) }
    public var topEarnerID: String? { eligibleModels.first?.id }
    public func price(for model: DarkbloomSnapshot.Model) -> DarkbloomPricing.Price? { pricing?.price(for: model.id) }
    private func earningScore(for model: DarkbloomSnapshot.Model) -> Double { pricing.map { $0.price(for: model.id)?.earningScore ?? $0.fallbackEarningScore } ?? 0 }

    public var recommended: DarkbloomSnapshot.Model? {
        let f = eligibleModels; guard !f.isEmpty else { return nil }
        return chosenModelID.flatMap { id in f.first { $0.id == id } } ?? f.first { isModelServing($0) || $0.loaded } ?? f.first(where: \.downloaded) ?? f.first
    }

    public var needsSwitch: Bool { isOn && recommended?.downloaded == true && !isModelServing(recommended!) }
    public func selectModel(_ id: String) { chosenModelID = id; needsModelNotice = false; parts.saveChosenModel(id) }
    public func activeDownload(for modelID: String) -> DarkbloomSnapshot.Operation? {
        snapshot?.operations.first { $0.state == "running" && $0.action == "download" && $0.model == modelID }
    }

    private static func need(_ model: DarkbloomSnapshot.Model) -> Double? { model.memoryGb ?? model.sizeGb }
    public var hardwareRoom: Double? { snapshot?.memory.pinBudgetGb.map { $0 - Double(cloakMemory) / 1_073_741_824 } }
    public var room: Double? { hardwareRoom.map { ServingQoS.effectiveIdleRAMBudgetGB(policy: parts.qosPolicy(), hardwareRoomGB: $0) } }
    public var selectedModelMemoryGB: Double? { recommended.flatMap(Self.need) }
    public var supportsComputeCap: Bool { found?.flags.contains(Darkbloom.computeCapFlag) == true }
    public var resourcePolicyNeedsApply: Bool {
        guard isOn && alsoServe else { return false }
        let p = parts.qosPolicy(), cap = supportsComputeCap
        if let applied = appliedLaunchSignature { return applied != p.launchFlagSignature(supportsComputeCap: cap) }
        guard let job = setup.job, let liveInUse = job.allowWhileInUse else { return false }
        let wantInUse = ServingQoS.shouldServeWhileInUse(policy: p, modelMemoryGB: selectedModelMemoryGB)
        return liveInUse != wantInUse || (!wantInUse && job.meFirstIdleMinutes.map { $0 != p.idleAfterMinutes } == true) || (cap && (job.computePercent ?? 100) != (wantInUse ? p.inUseComputePercent : p.idleComputePercent))
    }
    public var cloakMemory: UInt64 { parts.cloakMemory() }

    public var startBlock: String? {
        guard let found, let snapshot else { return "Not connected" }
        guard found.flags.isSuperset(of: Darkbloom.startNeeds(alsoServe: alsoServe)) else { return "Needs a newer Darkbloom" }
        guard let recommended else { return snapshot.catalogError == nil ? "No model fits" : "Model list unavailable" }
        return recommended.downloaded ? nil : "Download above"
    }

    private var download: DarkbloomSnapshot.Operation? { snapshot?.operations.first { $0.state == "running" && $0.action == "download" && $0.cancellable } }
    public var linking: DarkbloomSnapshot.Link? {
        snapshot?.operations.contains(where: { $0.state == "running" && ($0.action == "link" || $0.action == "account-signin") }) == true ? snapshot?.link : nil
    }

    public var changes: [Change] {
        var out: [Change] = []
        if let job = setup.job, job.loaded, job.mode == .network, !alsoServe { out.append(.network) }
        if let bind = setup.listens ?? setup.job?.bind, !DarkbloomSetup.loopback(bind) { out.append(.open) }
        if let route = setup.route, route != "this-mac" { out.append(.forwards) }
        return out
    }

    public var reach: Reach {
        guard let listens = setup.listens, let route = setup.route else { return .unknown }
        return DarkbloomSetup.loopback(listens) ? (route == "this-mac" ? .thisMac : .forwards) : .beyond
    }

    public var canAlsoServe: Bool { found?.flags.contains("--me-first") == true }
    public var connected: Bool { switch runtime { case .connected, .connecting, .looking: snapshot != nil; default: false } }

    // MARK: Actions

    public func open() {
        guard parts.systemFits() else { return }
        isWindowOpen = true; refreshPricing()
        if case .installing = runtime { return }
        if isFollowing { switch runtime { case .connected, .connecting, .looking: return; default: break } }
        failure = nil; follow { await self.look(ensuring: false) }
    }

    private func refreshPricing() { pricingTask?.cancel(); pricingTask = Task { if let f = await parts.fetchPricing(), !Task.isCancelled { pricing = f } } }
    private func refreshCapabilities(binary: URL) { capabilitiesTask?.cancel(); capabilitiesTask = Task { let c = await parts.fetchCapabilities(binary); if !Task.isCancelled { requiredCapabilities = c } } }

    public func refreshModels() {
        guard !refreshingModels else { return }
        guard let found, let control = found.control else { modelRefreshError = "Couldn’t refresh the model list. Darkbloom is disconnected."; return }
        refreshingModels = true; modelRefreshError = nil; pricingTask?.cancel(); capabilitiesTask?.cancel()
        let prevBeat = lastHeartbeat
        modelRefreshTask = Task {
            defer { if !Task.isCancelled { refreshingModels = false; modelRefreshTask = nil } }
            async let rates = parts.fetchPricing(); async let caps = parts.fetchCapabilities(found.binary)
            let updated = try? await control.state(); let (newRates, newCaps) = await (rates, caps)
            guard !Task.isCancelled else { return }
            let catalogRead = updated?.protocol == 1 && updated?.version == found.version && updated?.catalogError == nil
            if catalogRead, let updated, lastHeartbeat == prevBeat { snapshot?.models = updated.models; snapshot?.memory = updated.memory; snapshot?.catalogError = nil }
            if catalogRead, !newCaps.isEmpty { requiredCapabilities = newCaps }
            if let newRates { pricing = newRates }
            if !catalogRead { modelRefreshError = "Couldn’t refresh Darkbloom’s model list." }
            else if newRates == nil { modelRefreshError = "Couldn’t refresh Darkbloom’s payout rates." }
        }
    }

    public func refreshEarnings(force: Bool = false) {
        guard let control = found?.control, snapshot?.linked == true else {
            cloudEarnings = nil; cloudEarningsError = nil; refreshingEarnings = false; lastEarningsKey = nil; lastEarningsAt = nil; return
        }
        let revKey = "\(snapshot?.accountRevision ?? "")|\(snapshot?.resourceRevision ?? "")"
        if !force, lastEarningsKey == revKey, let at = lastEarningsAt, Date.now.timeIntervalSince(at) < 30 { return }
        lastEarningsKey = revKey; lastEarningsAt = .now; earningsTask?.cancel(); earningsGeneration &+= 1; let gen = earningsGeneration; refreshingEarnings = true
        earningsTask = Task {
            defer { if self.earningsGeneration == gen { self.refreshingEarnings = false } }
            do throws(DarkbloomError) {
                let fetched = try await control.cloud(); guard !Task.isCancelled, self.earningsGeneration == gen else { return }
                cloudEarnings = fetched; cloudEarningsError = fetched.error; earningsUpdatedAt = .now
            } catch {
                guard !Task.isCancelled, self.earningsGeneration == gen else { return }
                if case .refused(let reason) = error { cloudEarningsError = reason }
                else { cloudEarningsError = "Couldn't refresh earnings right now." }
            }
        }
    }

    public func signInAccount() { failure = nil; ask(.accountSignIn, failing: "Couldn't sign in") }

    public func close() {
        isWindowOpen = false; isFollowing = false; refreshingModels = false; refreshingEarnings = false; earningsGeneration &+= 1; modelRefreshError = nil; shownKey = nil; installingUpdate = false
        for t in [following, pricingTask, capabilitiesTask, modelRefreshTask, earningsTask] { t?.cancel() }
        following = nil; pricingTask = nil; capabilitiesTask = nil; modelRefreshTask = nil; earningsTask = nil
        if case .installing = runtime { runtime = .offline }
        if isMonitoringQoS { rescheduleQoSBoundaryTimer() }
    }

    public func install(updating: Bool = false) {
        failure = nil; installingUpdate = updating; runtime = .installing(0)
        follow {
            defer { self.installingUpdate = false }
            do throws(DarkbloomFailure) { try await self.parts.install { self.runtime = .installing($0) } }
            catch { self.runtime = .refused(error); return }
            await self.look(ensuring: true)
        }
    }

    public func connect() { failure = nil; follow { await self.look(ensuring: true) } }

    public func start() {
        guard startBlock == nil, let found, let model = recommended else { return }
        startTask?.cancel(); startGeneration &+= 1; let gen = startGeneration
        failure = nil; lastCloakActionAt = .now; lastChangeFromCLI = false; starting = true
        let policy = parts.qosPolicy(), cap = supportsComputeCap
        let allowInUse = ServingQoS.shouldServeWhileInUse(policy: policy, modelMemoryGB: Self.need(model))
        let args = Darkbloom.startArguments(
            model: model.id, alsoServe: alsoServe, allowWhileInUse: allowInUse,
            meFirstIdleMinutes: policy.idleAfterMinutes, computePercent: cap ? (allowInUse ? policy.inUseComputePercent : policy.idleComputePercent) : nil, availableFlags: found.flags)
        appliedLaunchSignature = policy.launchFlagSignature(supportsComputeCap: cap)
        startTask = Task {
            do throws(DarkbloomFailure) {
                try await parts.run(found.binary, args, "Couldn't start")
                guard self.startGeneration == gen, !Task.isCancelled else { return }
                let refreshed = await parts.readSetup(snapshot?.endpoint != nil)
                guard self.startGeneration == gen, !Task.isCancelled else { return }
                self.setup = refreshed; self.lastSetupReadAt = .now
            } catch { if self.startGeneration == gen && !Task.isCancelled { failure = error } }
            if self.startGeneration == gen { starting = false }
        }
    }

    private func resetStartState() { startTask?.cancel(); startGeneration &+= 1; starting = false; lastCloakActionAt = .now; lastChangeFromCLI = false; lastSetupReadAt = nil }
    public func stop() { appliedLaunchSignature = nil; resetStartState(); ask(.stop, failing: "Couldn't stop") }

    public func stopNetworkServingForQuit() async {
        let p = parts.qosPolicy(); guard p.pauseOnBattery || p.pauseOnHighThermal || p.quietHoursEnabled else { return }
        var servingNet = alsoServe || setup.job?.mode == .both || setup.job?.mode == .network
        if !servingNet, setup.job == nil, parts.isDaemonAlive() { let s = await parts.readSetup(false); servingNet = s.job?.mode == .both || s.job?.mode == .network }
        guard servingNet, let ctrl = found?.control ?? (try? parts.discoverControl()) else { return }
        appliedLaunchSignature = nil; resetStartState()
        await withTaskGroup(of: Void.self) { g in g.addTask { _ = try? await ctrl.act(.stop) }; g.addTask { try? await Task.sleep(for: .seconds(3)) }; _ = await g.next(); g.cancelAll() }
    }
    public func downloadModel(_ id: String? = nil) { guard let target = id ?? recommended?.id else { return }; selectModel(target); ask(.download(model: target), failing: "Download failed") }
    public func cancelDownload(_ operationID: String? = nil) { guard let targetID = operationID ?? download?.id else { return }; ask(.cancel(operation: targetID), failing: "Couldn't cancel") }
    public func removeModel(_ id: String? = nil) { guard let target = id ?? recommended?.id else { return }; ask(.remove(model: target), failing: "Couldn't remove") }
    private func cancelRunningLink() { if let link = snapshot?.operations.first(where: { $0.state == "running" && $0.action == "link" }) { ask(.cancel(operation: link.id), failing: "Couldn't cancel") } }

    public func setServingMode(_ target: ServingMode) {
        failure = nil; needsModelNotice = false; pausedByQoS = false; lastCloakActionAt = .now; lastChangeFromCLI = false
        switch target {
        case .off: alsoServe = false; cancelRunningLink(); if isOn || starting { stop() }
        case .localOnly:
            guard recommended?.downloaded == true else { alsoServe = false; needsModelNotice = true; return }
            cancelRunningLink(); alsoServe = false; start()
        case .network:
            guard canAlsoServe else { return }
            guard recommended?.downloaded == true else { alsoServe = false; needsModelNotice = true; return }
            alsoServe = true
            if snapshot?.linked == false { ask(.link, failing: "Couldn't link"); return }
            start()
        }
        if isMonitoringQoS { rescheduleQoSBoundaryTimer() }
    }

    public func setAlsoServe(_ on: Bool) { setServingMode(on ? .network : .off) }
    public func continueInBrowser() { guard let url = linking.flatMap({ URL(string: $0.url) }), url.scheme == "https" else { return }; parts.openURL(url) }
    public func key() async -> String? { try? await found?.control?.endpointKey() }
    public func showKey() async { let k = await key(); if isWindowOpen { shownKey = k } }
    public func hideKey() { shownKey = nil }

    public func runDiagnostic(_ subcommand: String) {
        guard !runningDiagnostic, let binary = found?.binary else { return }
        runningDiagnostic = true; diagnosticTitle = "darkbloom \(subcommand)"; diagnosticOutput = nil
        Task { diagnosticOutput = await parts.capture(binary, [subcommand]).trimmingCharacters(in: .whitespacesAndNewlines); runningDiagnostic = false }
    }
    public func clearDiagnostic() { diagnosticTitle = nil; diagnosticOutput = nil }

    public var localEndpointURL: URL? {
        guard let raw = snapshot?.endpoint?.baseUrl, !raw.isEmpty else { return nil }
        guard var url = URL(string: raw.hasPrefix("http://") || raw.hasPrefix("https://") ? raw : "http://\(raw)") else { return nil }
        if url.path == "/v1" { url.deleteLastPathComponent() }
        return url
    }

    public var activeServingModelIDs: [String] {
        guard let snapshot else { return [] }
        return snapshot.models.filter { $0.serving && $0.loaded }.map(\.id) + snapshot.models.filter { $0.serving && !$0.loaded && $0.registration == "routable" }.map(\.id)
    }

    public func recordLocalHandoff(_ note: String) { lastHandoffNote = note }
    public func beginLocalPriorityBurst(reason: String) {
        localBurstResumeTask?.cancel(); localBurstResumeTask = nil; lastHandoffNote = reason
        if alsoServe, isOn, !localBurstYielded { localBurstYielded = true; stop() }
    }
    public func enforceSecurityProfile(allowsNetworkServing: Bool) {
        guard !allowsNetworkServing else { return }
        localBurstResumeTask?.cancel(); localBurstResumeTask = nil
        pricingTask?.cancel(); pricingTask = nil
        earningsTask?.cancel(); earningsTask = nil; earningsGeneration &+= 1; refreshingEarnings = false
        if case .installing = runtime {
            following?.cancel(); following = nil; followGeneration &+= 1; isFollowing = false
            installingUpdate = false; runtime = .offline
        }
        let wasNetwork = (servingMode == .network)
        let hadNetworkIntent = alsoServe || wasNetwork || pausedByQoS || localBurstYielded
        alsoServe = false; pausedByQoS = false; localBurstYielded = false
        if wasNetwork {
            setServingMode(.localOnly)
            if recommended?.downloaded != true && (isOn || starting) { stop() }
        } else if hadNetworkIntent, isOn || starting {
            stop()
        }
    }

    public func endLocalPriorityBurst(resumeAfterSeconds: Double = 30) {
        guard localBurstYielded else { return }
        localBurstResumeTask?.cancel()
        localBurstResumeTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(max(1, resumeAfterSeconds)))
            guard let self, !Task.isCancelled, self.localBurstYielded else { return }
            self.localBurstYielded = false
            var condition = self.parts.hostCondition()
            if condition.selectedModelMemoryGB == nil { condition.selectedModelMemoryGB = self.selectedModelMemoryGB }
            if case .pause = ServingQoS.evaluate(policy: self.parts.qosPolicy(), condition: condition) {
                self.pausedByQoS = true; return
            }
            self.lastHandoffNote = "Resumed Darkbloom Earn after local coding burst."
            if self.alsoServe, !self.pausedByQoS, !self.isOn, self.startBlock == nil { self.start() }
        }
    }

    // MARK: QoS

    private var isDrainingStop: Bool { snapshot?.state == "draining" || snapshot?.operations.contains { $0.state == "running" && $0.action == "stop" } == true }

    private func applyQoSDecision() -> (shouldPause: Bool, deferredDrain: Bool) {
        var condition = parts.hostCondition()
        if condition.selectedModelMemoryGB == nil { condition.selectedModelMemoryGB = selectedModelMemoryGB }
        lastHostCondition = condition
        let policy = parts.qosPolicy(), decision = ServingQoS.evaluate(policy: policy, condition: condition); qosDecision = decision
        switch decision {
        case .pause: if alsoServe, isOn, !pausedByQoS { pausedByQoS = true; return (true, false) }
        case .allow:
            if alsoServe, isOn, !starting, !pausedByQoS, setup.job?.allowWhileInUse == true,
               !ServingQoS.shouldServeWhileInUse(policy: policy, modelMemoryGB: selectedModelMemoryGB),
               ServingQoS.isMacIdle(policy: policy, condition: condition) == false { pausedByQoS = true; return (true, false) }
            if pausedByQoS {
                if isDrainingStop { if isMonitoringQoS { rescheduleQoSBoundaryTimer(overrideDelay: parts.reconnectDelay) }; return (false, true) }
                pausedByQoS = false; if alsoServe, !localBurstYielded, !isOn, startBlock == nil { start() }
            }
        }
        return (false, false)
    }

    public func evaluateQoS() {
        let (shouldPause, deferred) = applyQoSDecision(); if shouldPause { stop() }
        if !deferred, isMonitoringQoS { rescheduleQoSBoundaryTimer() }
    }

    public func startBackgroundQoSMonitoring(signals: AsyncStream<Void>, now: @escaping @Sendable () -> Date = { .now }) {
        guard parts.systemFits() else { return }
        stopBackgroundQoSMonitoring(); isMonitoringQoS = true; qosNow = now
        qosMonitorTask = Task { @MainActor [weak self] in
            guard let self else { return }; self.handleHostConditionChange()
            for await _ in signals { guard !Task.isCancelled else { break }; self.handleHostConditionChange() }
        }
    }

    public func stopBackgroundQoSMonitoring() {
        isMonitoringQoS = false; qosReconcilePending = false
        for t in [qosMonitorTask, qosBoundaryTask, qosReconcileTask] { t?.cancel() }
        qosMonitorTask = nil; qosBoundaryTask = nil; qosReconcileTask = nil
    }

    public func handleHostConditionChange() {
        guard parts.systemFits() else { return }
        if qosReconcileTask != nil { qosReconcilePending = true; return }
        qosReconcileTask = Task { @MainActor [weak self] in
            while let self, !Task.isCancelled { self.qosReconcilePending = false; await self.reconcileQoSOnce(); if !self.qosReconcilePending { break } }
            self?.qosReconcileTask = nil
        }
    }

    private func reconcileQoSOnce() async {
        if isFollowing { evaluateQoS(); return }
        guard pausedByQoS || parts.isDaemonAlive() else {
            let cond = parts.hostCondition(); lastHostCondition = cond; qosDecision = ServingQoS.evaluate(policy: parts.qosPolicy(), condition: cond)
            if isMonitoringQoS { rescheduleQoSBoundaryTimer() }; return
        }
        await refreshSnapshotOnce(); guard !Task.isCancelled else { return }
        let (shouldPause, deferred) = applyQoSDecision(); if shouldPause { await stopForQoS() }
        if !deferred, isMonitoringQoS { rescheduleQoSBoundaryTimer() }
    }

    private func probeControl(version: String?) async -> (DarkbloomControlClient, DarkbloomSnapshot)? {
        guard let ctrl = try? parts.discoverControl(), let snap = try? await ctrl.state(), snap.protocol == 1, snap.version == version else { return nil }
        return (ctrl, snap)
    }

    private func syncAlsoServe(snapshot: DarkbloomSnapshot, setup: DarkbloomSetup) -> Bool {
        let active = ["starting", "running", "draining"].contains(snapshot.state) || setup.job?.running == true
        let live = active && (setup.job?.mode == .both || setup.job?.mode == .network)
        if alsoServe != live { alsoServe = live }
        return active
    }

    private func refreshSnapshotOnce() async {
        var freshSnapshot: DarkbloomSnapshot?
        if found == nil || found?.control == nil {
            guard case .ready(var ready) = try? await parts.find() else { return }
            if ready.control == nil, parts.isDaemonAlive() {
                try? await parts.run(ready.binary, ["desktop", "ensure"], "Couldn't connect")
                if let (ctrl, snap) = await probeControl(version: ready.version) { ready.control = ctrl; ready.snapshot = snap }
            }
            found = ready; freshSnapshot = ready.snapshot
        }
        if freshSnapshot == nil, let control = found?.control {
            if let snap = try? await control.state() { freshSnapshot = snap }
            else if let (ctrl, snap) = await probeControl(version: found?.version) { found?.control = ctrl; freshSnapshot = snap }
            else { return }
        }
        guard let freshSnapshot, !Task.isCancelled else { return }
        let freshSetup = await parts.readSetup(freshSnapshot.endpoint != nil); guard !Task.isCancelled else { return }
        setup = freshSetup; snapshot = freshSnapshot; lastSetupState = freshSnapshot.state; lastSetupReadAt = .now
        if !starting, !pausedByQoS, !localBurstYielded { _ = syncAlsoServe(snapshot: freshSnapshot, setup: freshSetup) }
    }

    private func stopForQoS() async {
        resetStartState(); guard let control = found?.control else { return }; failure = nil
        do throws(DarkbloomError) { asked[try await control.act(.stop).id] = "Couldn't stop" }
        catch { failure = DarkbloomFailure("Couldn't stop", detail: error.reason) }
    }

    private func rescheduleQoSBoundaryTimer(overrideDelay: Duration? = nil) {
        qosBoundaryTask?.cancel(); qosBoundaryTask = nil; guard isMonitoringQoS else { return }
        let delay: Duration?
        if let overrideDelay { delay = overrideDelay } else {
            var cond = lastHostCondition ?? parts.hostCondition()
            if alsoServe, isOn || pausedByQoS { if cond.selectedModelMemoryGB == nil { cond.selectedModelMemoryGB = selectedModelMemoryGB } }
            else { cond.selectedModelMemoryGB = nil }
            delay = ServingQoS.nextScheduledEvaluationDelay(policy: parts.qosPolicy(), condition: cond, now: qosNow()).map { .seconds($0) }
        }
        guard let delay else { return }
        qosBoundaryTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay, tolerance: delay >= .seconds(60) ? .seconds(5) : .seconds(1))
            guard let self, !Task.isCancelled, self.isMonitoringQoS else { return }
            self.handleHostConditionChange()
        }
    }

    // MARK: Following

    private func follow(_ body: @escaping @MainActor () async -> Void) {
        following?.cancel(); followGeneration &+= 1; let gen = followGeneration; isFollowing = true
        following = Task { defer { if self.followGeneration == gen { self.isFollowing = false } }; await body() }
    }

    private func resolveFind() async throws(DarkbloomFailure) -> Darkbloom.Found? {
        switch try await parts.find() {
        case .missing: snapshot = nil; runtime = .missing; return nil
        case .outdated(let v): snapshot = nil; runtime = .outdated(v); return nil
        case .ready(let r): return r
        }
    }

    private func look(ensuring: Bool) async {
        if snapshot == nil { runtime = ensuring ? .connecting : .looking }
        do throws(DarkbloomFailure) {
            guard var f = try await resolveFind() else { return }
            if f.control == nil, ensuring || parts.isDaemonAlive() {
                try await parts.run(f.binary, ["desktop", "ensure"], "Couldn't connect")
                guard let again = try await resolveFind() else { return }; f = again
            }
            guard !Task.isCancelled else { return }
            found = f; refreshCapabilities(binary: f.binary)
            guard let control = f.control, let first = f.snapshot else {
                snapshot = nil; runtime = .offline; await waitForCLIControl(binary: f.binary); return
            }
            await accept(first); await reports(control)
        } catch { guard !Task.isCancelled else { return }; snapshot = nil; runtime = .refused(error) }
    }

    private func waitForCLIControl(binary: URL) async {
        while !Task.isCancelled {
            try? await Task.sleep(for: parts.pollInterval); guard !Task.isCancelled else { return }
            if let (ctrl, snap) = await probeControl(version: found?.version) { found?.control = ctrl; await accept(snap); await reports(ctrl); return }
            if parts.isDaemonAlive() {
                try? await parts.run(binary, ["desktop", "ensure"], "Couldn't connect")
                if let (ctrl, snap) = await probeControl(version: found?.version) { found?.control = ctrl; lastChangeFromCLI = true; await accept(snap); await reports(ctrl); return }
            }
        }
    }

    private func reports(_ control: DarkbloomControlClient) async {
        var control = control
        while !Task.isCancelled {
            do {
                for try await snap in control.events() {
                    guard snap.protocol == 1, snap.version == found?.version else { runtime = .offline; return }
                    await accept(snap)
                }
                guard !Task.isCancelled else { return }
                try? await Task.sleep(for: parts.reconnectDelay)
            } catch DarkbloomError.unreadable {
                runtime = .refused(DarkbloomFailure("Unknown Darkbloom", detail: DarkbloomError.unreadable.reason)); return
            } catch {
                guard !Task.isCancelled else { return }
                try? await Task.sleep(for: parts.reconnectDelay); guard !Task.isCancelled else { return }
                if let next = try? parts.discoverControl() { control = next; found?.control = next; continue }
                if let binary = found?.binary, parts.isDaemonAlive() {
                    try? await parts.run(binary, ["desktop", "ensure"], "Couldn't connect")
                    if let next = try? parts.discoverControl() { control = next; found?.control = next; continue }
                }
                snapshot = nil; runtime = .offline; if let binary = found?.binary { await waitForCLIControl(binary: binary) }; return
            }
        }
    }

    private func accept(_ snapshot: DarkbloomSnapshot) async {
        if lastSetupState != snapshot.state || lastSetupReadAt.map({ Date.now.timeIntervalSince($0) >= 5 }) ?? true {
            let fresh = await parts.readSetup(snapshot.endpoint != nil); guard !Task.isCancelled else { return }
            setup = fresh; lastSetupState = snapshot.state; lastSetupReadAt = .now
        }
        self.snapshot = snapshot; if connectedSince == nil { connectedSince = .now }; lastHeartbeat = .now; runtime = .connected
        let linkInFlight = snapshot.operations.contains { $0.state == "running" && $0.action == "link" }
        let linkJustSucceeded = asked.keys.contains { id in snapshot.operations.contains { $0.id == id && $0.action == "link" && $0.state == "succeeded" } }
        let servingModels = Set(snapshot.models.filter(\.serving).map(\.id) + (setup.job?.running == true ? (setup.job?.models ?? []) : [])).sorted().joined(separator: ",")
        let sig = "\(snapshot.state)|\(setup.job.map { "\($0.mode)" } ?? "none")|\(servingModels)"
        if let prev = observedServingSignature, prev != sig, !(starting || !asked.isEmpty || lastCloakActionAt.map { Date.now.timeIntervalSince($0) < 12 } == true) {
            lastChangeFromCLI = true
        }
        observedServingSignature = sig; refreshEarnings()
        if !starting, !linkInFlight, !linkJustSucceeded, !pausedByQoS, !localBurstYielded, syncAlsoServe(snapshot: snapshot, setup: setup), failure != nil { failure = nil }
        evaluateQoS()
        for (opID, failingWords) in asked {
            guard let op = snapshot.operations.first(where: { $0.id == opID }), op.state != "running" else { continue }
            asked.removeValue(forKey: opID)
            if ["failed", "interrupted"].contains(op.state) {
                if op.action == "download", let modelID = op.model,
                   op.message.localizedCaseInsensitiveContains("permanently ineligible") || op.message.localizedCaseInsensitiveContains("missing runtime capabilities") {
                    rejectedModelIDs.insert(modelID); if chosenModelID == modelID { chosenModelID = nil; parts.saveChosenModel(nil) }
                }
                failure = DarkbloomFailure(failingWords, detail: op.message); if op.action == "link" { alsoServe = false }
            } else if op.action == "download", op.state == "succeeded" { needsModelNotice = false }
            else if op.action == "link", op.state == "succeeded" { refreshEarnings(force: true); if alsoServe && startBlock == nil { start() } }
            else if op.action == "account-signin", op.state == "succeeded" { cloudEarningsError = nil; refreshEarnings(force: true) }
        }
    }

    private func ask(_ action: DarkbloomAction, failing words: String) {
        guard let control = found?.control else { return }; failure = nil
        Task {
            do throws(DarkbloomError) { asked[try await control.act(action).id] = words }
            catch { failure = DarkbloomFailure(words, detail: error.reason); if case .link = action { alsoServe = false } }
        }
    }
}
