import Foundation
import Observation

public struct AntseedLocalModel: Identifiable, Hashable, Sendable {
    public var server, baseURL, model: String
    public var id: String { baseURL + " " + model }
    public init(server: String, baseURL: String, model: String) {
        self.server = server
        self.baseURL = baseURL.replacing(/(\/v1)?\/?$/, with: "")
        self.model = model
    }
}

@MainActor @Observable
public final class AntseedMode {
    public struct Parts: Sendable {
        public var find: @Sendable () async throws(AntseedFailure) -> Antseed.Lookup
        public var run: @Sendable (Antseed.Tool, [String], Duration) async throws(AntseedFailure) -> Antseed.Output
        public var perform: @Sendable (Antseed.Tool, AntseedAction) async -> AntseedActionResult
        public var startNode: @Sendable (Antseed.Tool, [String], [String: String], @escaping @Sendable (String) -> Void, @escaping @Sendable (Int32) -> Void) throws(AntseedFailure) -> AntseedProcess
        public var isAlive: @Sendable (AntseedProcess) -> Bool
        public var stop: @Sendable (AntseedProcess, Duration) async -> Void
        public var local: @Sendable (String, Data?) async throws(AntseedFailure) -> (status: Int, data: Data)
        public var fetchMarket: @Sendable () async throws(AntseedFailure) -> AntseedMarket
        public var authorize: @Sendable (String) async -> Bool
        public var allowsCloud, allowsServing: @MainActor @Sendable () -> Bool
        public var localModels: @Sendable () async -> [AntseedLocalModel]
        public var openURL: @MainActor @Sendable (URL) -> Void
        public var loadProcesses: @MainActor @Sendable () -> [String: AntseedProcess]
        public var saveProcesses: @MainActor @Sendable ([String: AntseedProcess]) -> Void

        var colonyDirectories: [URL] = []

        public static func live(
            searchDirectories: [URL], authorize: @escaping @Sendable (String) async -> Bool,
            allowsCloud: @escaping @MainActor @Sendable () -> Bool, allowsServing: @escaping @MainActor @Sendable () -> Bool,
            localModels: @escaping @Sendable () async -> [AntseedLocalModel], openURL: @escaping @MainActor @Sendable (URL) -> Void,
            loadProcesses: @escaping @MainActor @Sendable () -> [String: AntseedProcess], saveProcesses: @escaping @MainActor @Sendable ([String: AntseedProcess]) -> Void
        ) -> Parts {
            Parts(
                find: { () async throws(AntseedFailure) in try await Antseed.find(searchDirectories: searchDirectories) },
                run: { tool, args, limit throws(AntseedFailure) in try await Antseed.run(tool, args, timeout: limit) },
                perform: { await Antseed.perform($0, $1) },
                startNode: { tool, args, env, line, exit throws(AntseedFailure) in try Antseed.start(tool, args, extraEnvironment: env, onLine: line, onExit: exit) },
                isAlive: { Antseed.isAlive($0) }, stop: { await Antseed.stop($0, grace: $1) },
                local: { path, body throws(AntseedFailure) in try await Antseed.local(path, body: body) },
                fetchMarket: { () async throws(AntseedFailure) in try await Antseed.fetchMarket() },
                authorize: authorize, allowsCloud: allowsCloud, allowsServing: allowsServing, localModels: localModels,
                openURL: openURL, loadProcesses: loadProcesses, saveProcesses: saveProcesses, colonyDirectories: searchDirectories)
        }
    }

    public enum Setup: Equatable, Sendable { case checking, missing, outdated(String), unreadable(AntseedFailure), ready(Antseed.Tool) }
    public enum Wallet: Equatable, Sendable { case unknown, missing, locked, ready(address: String) }
    public enum Run: Equatable, Sendable { case off, starting, on, stopping, outside, failed(AntseedFailure) }
    public enum Reply: Equatable, Sendable { case asking, answer(String), failed(String) }
    public enum Role: String, Codable, Sendable, CaseIterable { case buyer, seller, dashboard }

