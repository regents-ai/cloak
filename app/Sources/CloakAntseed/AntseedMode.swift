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
        public let id: UUID, action: AntseedAction, title: String, startedAt: Date, owner: Wallet
        public var state: State, lines: [String], transactions: [URL]
    }

    @ObservationIgnored private let parts: Parts
    public private(set) var setup = Setup.checking; public private(set) var wallet = Wallet.unknown
    public private(set) var market: AntseedMarket?; public private(set) var marketFailure: AntseedFailure?; public private(set) var loadingMarket = false
    public private(set) var buyer = Run.off; public private(set) var buyerStatus: AntseedBuyerStatus?; public private(set) var models: [AntseedModel] = []
    public private(set) var modelsUnavailable = false
    public private(set) var balanceFailure: AntseedFailure?
    public private(set) var balance: AntseedBalance?; public private(set) var deposit: AntseedDeposits?; public private(set) var reply: Reply?
    public private(set) var seller = Run.off; public private(set) var sellerStatus: AntseedSellerStatus?; public private(set) var sellerConfig: AntseedSellerConfig?
    public private(set) var reach: AntseedReach?; public private(set) var localModels: [AntseedLocalModel] = []; public private(set) var sellerPaymentsOff = false
    public private(set) var ants: AntseedAntsStatus?; public private(set) var positions: AntseedPositions?; public private(set) var pools: AntseedPools?
    public private(set) var antsFailure: AntseedFailure?; public private(set) var loadingAnts = false
    public private(set) var dashboard = Run.off
    public var preview: [String]? {
        activity.first { if case .withdrawPreview = $0.action { true } else { false } }?.lines
    }
    public private(set) var log: [Role: [String]] = [:]; public private(set) var activity: [Entry] = []

    private var procs: [Role: AntseedProcess] = [:]; @ObservationIgnored private var startedAt: [Role: ContinuousClock.Instant] = [:]
    @ObservationIgnored private var busy: Set<String> = []; @ObservationIgnored private var due: [String: ContinuousClock.Instant] = [:]
    @ObservationIgnored private var marketRequest: UUID?
    @ObservationIgnored private var balanceRequest: UUID?
    @ObservationIgnored private var antsRequest: UUID?
    @ObservationIgnored private var question: Task<Void, Never>?
    @ObservationIgnored private var loop: Task<Void, Never>?

    public let colony: ColonyWorker

    public init(parts: Parts, colonyDefaults: UserDefaults? = nil) {
        self.parts = parts
        colony = ColonyWorker(parts: parts, defaults: colonyDefaults)
        adopt()
        if !procs.isEmpty, !parts.allowsCloud() || !parts.allowsServing() {
            Task { await enforce(allowsCloud: parts.allowsCloud(), allowsServing: parts.allowsServing()) }
        }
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

    public func owns(_ role: Role) -> Bool { procs[role] != nil }
    public var servingActive: Bool { owns(.seller) }
    public var restoredSeller: Bool { servingActive && startedAt[.seller] == nil }
    public var canUseWallet: Bool { address != nil && parts.allowsCloud() }
    public func state(of role: Role) -> Run { self[role] }
    public func stop(_ role: Role) async { await halt(role) }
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
        reap()
        if dashboard == .starting, overdue(.dashboard) {
            dashboard = .failed(AntseedFailure("Dashboard did not open", detail: "Stop it and open it again."))
        }
        if seller == .starting, address == nil, overdue(.seller) { seller = .on }
        if parts.allowsServing(), isDue("local", every: .seconds(30)) { await refreshModels() }
        await once("tool", lookUp)
        guard tool != nil, !Task.isCancelled else { return }
        if isDue("wallet", every: .seconds(30)) { await once("wallet", readWallet) }
        if sellerConfig == nil, isDue("config", every: .seconds(30)) { await once("config", readConfig) }
        guard parts.allowsCloud(), !Task.isCancelled else { return }
        await once("probe", probe)
        if buyer == .on || buyer == .outside, isDue("buyer", every: .seconds(15)) { await once("buyer", readBuyer) }
        if address != nil, due["seller"] == nil || [.starting, .on, .outside].contains(seller), isDue("seller", every: .seconds(15)) { await once("seller", readSeller) }
    }

    private func lookUp() async {
        do {
            let lookup = try await parts.find()
            guard !Task.isCancelled else { return }
            switch lookup {
            case .missing: setup = .missing
            case .outdated(let version): setup = .outdated(version)
            case .ready(let tool): setup = .ready(tool)
            }
        } catch { if !Task.isCancelled { setup = .unreadable(error) } }
    }

    private func adopt() {
        let saved = parts.loadProcesses()
        guard !saved.isEmpty else { return }
        for role in Role.allCases {
            guard let p = saved[role.rawValue], parts.isAlive(p) else { continue }
            procs[role] = p
            self[role] = role == .dashboard ? .failed(AntseedFailure("Reopen the dashboard", detail: "Stop the previous process first.")) : .on
        }
        save()
    }

    private func reap() {
        for (role, p) in procs where !parts.isAlive(p) {
            self[role] = self[role] == .starting ? .failed(AntseedFailure("Antseed stopped", detail: tail(role))) : .off
            procs[role] = nil
            if role == .buyer { clearBuyer() }
            if role == .seller { sellerStatus = nil }
            save()
        }
    }

    private struct Identity: Decodable { var address: String?; var encrypted: Bool? }
    public private(set) var readingWallet = true

    private func readWallet() async {
        readingWallet = true
        defer { readingWallet = false }
        let previous = wallet
        do {
            let first = try await read(["buyer", "identity", "list", "--json"], as: [Identity].self, gated: false).first
            wallet = first?.encrypted == true ? .locked : first?.address.map { .ready(address: $0) } ?? .missing
        } catch { if !Task.isCancelled { wallet = .unknown } }
        if previous != wallet {
            balanceRequest = nil; antsRequest = nil; loadingAnts = false
            balance = nil; balanceFailure = nil; deposit = nil
            ants = nil; pools = nil; positions = nil; antsFailure = nil
            reach = nil; sellerStatus = nil; due["seller"] = nil
        }
    }

    private func readConfig() async { if let config = try? await read(["config", "seller", "show"], as: AntseedSellerConfig.self, gated: false) { sellerConfig = config } }

    private func clearBuyer() {
        cancelQuestion()
        modelsUnavailable = false
        buyerStatus = nil; models = []; deposit = nil; due["buyer"] = nil
    }

    private func overdue(_ role: Role) -> Bool { (startedAt[role]?.duration(to: .now) ?? .zero) > .seconds(90) }

    private func probe() async {
        let child = procs[.buyer]
        let status = try? await loopback("/_antseed/status", as: AntseedBuyerStatus.self)
        guard !Task.isCancelled, parts.allowsCloud(), buyer != .stopping, procs[.buyer] == child else { return }
        if status?.ok == true {
            buyerStatus = status
            buyer = child != nil ? .on : .outside
        } else {
            clearBuyer()
            if buyer == .outside { buyer = .off }
            else if buyer == .on || (buyer == .starting && overdue(.buyer)) {
                buyer = .failed(AntseedFailure("Buyer not responding", detail: "Stop the buyer and try again."))
            }
        }
    }

    private struct Models: Decodable { var data: [AntseedModel] }

    private func readBuyer() async {
        let child = procs[.buyer], owner = wallet
        let list = try? await loopback("/v1/models", as: Models.self)
        guard !Task.isCancelled, parts.allowsCloud(), child == procs[.buyer], buyer == .on || buyer == .outside else { return }
        modelsUnavailable = list == nil
        if let list { models = list.data }
        let result = try? await loopback("/_antseed/deposits/status", as: AntseedDeposits.self)
        guard !Task.isCancelled, parts.allowsCloud(), child == procs[.buyer], wallet == owner, buyer == .on || buyer == .outside else { return }
        deposit = result
    }

    private func readSeller() async {
        let child = procs[.seller]
        let status = try? await read(["seller", "status", "--json"], as: AntseedSellerStatus.self)
        guard !Task.isCancelled, seller != .stopping, child == procs[.seller], parts.allowsServing() else { return }
        sellerStatus = status
        if status?.health?.running == true { seller = child != nil ? .on : .outside }
        else if seller == .outside { seller = .off }
        else if (seller == .on && status?.health?.running == false) || (seller == .starting && overdue(.seller)) {
            seller = .failed(AntseedFailure("Seller not responding", detail: "Stop the seller and check its log."))
        }
    }

    public func refreshMarket() async {
        guard parts.allowsCloud() else { marketFailure = AntseedFailure("Privacy mode", detail: Self.blocked); return }
        let request = UUID()
        marketRequest = request; loadingMarket = true
        defer { if marketRequest == request { loadingMarket = false; marketRequest = nil } }
        do {
            let response = try await parts.fetchMarket()
            guard !Task.isCancelled, marketRequest == request, parts.allowsCloud() else { return }
            if let market, response.updatedAt < market.updatedAt {
                marketFailure = AntseedFailure("Antscan returned an older snapshot")
            } else if response.status != "live" || response.updatedAt <= 0 {
                if market == nil { market = response }
                marketFailure = AntseedFailure("Antscan could not confirm current offers")
            } else {
                market = response; marketFailure = nil
            }
        } catch {
            if !Task.isCancelled, marketRequest == request, parts.allowsCloud() { marketFailure = error }
        }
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
        if !allowsCloud {
            marketRequest = nil; loadingMarket = false
            balanceRequest = nil; antsRequest = nil; loadingAnts = false
            clearBuyer()
        }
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
    }

    @discardableResult private func start(_ role: Role, _ arguments: [String], env: [String: String] = [:]) -> Bool {
        guard let tool, procs[role] == nil, self[role] != .outside else { return false }
        let (lines, sink) = AsyncStream.makeStream(of: String.self)
        do {
            let child = try parts.startNode(tool, arguments, env, { sink.yield($0) }, { _ in sink.finish() })
            procs[role] = child
            log[role] = []; self[role] = .starting; startedAt[role] = .now; due["wallet"] = nil; save()
            Task {
                for await line in lines where procs[role] == child && self[role] != .stopping { heard(line, role) }
                reap()
            }
            return true
        } catch { self[role] = .failed(error); return false }
    }

    private func halt(_ role: Role) async {
        guard let p = procs[role] else { return }
        self[role] = .stopping
        if role == .buyer { clearBuyer() }
        await parts.stop(p, role == .buyer ? .seconds(80) : .seconds(20))
        guard procs[role] == p else { return }
        reap()
        if procs[role] == p {
            self[role] = .failed(AntseedFailure("Stop unconfirmed", detail: "Antseed is still running. Retry Stop."))
        }
    }

    private func heard(_ line: String, _ role: Role) {
        var kept: String? = line
        if line.contains("#token=") {
            kept = nil
            if role == .dashboard, parts.allowsCloud(), let match = line.firstMatch(of: /http:\/\/127\.0\.0\.1:[0-9]+\S*/), let url = URL(string: String(match.output)) {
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

    public func cancelQuestion() {
        question?.cancel(); question = nil; reply = nil
    }

    public func ask(model: String, prompt: String) {
        guard parts.allowsCloud(), question == nil, models.contains(where: { $0.id == model }) else { return }
        reply = .asking
        question = Task {
            defer { if !Task.isCancelled { question = nil } }
            await requestReply(model: model, prompt: prompt)
        }
    }

    private func requestReply(model: String, prompt: String) async {
        do {
            let body = try JSONSerialization.data(withJSONObject: ["model": model, "messages": [["role": "user", "content": prompt]], "max_tokens": 512, "stream": false])
            let (status, data) = try await parts.local("/v1/chat/completions", body)
            guard !Task.isCancelled, parts.allowsCloud() else { return }
            let chat = try JSONDecoder().decode(Chat.self, from: data)
            if status == 200, let text = chat.choices?.first?.message?.content { reply = .answer(text) } else { reply = .failed(chat.error?.message ?? "Antseed answered \(status).") }
        } catch {
            guard !Task.isCancelled else { return }
            let failure = error as? AntseedFailure
            reply = .failed(failure?.detail ?? failure?.words ?? "Antseed's answer was unreadable.")
        }
    }

    public func refreshBalance() async {
        let request = UUID()
        balanceRequest = request
        do {
            let funds = try await read(["buyer", "balance", "--json"], as: AntseedBalance.self)
            guard balanceRequest == request else { return }
            balance = funds; balanceFailure = nil
        } catch {
            if balanceRequest == request, !Task.isCancelled { balance = nil; balanceFailure = error }
        }
    }

    public func refreshAnts() async {
        let request = UUID()
        antsRequest = request; loadingAnts = true
        defer { if antsRequest == request { loadingAnts = false } }
        do {
            let status = try await read(["ants", "status", "--json"], as: AntseedAntsStatus.self)
            guard antsRequest == request else { return }
            let holdings = try await read(["ants", "positions", "--json"], as: AntseedPositions.self)
            guard antsRequest == request else { return }
            let list = try await read(["ants", "pools", "--json"], as: AntseedPools.self)
            guard antsRequest == request else { return }
            ants = status; positions = holdings; pools = list; antsFailure = nil
        } catch {
            if antsRequest == request, !Task.isCancelled { ants = nil; positions = nil; pools = nil; antsFailure = error }
        }
    }

    public private(set) var sellerUpdate: Task<Void, Never>?
    public private(set) var sellerMessage: String?
    public private(set) var savingPlugin = false
    public var sellerFailure: AntseedFailure?

    public func changeSeller(_ success: String, plugin: Bool = false, action: @escaping @MainActor () async -> AntseedFailure?) {
        guard sellerUpdate == nil else { return }
        savingPlugin = plugin
        sellerFailure = nil
        sellerMessage = "Updating seller settings…"
        sellerUpdate = Task {
            sellerFailure = await action()
            sellerMessage = sellerFailure == nil ? success : nil
            if Task.isCancelled {
                sellerMessage = "Update interrupted. Check the listed services before retrying."
                sellerFailure = nil
            }
            sellerUpdate = nil
            savingPlugin = false
        }
    }

    public func cancelSellerUpdate() {
        sellerMessage = "Cancelling…"
        sellerUpdate?.cancel()
    }

    @discardableResult public func checkReach() async -> AntseedFailure? {
        reach = nil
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
            if let failure = await command(arguments, timeout: limit) {
                sellerConfig = nil; due["config"] = nil
                return failure
            }
        }
        return await reloadSellerConfig()
    }

    private func reloadSellerConfig() async -> AntseedFailure? {
        sellerConfig = nil; due["config"] = nil
        guard !Task.isCancelled else { return AntseedFailure("Update interrupted") }
        await readConfig()
        return sellerConfig == nil ? AntseedFailure("Check seller settings", detail: "Antseed accepted the change but did not return updated settings.") : nil
    }

    public func removeService(_ id: String) async -> AntseedFailure? {
        if let failure = await command(["config", "seller", "remove-service", "local-llm", id]) { return failure }
        return await reloadSellerConfig()
    }

    public static func validPublicAddress(_ address: String) -> Bool {
        guard let match = address.wholeMatch(of: /([A-Za-z0-9][A-Za-z0-9.\-]{0,252}):([0-9]{1,5})/), let port = Int(match.2) else { return false }
        return (1...65535).contains(port)
    }

    public func setPublicAddress(_ address: String) async -> AntseedFailure? {
        guard Self.validPublicAddress(address) else {
            return AntseedFailure("Check the address", detail: "Use the form host:port, with a port from 1 to 65535.")
        }
        if let failure = await command(["config", "seller", "set", "publicAddress", address]) { return failure }
        reach = nil
        return await reloadSellerConfig()
    }

    public func press(_ action: AntseedAction, title: String, reason: String, id: UUID = UUID()) async {
        guard let tool, action.valid, canUseWallet else { return }
        let owner = wallet
        if action.movesValue, !(await parts.authorize(reason)) { return }
        guard !Task.isCancelled, parts.allowsCloud(), self.tool == tool, owner == wallet else { return }
        activity.insert(Entry(id: id, action: action, title: title, startedAt: .now, owner: owner, state: .running, lines: [], transactions: []), at: 0)
        if activity.count > 50 { activity.removeLast(activity.count - 50) }
        let result = await parts.perform(tool, action)
        if let i = activity.firstIndex(where: { $0.id == id }) {
            activity[i].state = result.succeeded ? .succeeded : .failed; activity[i].lines = result.lines; activity[i].transactions = result.transactions
        }
        await once("wallet", readWallet); await refreshBalance()
        if action.arguments.first == "ants" { await refreshAnts() }
    }

    private func read<Answer: Decodable>(_ arguments: [String], as _: Answer.Type, gated: Bool = true, anyStatus: Bool = false) async throws(AntseedFailure) -> Answer {
        guard let tool else { throw AntseedFailure("Antseed missing") }
        guard !gated || address != nil else { throw AntseedFailure("No wallet", detail: "Antseed makes its wallet the first time it starts.") }
        guard !gated || parts.allowsCloud() else { throw AntseedFailure("Privacy mode", detail: Self.blocked) }
        let owner = wallet
        let out = try await parts.run(tool, arguments, .seconds(60))
        guard !Task.isCancelled, self.tool == tool, !gated || (parts.allowsCloud() && wallet == owner) else {
            throw AntseedFailure("Setup changed", detail: "Refresh after checking the wallet and privacy mode.")
        }
        return try Antseed.decode(out, as: Answer.self, anyStatus: anyStatus)
    }

    private func command(_ arguments: [String], timeout: Duration = .seconds(60)) async -> AntseedFailure? {
        guard !Task.isCancelled, parts.allowsServing() else { return AntseedFailure("Setup interrupted", detail: "Review the seller settings before retrying.") }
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
