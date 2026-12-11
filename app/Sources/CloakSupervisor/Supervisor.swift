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

    public struct LoadedLocalModel: Sendable, Equatable {
        public let name, label: String; public let pid: Int32; public let estimatedMemoryBytes: UInt64
        public init(name: String, label: String, pid: Int32, estimatedMemoryBytes: UInt64) {
            self.name = name; self.label = label; self.pid = pid; self.estimatedMemoryBytes = estimatedMemoryBytes
        }
    }

    public private(set) var phase: Phase = .paused; public private(set) var startStep: StartStep?; public private(set) var cover: Bool?
    public let coverLog = CoverLog()
    public var coverPreferred: Bool { wantsCover() }
    public private(set) var check: StatusDocument.Check?; public private(set) var problem: String?
    public private(set) var resting = false; public private(set) var commands: [[String]] = []; public private(set) var lastMemoryPressureUnload: Date?
    public let manifest: Manifest; public let runtimePacks: RuntimePackManager
    @ObservationIgnored public var door: ((Int32) -> Void)?
    public var allowStart: () -> Bool = { true }; public var allowDirectCloud: () -> Bool = { true }
    public var persistEncryptedKVCache: () -> Bool = { false }

    public nonisolated static func llamaMetalEnvironment(osMajorVersion: Int = ProcessInfo.processInfo.operatingSystemVersion.majorVersion) -> [String: String] {
        var env = ["GGML_METAL_NO_RESIDENCY": "1"]
        if osMajorVersion > 0 && osMajorVersion < 26 { env["GGML_METAL_BF16_DISABLE"] = "1" }
        return env
    }

    private nonisolated static func applyLlamaMetalEnvironment() {
        for (k, v) in llamaMetalEnvironment() { setenv(k, v, 1) }
    }

    @discardableResult
    public func shredEncryptedKVCache(force: Bool = false) -> Int {
        guard force || !persistEncryptedKVCache() else { return 0 }
        let n = (try? CloakFFI.shredKVCache()) ?? 0
        if n > 0 { logger.notice("shredded \(n, privacy: .public) encrypted KV prefix cache entry/entries") }
        return n
    }

    private var localWorker = LocalWorker.none
    @ObservationIgnored private let layout: Layout; @ObservationIgnored private let hardware: Checks.Hardware
    @ObservationIgnored private let wantsCover: @MainActor () -> Bool; @ObservationIgnored private let restAfter: @Sendable () -> Duration?
    @ObservationIgnored private var stack = Stack(); @ObservationIgnored private var preparation: Task<Void, Never>?
    @ObservationIgnored private var quitting: (() -> Void)?; @ObservationIgnored private var local: Local?; @ObservationIgnored private var localEnding: Task<Void, Never>?
    @ObservationIgnored private lazy var coverTraffic = CoverTraffic(log: coverLog)
    @ObservationIgnored private lazy var directSender = DirectSender(manifest: manifest, layout: layout)
    @ObservationIgnored private var memoryPressureSource: (any DispatchSourceMemoryPressure)?; @ObservationIgnored private var lastMemory: Memory?
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "supervisor")

    public var loadedLocalModel: LoadedLocalModel? {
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
        guard case .loading = localWorker, let local else { return nil }
        return manifest.answerModels.first { $0.name == local.model }?.label
    }

    private struct Stack {
        var tor: Tor?; var worker: WorkerChannel?; var relay: Relay?; var verification: Verification?; var guest: Guest?
        var watches: [Task<Void, Never>] = []; var tasks = AgentTasks()
        /// SHA-256 of each Sealed VM piece the start check verified, by name, for job records.
        var environment: [String: String] = [:]
    }
    private struct Local { let model: String; let lora: String?; let relay: Relay; let ending: Ending; let follower: Task<Void, Never> }
    private final class Ending: Sendable {
        private let reason = Mutex<AnswerStop?>(nil)
        func record(_ stop: AnswerStop) { reason.withLock { $0 = $0 ?? stop } }
        var recorded: AnswerStop? { reason.withLock { $0 } }
    }
    private enum LocalChange: Sendable { case loading, relay(Relay.Change) }
    private enum LocalWorker: Equatable { case none, loading, up(Int32) }

    public convenience init(manifest: Manifest, layout: Layout, cover: @escaping @MainActor () -> Bool, restAfter: @escaping @Sendable () -> Duration?) throws {
        try self.init(manifest: manifest, layout: layout, hardware: .current, cover: cover, restAfter: restAfter)
    }

    init(manifest: Manifest, layout: Layout, hardware: Checks.Hardware, cover: @escaping @MainActor () -> Bool, restAfter: @escaping @Sendable () -> Duration?) throws {
        self.manifest = manifest; self.layout = layout; self.runtimePacks = RuntimePackManager(manifest: manifest, layout: layout)
        self.hardware = hardware; wantsCover = cover; self.restAfter = restAfter
        try Places.makeOwnerOnly(layout.bootFiles); try Guest.removeBootFiles(in: layout.bootFiles)
        installMemoryPressureMonitor()
    }

    public func unloadLocalModels() {
        endLocal(.interrupted)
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
    public var coverChanged: Bool { phase == .running && cover.map { $0 != wantsCover() } == true }

    public func syncCover() {
        guard phase == .running, let socket = torSocket else { coverTraffic.stop(); cover = nil; return }
        let on = wantsCover()
        if on { coverTraffic.start(torSocket: socket) } else { coverTraffic.stop() }
        cover = on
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

    public func isLocalModelLoading(_ model: Manifest.Model, lora: Manifest.Model.Adapter? = nil) -> Bool {
        localWorker == .loading && local?.model == model.name && local?.lora == lora?.name
    }

    public func isLocalModelWarm(_ model: Manifest.Model, lora: Manifest.Model.Adapter? = nil) -> Bool {
        if phase == .running && model.name == manifest.model && lora == nil { return !resting && stack.worker != nil }
        guard let local, local.model == model.name, local.lora == lora?.name, case .up = localWorker else { return false }
        return true
    }

    public func answer(
        _ messages: [LocalMessage], with model: Manifest.Model, lora: Manifest.Model.Adapter? = nil,
        reasoningEffort: LocalReasoningEffort? = nil, toolsJSON: String? = nil,
        onStage: (@Sendable (LocalAnswerStage) -> Void)? = nil, onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws(AnswerStop) -> LocalAnswer {
        guard let request = LocalLlama.request(messages, reasoningEffort: reasoningEffort, toolsJSON: toolsJSON) else { throw .tooLong }
        _ = await settled(); guard !Task.isCancelled else { throw .stopped }
        let (relay, ending): (Relay, Ending?) = (phase == .running && model.name == manifest.model && lora == nil) ? (stack.relay!, nil) : openLocal(model, lora: lora)
        let started = ContinuousClock.now
        let forward: (@Sendable (Data) -> Void)? = onPartial.map { h in
            { @Sendable (chunk: Data) in
                let t = String(decoding: chunk, as: UTF8.self)
                if !t.isEmpty { h(t) }
            }
        }
        let raw = await relay.answer(
            to: request, as: .conversation,
            onWaking: onStage.map { h in { @Sendable in h(.startingModel) } },
            onReady: onStage.map { h in { @Sendable in h(.answering) } }, onPartial: forward)
        do throws(AnswerStop) {
            let reply = try Self.reply(of: raw, cancelled: Task.isCancelled, ending: ending)
            logger.info("Local Llama answered in \(started.duration(to: .now), privacy: .public)"); return reply
        } catch {
            logger.info("Local Llama \(String(describing: error), privacy: .public) after \(started.duration(to: .now), privacy: .public)"); throw error
        }
    }

    private static func reply(of answer: Data?, cancelled: Bool, ending: Ending?) throws(AnswerStop) -> LocalAnswer {
        if let answer, answer.prefix(2) == Data([0, 200]), let reply = LocalLlama.answer(answer.dropFirst(2)) { return reply }
        if cancelled { throw .stopped }
        if let stop = ending?.recorded { throw stop }
        guard let answer else { throw ending == nil ? .interrupted : .failed(.workerStopped) }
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
        let start: @Sendable () async throws -> WorkerChannel = { [before = localEnding, manifest, layout, runtimePacks, hardware, logger, rewriterRelay] in
            change.yield(.loading); await before?.value; await rewriterRelay?.restNow()
            do {
                var checks = [manifest.answerCheck(model, hardware: hardware), Checks.modelCheck(model, in: layout.model(model))]
                if let lora {
                    let ok = Checks.isInPlace(lora.file, in: layout.adapter(lora)), d = "\(layout.adapterFile(lora).path): \(ok ? "in place" : "missing or incomplete")"
                    checks.append((Finding(name: "adapter", passed: ok, detail: d), ok ? nil : Failure(.modelMissing, d)))
                }
                for case (_, let failure?) in checks { throw failure }
                let executable: URL; var args = ["--name", model.name, "--dir", layout.model(model).path]
                switch model.engine {
                case .llama:
                    try await Self.placePins([(.worker, layout.worker, 0o755)], missingMessage: "worker: not pinned in manifest", manifest: manifest, layout: layout)
                    Self.applyLlamaMetalEnvironment()
                    executable = layout.worker; if let lora { args += ["--lora", layout.adapterFile(lora).path] }
                case .vmlx:
                    try await runtimePacks.ensureInstalled(.vmlx)
                    try await Self.placePins([(.vmlxMetallib, layout.vmlxMetallib, 0o644), (.vmlxWorker, layout.vmlxWorker, 0o755)], missingMessage: "vmlx_worker: not bundled in this build", manifest: manifest, layout: layout)
                    executable = layout.vmlxWorker
                case .nano:
                    try await Self.placePins([(.nanoPreset, layout.nanoPreset, 0o644), (.nanoEngine, layout.nanoEngine, 0o755), (.nanoWorker, layout.nanoWorker, 0o755)], missingMessage: "nano_worker: not bundled in this build", manifest: manifest, layout: layout)
                    executable = layout.nanoWorker
                }
                try Task.checkCancellation()
                do { return try await WorkerChannel.start(executable: executable, arguments: args) }
                catch is CancellationError { throw CancellationError() } catch { throw Self.cannotStart(error) }
            } catch let failure as Failure {
                logger.error("Local Llama: \(failure.reason.rawValue, privacy: .public): \(failure.detail, privacy: .public)")
                ending.record(.failed(failure.reason)); throw failure
            }
        }
        let relay = Relay(resting: .init(after: restAfter, start: start, changed: { change.yield(.relay($0)) }))
        let follower = Task { for await c in changes { guard !Task.isCancelled else { return }; followLocal(c) } }
        local = Local(model: model.name, lora: lora?.name, relay: relay, ending: ending, follower: follower)
        return (relay, ending)
    }

    private func followLocal(_ change: LocalChange) {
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
        localEnding = Task { [before = localEnding, relay = local.relay] in await before?.value; await relay.finish() }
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
            try await runtimePacks.ensureInstalled(.linuxVM); try Task.checkCancellation()
            let findings = await Checks.run(manifest, layout, hardware: hardware, for: .torStartup)
            for case (_, let failure?) in findings { throw failure }
            let verified = Set(findings.map(\.0.name))
            for pin in manifest.pins where [Manifest.Part.kernel, .initrd].contains(pin.part) && verified.contains(pin.part.rawValue) {
                stack.environment[pin.part.rawValue] = pin.sha256
            }
            try await Self.placePins([(.worker, layout.worker, 0o755)], missingMessage: "worker: not pinned in manifest", manifest: manifest, layout: layout)
            try Task.checkCancellation()

            startStep = .tor
            let tor: Tor
            do { tor = try await Tor.start(executable: layout.url(.tor, in: manifest), data: layout.torData) }
            catch { throw Failure(.torUnavailable, "cannot start tor: \(error)") }
            stack.tor = tor; commands.append(tor.command); watch("tor", as: .torStopped) { await tor.exited() }
            guard tor.bootstrapped else { throw Failure(.torUnavailable, "tor did not bootstrap within 90 seconds of its start, or exited first") }
            try Task.checkCancellation()

            startStep = .rewriter
            let start: @Sendable () async throws -> WorkerChannel = { [executable = layout.worker, args = ["--name", manifest.model, "--dir", layout.model(manifest.rewordingModel).path]] in
                Self.applyLlamaMetalEnvironment()
                return try await WorkerChannel.start(executable: executable, arguments: args)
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
            let guest: Guest
            do {
                guest = try Guest(kernel: layout.url(.kernel, in: manifest), console: verification.console.fileHandleForWriting, bootFolder: layout.bootFiles, disk: disk)
                try await guest.prepare(base: layout.url(.initrd, in: manifest), cases: Verification.cases, model: manifest.model, relay: relay, tor: tor, cover: false, serve: true, door: door)
                stack.guest = guest; try await guest.start { verification.ended($0) }
            } catch { throw Failure(.guestFailed, "cannot start the guest: \(error)") }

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
        } catch let failure as Failure { fail(failure) } catch { startStep = nil }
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
            try Data(contentsOf: bundled).write(to: partial, options: .withoutOverwriting)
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
        case modelChanged?: Failure(.modelChanged, "the worker found the model's files differ from their pins: \(error)")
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
        Task {
            await prep?.value; await localEnding?.value
            let s = self.stack; self.stack = Stack(); resting = false; cover = nil; for w in s.watches { w.cancel() }
            try? await s.guest?.stop(); s.verification?.close(); await s.relay?.finish(); await s.tor?.stop()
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