    public struct Entry: Identifiable, Equatable, Sendable {
        public enum State: Equatable, Sendable { case running, succeeded, failed }
        public let id: UUID, action: AntseedAction, title: String, startedAt: Date
        public var state: State, lines: [String], transactions: [URL]
    }

    @ObservationIgnored private let parts: Parts
    public private(set) var setup = Setup.checking; public private(set) var wallet = Wallet.unknown
    public private(set) var market: AntseedMarket?; public private(set) var marketFailure: AntseedFailure?; public private(set) var loadingMarket = false
    public private(set) var buyer = Run.off; public private(set) var buyerStatus: AntseedBuyerStatus?; public private(set) var models: [AntseedModel] = []
    public private(set) var balance: AntseedBalance?; public private(set) var deposit: AntseedDeposits?; public private(set) var reply: Reply?
    public private(set) var seller = Run.off; public private(set) var sellerStatus: AntseedSellerStatus?; public private(set) var sellerConfig: AntseedSellerConfig?
    public private(set) var reach: AntseedReach?; public private(set) var localModels: [AntseedLocalModel] = []; public private(set) var sellerPaymentsOff = false
    public private(set) var ants: AntseedAntsStatus?; public private(set) var positions: AntseedPositions?; public private(set) var pools: AntseedPools?
    public private(set) var antsFailure: AntseedFailure?; public private(set) var loadingAnts = false
    public private(set) var dashboard = Run.off; public private(set) var preview: [String]?
    public private(set) var log: [Role: [String]] = [:]; public private(set) var activity: [Entry] = []

    @ObservationIgnored private var procs: [Role: AntseedProcess] = [:]; @ObservationIgnored private var startedAt: [Role: ContinuousClock.Instant] = [:]
    @ObservationIgnored private var busy: Set<String> = []; @ObservationIgnored private var due: [String: ContinuousClock.Instant] = [:]
    @ObservationIgnored private var adopted = false; @ObservationIgnored private var loop: Task<Void, Never>?

    public let colony: ColonyWorker

    public init(parts: Parts, colonyDefaults: UserDefaults? = nil) {
        self.parts = parts
        colony = ColonyWorker(parts: parts, defaults: colonyDefaults)
    }

    public func refreshModels() async {
        await once("local") {
            let models = await parts.localModels()
            if !Task.isCancelled { localModels = models }
        }
    }

    public func stopServing() async {
        async let stopPool: Void = colony.stop()
        await stopSeller()
        await stopPool
    }

    public var servingActive: Bool { procs[.seller] != nil && (seller == .starting || seller == .on) }
    private var tool: Antseed.Tool? { if case .ready(let tool) = setup { tool } else { nil } }
    private var address: String? { if case .ready(let address) = wallet { address } else { nil } }
    private static let blocked = "Your privacy mode keeps Cloak off the Antseed network."

    public func open() {
        guard loop == nil else { return }
        due = [:]
        loop = Task {
            await withDiscardingTaskGroup { group in
                while !Task.isCancelled { group.addTask { await self.tick() }; try? await Task.sleep(for: .seconds(5)) }
            }
        }
    }

    public func close() { loop?.cancel(); loop = nil }

    public func recheck() async { due = [:]; await tick() }

    func tick() async {
        colony.reap()
        if parts.allowsServing(), isDue("local", every: .seconds(30)) { await refreshModels() }
        await once("tool", lookUp)
        guard tool != nil else { return }
        if !adopted { adopted = true; adopt() }
        reap()
        if isDue("wallet", every: .seconds(30)) { await once("wallet", readWallet) }
        if sellerConfig == nil, isDue("config", every: .seconds(30)) { await once("config", readConfig) }
        await once("probe", probe)
        if buyer == .on || buyer == .outside, isDue("buyer", every: .seconds(15)) { await once("buyer", readBuyer) }
        if address != nil, due["seller"] == nil || [.starting, .on, .outside].contains(seller), isDue("seller", every: .seconds(15)) { await once("seller", readSeller) }
    }

    private func lookUp() async {
        do {
            switch try await parts.find() {
            case .missing: setup = .missing
            case .outdated(let version): setup = .outdated(version)
            case .ready(let tool): setup = .ready(tool)
            }
        } catch { setup = .unreadable(error) }
    }

    private func adopt() {
        let saved = parts.loadProcesses()
        for role in Role.allCases { if let p = saved[role.rawValue], parts.isAlive(p) { procs[role] = p; self[role] = .on } }
        save()
    }

    private func reap() {
        for (role, p) in procs where !parts.isAlive(p) {
            self[role] = self[role] == .starting ? .failed(AntseedFailure("Antseed stopped", detail: tail(role))) : .off
            procs[role] = nil; save()
        }
    }

    private struct Identity: Decodable { var address: String?; var encrypted: Bool? }

    private func readWallet() async {
        do {
            let first = try await read(["buyer", "identity", "list", "--json"], as: [Identity].self, gated: false).first
            wallet = first?.encrypted == true ? .locked : first?.address.map { .ready(address: $0) } ?? .missing
        } catch { wallet = .unknown }
    }

    private func readConfig() async { if let config = try? await read(["config", "seller", "show"], as: AntseedSellerConfig.self, gated: false) { sellerConfig = config } }

    private func probe() async {
        let status = try? await loopback("/_antseed/status", as: AntseedBuyerStatus.self), mine = procs[.buyer] != nil
        buyerStatus = status
        guard buyer != .stopping else { return }
        if status?.ok == true { buyer = mine ? .on : .outside }
        else if buyer == .outside { buyer = .off }
        else if buyer == .starting, let since = startedAt[.buyer], since.duration(to: .now) > .seconds(90) { buyer = .failed(AntseedFailure("Antseed didn't start", detail: tail(.buyer))) }
    }

    private struct Models: Decodable { var data: [AntseedModel] }

    private func readBuyer() async {
        if let list = try? await loopback("/v1/models", as: Models.self) { models = list.data }
        if let status = try? await loopback("/_antseed/deposits/status", as: AntseedDeposits.self) { deposit = status }
    }

    private func readSeller() async {
        guard let status = try? await read(["seller", "status", "--json"], as: AntseedSellerStatus.self) else { return }
        sellerStatus = status
        guard seller != .stopping else { return }
        if status.health?.running == true { seller = procs[.seller] != nil ? .on : .outside } else if seller == .outside { seller = .off }
    }

    public func refreshMarket() async {
        guard parts.allowsCloud() else { marketFailure = AntseedFailure("Privacy mode", detail: Self.blocked); return }
        loadingMarket = true; defer { loadingMarket = false }
        do { market = try await parts.fetchMarket(); marketFailure = nil } catch { marketFailure = error }
    }

    public func startBuyer() { if parts.allowsCloud() { start(.buyer, ["buyer", "start"]) } }

    public func startSeller(paymentsOff: Bool) {
        if parts.allowsServing(), start(.seller, ["seller", "start"], env: paymentsOff ? ["ANTSEED_ENABLE_SETTLEMENT": "false"] : [:]) { sellerPaymentsOff = paymentsOff }
    }

    public func openDashboard() { if parts.allowsCloud() { start(.dashboard, ["ants", "--no-open"]) } }

    public func stopBuyer() async { await halt(.buyer) }
    public func stopSeller() async { await halt(.seller) }
    public func stopDashboard() async { await halt(.dashboard) }

    public func enforce(allowsCloud: Bool, allowsServing: Bool) async {
        await withDiscardingTaskGroup { group in
            if !allowsCloud || !allowsServing {
                group.addTask { await self.colony.stop(reason: "Privacy mode changed. Choose All modes to share again.") }
            }
            if !allowsServing { group.addTask { await self.halt(.seller) } }
            if !allowsCloud { group.addTask { await self.halt(.buyer) }; group.addTask { await self.halt(.dashboard) } }
        }
    }

    public func stopForQuit() async {
        await withDiscardingTaskGroup { group in
            group.addTask { await self.colony.stop() }
            for role in Role.allCases { group.addTask { await self.halt(role) } }
        }
        procs = [:]; save()
    }

    @discardableResult private func start(_ role: Role, _ arguments: [String], env: [String: String] = [:]) -> Bool {
        guard let tool, procs[role] == nil, self[role] != .outside else { return false }
        let (lines, sink) = AsyncStream.makeStream(of: String.self)
        do {
            procs[role] = try parts.startNode(tool, arguments, env, { sink.yield($0) }, { _ in sink.finish() })
            log[role] = []; self[role] = .starting; startedAt[role] = .now; due["wallet"] = nil; save()
            Task { for await line in lines { heard(line, role) }; reap() }
            return true
        } catch { self[role] = .failed(error); return false }
    }

    private func halt(_ role: Role) async {
        guard let p = procs[role] else { return }
        self[role] = .stopping
        await parts.stop(p, role == .buyer ? .seconds(80) : .seconds(20))
        guard procs[role] == p else { return }
        self[role] = .off; procs[role] = nil; save()
    }

    private func heard(_ line: String, _ role: Role) {
        var kept: String? = line
        if line.contains("#token=") {
            kept = nil
            if role == .dashboard, let match = line.firstMatch(of: /http:\/\/127\.0\.0\.1:[0-9]+\S*/), let url = URL(string: String(match.output)) {
                parts.openURL(url); dashboard = .on; kept = "Dashboard opened in your browser"
            }
        }
        guard let kept else { return }
        log[role, default: []].append(kept)
        if let count = log[role]?.count, count > 200 { log[role]?.removeFirst(count - 200) }
    }

    private struct Chat: Decodable {
        struct Choice: Decodable { struct Message: Decodable { var content: String? }; var message: Message? }
        struct Problem: Decodable { var message: String? }
        var choices: [Choice]?; var error: Problem?
    }

    public func ask(model: String, prompt: String) async {
        guard parts.allowsCloud() else { reply = .failed(Self.blocked); return }
        reply = .asking
        do {
            let body = try JSONSerialization.data(withJSONObject: ["model": model, "messages": [["role": "user", "content": prompt]], "max_tokens": 512, "stream": false])
            let (status, data) = try await parts.local("/v1/chat/completions", body)
            let chat = try JSONDecoder().decode(Chat.self, from: data)
            if status == 200, let text = chat.choices?.first?.message?.content { reply = .answer(text) } else { reply = .failed(chat.error?.message ?? "Antseed answered \(status).") }
        } catch let failure as AntseedFailure { reply = .failed(failure.detail ?? failure.words) } catch { reply = .failed("Antseed's answer was unreadable.") }
    }

    public func refreshBalance() async {
        await once("balance") { if let found = try? await read(["buyer", "balance", "--json"], as: AntseedBalance.self) { balance = found } }
    }

    public func refreshAnts() async {
        await once("ants") {
            loadingAnts = true; defer { loadingAnts = false }
            do throws(AntseedFailure) {
                ants = try await read(["ants", "status", "--json"], as: AntseedAntsStatus.self)
                positions = try await read(["ants", "positions", "--json"], as: AntseedPositions.self)
                pools = try await read(["ants", "pools", "--json"], as: AntseedPools.self)
                antsFailure = nil
            } catch { antsFailure = error }
        }
    }

    @discardableResult public func checkReach() async -> AntseedFailure? {
        do { reach = try await read(["seller", "doctor", "--json"], as: AntseedReach.self, anyStatus: true); return nil } catch { return error }
    }

    public func saveService(model: AntseedLocalModel, inputUsd: String, outputUsd: String) async -> AntseedFailure? {
        guard parts.allowsServing() else { return AntseedFailure("Privacy mode", detail: Self.blocked) }
        guard let input = AntseedAction.decimal(inputUsd, decimals: 6), let output = AntseedAction.decimal(outputUsd, decimals: 6) else {
            return AntseedFailure("Check the prices", detail: "Use dollars per million tokens, with up to 6 decimal places.")
        }
        let provider = sellerConfig?.providers?["local-llm"] == nil ? [(["config", "seller", "add-provider", "local-llm", "--plugin", "local-llm", "--base-url", model.baseURL], Duration.seconds(300))] : []
        let service = ["config", "seller", "add-service", "local-llm", model.model, "--input", input, "--output", output, "--base-url", model.baseURL, "--categories", "chat"]
        for (arguments, limit) in provider + [(service, .seconds(60)), (["seller", "settings", "set", "--max-buyers", "1"], .seconds(60))] {
            if let failure = await command(arguments, timeout: limit) { return failure }
        }
        await readConfig(); return nil
    }

    public func removeService(_ id: String) async -> AntseedFailure? {
        if let failure = await command(["config", "seller", "remove-service", "local-llm", id]) { return failure }
        await readConfig(); return nil
    }

    public func setPublicAddress(_ address: String) async -> AntseedFailure? {
        guard let match = address.wholeMatch(of: /([A-Za-z0-9][A-Za-z0-9.\-]{0,252}):([0-9]{1,5})/), let port = Int(match.2), (1...65535).contains(port) else {
            return AntseedFailure("Check the address", detail: "Use the form host:port, with a port from 1 to 65535.")
        }
        if let failure = await command(["config", "seller", "set", "publicAddress", address]) { return failure }
        await readConfig(); return nil
    }

    public func press(_ action: AntseedAction, title: String, reason: String) async {
        guard let tool, action.valid, parts.allowsCloud() else { return }
        if action.movesValue, !(await parts.authorize(reason)) { return }
        let id = UUID()
        activity.insert(Entry(id: id, action: action, title: title, startedAt: .now, state: .running, lines: [], transactions: []), at: 0)
        if activity.count > 50 { activity.removeLast(activity.count - 50) }
        let result = await parts.perform(tool, action)
        if let i = activity.firstIndex(where: { $0.id == id }) {
            activity[i].state = result.succeeded ? .succeeded : .failed; activity[i].lines = result.lines; activity[i].transactions = result.transactions
        }
        if case .withdrawPreview = action { preview = result.lines }
        await once("wallet", readWallet); await refreshBalance()
        if action.arguments.first == "ants" { await refreshAnts() }
    }

    private func read<Answer: Decodable>(_ arguments: [String], as _: Answer.Type, gated: Bool = true, anyStatus: Bool = false) async throws(AntseedFailure) -> Answer {
        guard let tool else { throw AntseedFailure("Antseed missing") }
        guard !gated || address != nil else { throw AntseedFailure("No wallet", detail: "Antseed makes its wallet the first time it starts.") }
        guard !gated || parts.allowsCloud() else { throw AntseedFailure("Privacy mode", detail: Self.blocked) }
        let out = try await parts.run(tool, arguments, .seconds(60))
        return try Antseed.decode(out, as: Answer.self, anyStatus: anyStatus)
    }

    private func command(_ arguments: [String], timeout: Duration = .seconds(60)) async -> AntseedFailure? {
        guard let tool else { return AntseedFailure("Antseed missing") }
        do {
            let out = try await parts.run(tool, arguments, timeout)
            return out.status == 0 ? nil : AntseedFailure("Antseed refused", detail: Antseed.lastLine(out))
        } catch { return error }
    }

    private func loopback<Answer: Decodable>(_ path: String, as _: Answer.Type) async throws -> Answer {
        let (status, data) = try await parts.local(path, nil)
        guard status == 200 else { throw AntseedFailure("Antseed answered \(status)") }
        return try JSONDecoder().decode(Answer.self, from: data)
    }

    private func once(_ kind: String, _ work: @MainActor () async -> Void) async {
        guard busy.insert(kind).inserted else { return }
        await work(); busy.remove(kind)
    }

    private func isDue(_ kind: String, every interval: Duration) -> Bool {
        if let last = due[kind], last.duration(to: .now) < interval { return false }
        due[kind] = .now; return true
    }

    private func tail(_ role: Role) -> String { (log[role] ?? []).suffix(12).joined(separator: "\n") }
    private func save() { parts.saveProcesses(Dictionary(uniqueKeysWithValues: procs.map { ($0.key.rawValue, $0.value) })) }

    private subscript(role: Role) -> Run {
        get { switch role { case .buyer: buyer; case .seller: seller; case .dashboard: dashboard } }
        set { switch role { case .buyer: buyer = newValue; case .seller: seller = newValue; case .dashboard: dashboard = newValue } }
    }
}
