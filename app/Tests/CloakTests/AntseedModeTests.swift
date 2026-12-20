@testable import CloakAntseed
import Foundation
import Synchronization
import Testing

private final class Stub: Sendable {
    struct State {
        var commands: [[String]] = [], answers: [String: Antseed.Output] = [:], endpoints: [String: (Int, String)] = [:]
        var allow = true, reasons: [String] = [], performed: [AntseedAction] = [], inFlight = 0, mostInFlight = 0, result = AntseedActionResult(succeeded: true, output: "Done")
        var starts: [(arguments: [String], env: [String: String])] = [], lines: [Int32: @Sendable (String) -> Void] = [:], exits: [Int32: @Sendable (Int32) -> Void] = [:]
        var alive: Set<Int32> = [], stops: [(process: AntseedProcess, grace: Duration)] = [], opened: [URL] = [], saved: [String: AntseedProcess] = [:]
        var cloud = true, serving = true, nextPid: Int32 = 100
    }
    let state = Mutex(State())
    static let tool = Antseed.Tool(binary: URL(filePath: "/nonexistent/antseed"), version: "0.1.278", path: "/usr/bin")

    init(wallet: String? = "0x1111111111111111111111111111111111111111") {
        state.withLock { $0.answers["buyer identity list --json"] = Self.out(#"[{"name":"default","address":\#(wallet.map { "\"\($0)\"" } ?? "null")}]"#) }
    }

    static func out(_ stdout: String, status: Int32 = 0, stderr: String = "") -> Antseed.Output { Antseed.Output(status: status, stdout: stdout, stderr: stderr) }
    func with<T: Sendable>(_ body: @Sendable (inout State) -> T) -> T { state.withLock { body(&$0) } }
    func say(_ pid: Int32, _ lines: [String]) { let line = self.with { $0.lines[pid] }!; lines.forEach(line) }
    func end(_ pid: Int32) { let exit = self.with { $0.alive.remove(pid); return $0.exits[pid] }!; exit(1) }

    var parts: AntseedMode.Parts {
        AntseedMode.Parts(
            find: { .ready(Stub.tool) },
            run: { _, args, _ in self.with { $0.commands.append(args); return $0.answers[args.joined(separator: " ")] ?? Stub.out("{}") } },
            perform: { _, action in
                self.with { $0.performed.append(action); $0.inFlight += 1; $0.mostInFlight = max($0.mostInFlight, $0.inFlight) }
                try? await Task.sleep(for: .milliseconds(150))
                return self.with { $0.inFlight -= 1; return $0.result }
            },
            startNode: { _, args, env, line, exit in
                self.with { s in s.nextPid += 1; s.starts.append((args, env)); s.lines[s.nextPid] = line; s.exits[s.nextPid] = exit; s.alive.insert(s.nextPid); return AntseedProcess(pid: s.nextPid, started: 7) }
            },
            isAlive: { p in self.with { $0.alive.contains(p.pid) } },
            stop: { p, grace in self.with { $0.stops.append((p, grace)); $0.alive.remove(p.pid) } },
            local: { path, _ throws(AntseedFailure) in
                guard let answer = self.with({ $0.endpoints[path] }) else { throw AntseedFailure("Not answering") }
                return (answer.0, Data(answer.1.utf8))
            },
            fetchMarket: { () async throws(AntseedFailure) in throw AntseedFailure("Offline") },
            authorize: { reason in self.with { $0.reasons.append(reason); return $0.allow } },
            allowsCloud: { self.with { $0.cloud } }, allowsServing: { self.with { $0.serving } }, localModels: { [] },
            openURL: { url in self.with { $0.opened.append(url) } }, loadProcesses: { self.with { $0.saved } }, saveProcesses: { saved in self.with { $0.saved = saved } })
    }
}

@MainActor @Suite(.timeLimit(.minutes(1)))
struct AntseedModeTests {
    private nonisolated static let hash = "0x" + String(repeating: "ef56", count: 16)

    private func ready(_ stub: Stub) async -> AntseedMode {
        let mode = AntseedMode(parts: stub.parts); await mode.tick(); return mode
    }

    private func eventually(_ condition: () -> Bool) async {
        for _ in 0..<200 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
    }

    @Test(arguments: [
        (#"[{"name":"default","address":null}]"#, AntseedMode.Wallet.missing),
        (#"[{"name":"default","address":null,"encrypted":true}]"#, .locked),
        (#"[{"name":"default","address":"0x2222222222222222222222222222222222222222","encrypted":true}]"#, .locked),
    ])
    func readsThatMakeAWalletWaitForOne(_ identity: String, _ wallet: AntseedMode.Wallet) async {
        let stub = Stub(); stub.with { $0.answers["buyer identity list --json"] = Stub.out(identity) }
        let mode = await ready(stub)
        await mode.refreshAnts(); await mode.refreshBalance(); _ = await mode.checkReach()
        #expect(mode.wallet == wallet); #expect(mode.antsFailure?.words == "No wallet")
        #expect(stub.with { $0.commands } == [["buyer", "identity", "list", "--json"], ["config", "seller", "show"]])
    }

    @Test func aReadyWalletOpensTheWalletReads() async {
        let stub = Stub(), mode = await ready(stub)
        await mode.refreshAnts(); await mode.refreshBalance()
        #expect(mode.wallet == .ready(address: "0x1111111111111111111111111111111111111111")); #expect(mode.antsFailure == nil)
        #expect(stub.with { $0.commands }.map { $0.joined(separator: " ") } == [
            "buyer identity list --json", "config seller show", "seller status --json",
            "ants status --json", "ants positions --json", "ants pools --json", "buyer balance --json",
        ])
    }

    @Test func aPrivacyModeWithoutAntseedKeepsItsToolOffTheNetwork() async {
        let stub = Stub(); stub.with { $0.cloud = false; $0.serving = false }
        let mode = await ready(stub)
        await mode.refreshAnts(); await mode.refreshBalance(); _ = await mode.checkReach()
        await mode.press(.claimRewards, title: "Claim", reason: "Claim rewards")
        let refused = await mode.saveService(model: AntseedLocalModel(server: "Ollama", baseURL: "http://localhost:11434", model: "qwen3"), inputUsd: "0", outputUsd: "0")
        #expect(mode.antsFailure?.words == "Privacy mode"); #expect(refused?.words == "Privacy mode")
        #expect(stub.with { $0.performed }.isEmpty); #expect(stub.with { $0.reasons }.isEmpty); #expect(mode.activity.isEmpty)
        #expect(stub.with { $0.commands } == [["buyer", "identity", "list", "--json"], ["config", "seller", "show"]])
    }

    @Test func aDeclinedApprovalRunsAndRecordsNothing() async {
        let stub = Stub(); stub.with { $0.allow = false }
        let mode = await ready(stub)
        await mode.press(.buyerWithdraw(usdc: "5"), title: "Withdraw", reason: "Withdraw 5 USDC")
        #expect(stub.with { $0.reasons } == ["Withdraw 5 USDC"]); #expect(stub.with { $0.performed }.isEmpty); #expect(mode.activity.isEmpty)
    }

    @Test func anApprovedPressRecordsItsTransaction() async throws {
        let stub = Stub(); stub.with { $0.result = AntseedActionResult(succeeded: true, output: "Claimed\nTransaction: \(Self.hash)") }
        let mode = await ready(stub)
        await mode.press(.claimRewards, title: "Claim", reason: "Claim rewards")
        let entry = try #require(mode.activity.first)
        #expect(mode.activity.count == 1); #expect(entry.state == .succeeded); #expect(entry.title == "Claim"); #expect(entry.action == .claimRewards)
        #expect(entry.transactions == [URL(string: "https://basescan.org/tx/\(Self.hash)")!]); #expect(entry.lines.first == "Claimed")
        #expect(stub.with { $0.commands }.contains(["ants", "pools", "--json"]))
    }

    @Test func overlappingPressesBothRun() async {
        let stub = Stub(), mode = await ready(stub)
        async let first: Void = mode.press(.claimRewards, title: "Claim", reason: "Claim rewards")
        async let second: Void = mode.press(.claimRewards, title: "Claim", reason: "Claim rewards")
        _ = await (first, second)
        #expect(stub.with { $0.performed } == [.claimRewards, .claimRewards]); #expect(stub.with { $0.mostInFlight } == 2)
        #expect(mode.activity.count == 2); #expect(mode.activity.allSatisfy { $0.state == .succeeded }); #expect(Set(mode.activity.map(\.id)).count == 2)
    }

    @Test func invalidDetailsRunNothing() async {
        let stub = Stub(), mode = await ready(stub)
        await mode.press(.stake(ants: "0", agent: 3, epochs: 4), title: "Stake", reason: "Stake")
        #expect(stub.with { $0.reasons }.isEmpty); #expect(stub.with { $0.performed }.isEmpty); #expect(mode.activity.isEmpty)
    }

    @Test func aWithdrawPreviewSkipsApprovalAndFillsThePreview() async {
        let stub = Stub(); stub.with { $0.result = AntseedActionResult(succeeded: true, output: "Position 3: 500 ANTS\nBurn: 25%") }
        let mode = await ready(stub)
        await mode.press(.withdrawPreview(positions: [3]), title: "Preview", reason: "")
        #expect(stub.with { $0.reasons }.isEmpty); #expect(stub.with { $0.performed } == [.withdrawPreview(positions: [3])]); #expect(mode.preview == ["Position 3: 500 ANTS", "Burn: 25%"])
    }

    @Test func aStartedBuyerTurnsOnOnceItAnswers() async throws {
        let stub = Stub(), mode = await ready(stub)
        mode.startBuyer()
        #expect(mode.buyer == .starting); #expect(stub.with { $0.starts.map(\.arguments) } == [["buyer", "start"]]); #expect(stub.with { $0.starts.first?.env } == [:])
        #expect(stub.with { $0.saved["buyer"] } == AntseedProcess(pid: 101, started: 7))
        stub.with { $0.endpoints["/_antseed/status"] = (200, #"{"ok":true,"peerCount":2,"discovering":false,"uptimeMs":1200}"#) }
        await mode.tick()
        #expect(mode.buyer == .on); #expect(mode.buyerStatus?.peerCount == 2)
    }

    @Test func aBuyerCloakDidNotStartIsLeftAlone() async {
        let stub = Stub(); stub.with { $0.endpoints["/_antseed/status"] = (200, #"{"ok":true}"#) }
        let mode = await ready(stub)
        #expect(mode.buyer == .outside)
        await mode.stopBuyer(); mode.startBuyer()
        #expect(stub.with { $0.stops }.isEmpty); #expect(stub.with { $0.starts }.isEmpty); #expect(mode.buyer == .outside)
        stub.with { $0.endpoints = [:] }; await mode.tick()
        #expect(mode.buyer == .off)
    }

    @Test func privacyModeRefusesAndStopsTheBuyer() async {
        let stub = Stub(); stub.with { $0.cloud = false }
        let mode = await ready(stub)
        mode.startBuyer(); await mode.refreshMarket()
        #expect(stub.with { $0.starts }.isEmpty); #expect(mode.buyer == .off); #expect(mode.marketFailure?.words == "Privacy mode")
        stub.with { $0.cloud = true }; mode.startBuyer(); mode.openDashboard()
        await mode.enforce(allowsCloud: false, allowsServing: true)
        #expect(stub.with { $0.stops.map(\.process.pid) }.sorted() == [101, 102]); #expect(stub.with { $0.stops.first { $0.process.pid == 101 }?.grace } == .seconds(80))
        #expect(mode.buyer == .off); #expect(mode.dashboard == .off); #expect(stub.with { $0.saved }.isEmpty)
    }

    @Test func savedProcessesAreAdoptedOnlyWhileAlive() async {
        let seller = AntseedProcess(pid: 41, started: 9), buyer = AntseedProcess(pid: 42, started: 9), stub = Stub()
        stub.with { $0.saved = ["seller": seller, "buyer": buyer]; $0.alive = [41] }
        let mode = await ready(stub)
        #expect(mode.seller == .on); #expect(mode.buyer == .off); #expect(stub.with { $0.saved } == ["seller": seller]); #expect(mode.servingActive)
        await mode.stopSeller()
        #expect(stub.with { $0.stops.map(\.process) } == [seller]); #expect(stub.with { $0.stops.map(\.grace) } == [.seconds(20)])
        #expect(mode.seller == .off); #expect(stub.with { $0.saved }.isEmpty); #expect(!mode.servingActive)
    }

    @Test func sellerPaymentsSwitchIsPassedExactly() async {
        let stub = Stub(), mode = await ready(stub)
        mode.startSeller(paymentsOff: true)
        await eventually { stub.with { $0.starts.count } == 1 }
        #expect(stub.with { $0.starts.last?.env } == ["ANTSEED_ENABLE_SETTLEMENT": "false"]); #expect(stub.with { $0.starts.last?.arguments } == ["seller", "start"]); #expect(mode.sellerPaymentsOff)
        await mode.stopSeller(); mode.startSeller(paymentsOff: false)
        await eventually { stub.with { $0.starts.count } == 2 }
        #expect(stub.with { $0.starts.count } == 2); #expect(stub.with { $0.starts.last?.env } == [:]); #expect(!mode.sellerPaymentsOff)
    }

    @Test func aSellerThatQuitsWhileStartingShowsWhy() async {
        let stub = Stub(), mode = await ready(stub)
        mode.startSeller(paymentsOff: false)
        await eventually { stub.with { $0.starts.count } == 1 }
        let lines = (1...14).map { "line \($0)" }
        stub.say(101, lines); stub.end(101)
        await eventually { mode.seller != .starting }
        #expect(mode.seller == .failed(AntseedFailure("Antseed stopped", detail: lines.suffix(12).joined(separator: "\n")))); #expect(stub.with { $0.saved }.isEmpty)
    }

    @Test func servingNeedsPermission() async {
        let stub = Stub(); stub.with { $0.serving = false }
        let mode = await ready(stub)
        mode.startSeller(paymentsOff: false)
        #expect(stub.with { $0.starts }.isEmpty); #expect(mode.seller == .off)
    }

    @Test(arguments: [false, true])
    func savingAServiceRunsItsStepsInOrder(_ hasProvider: Bool) async {
        let stub = Stub()
        if hasProvider { stub.with { $0.answers["config seller show"] = Stub.out(#"{"maxConcurrentBuyers":1,"providers":{"local-llm":{"plugin":"local-llm","services":{}}}}"#) } }
        let mode = await ready(stub); stub.with { $0.commands = [] }
        let model = AntseedLocalModel(server: "Ollama", baseURL: "http://localhost:11434", model: "qwen3.5:9b")
        #expect(await mode.saveService(model: model, inputUsd: "0", outputUsd: "0.400001") == nil)
        let provider = [["config", "seller", "add-provider", "local-llm", "--plugin", "local-llm", "--base-url", "http://localhost:11434"]]
        #expect(stub.with { $0.commands } == (hasProvider ? [] : provider) + [
            ["config", "seller", "add-service", "local-llm", "qwen3.5:9b", "--input", "0", "--output", "0.400001", "--base-url", "http://localhost:11434", "--categories", "chat"],
            ["seller", "settings", "set", "--max-buyers", "1"], ["config", "seller", "show"],
        ])
    }

    @Test func savingAServiceStopsAtTheFirstRefusal() async {
        let stub = Stub(), mode = await ready(stub)
        let service = "config seller add-service local-llm m --input 1 --output 2 --base-url http://localhost:1234 --categories chat"
        stub.with { $0.answers[service] = Stub.out("", status: 1, stderr: "Unknown model m"); $0.commands = [] }
        let failure = await mode.saveService(model: AntseedLocalModel(server: "LM Studio", baseURL: "http://localhost:1234", model: "m"), inputUsd: "1", outputUsd: "2")
        #expect(failure?.detail == "Unknown model m"); #expect(stub.with { $0.commands.count } == 2); #expect(stub.with { $0.commands.last?.joined(separator: " ") } == service)
        for (input, output) in [("-1", "1"), ("1.1234567", "1"), ("1", "abc"), ("", "1")] {
            #expect(await mode.saveService(model: AntseedLocalModel(server: "x", baseURL: "http://localhost:1", model: "m"), inputUsd: input, outputUsd: output)?.words == "Check the prices")
        }
        #expect(stub.with { $0.commands.count } == 2)
    }

    @Test func publicAddressMustBeHostAndPort() async {
        let stub = Stub(), mode = await ready(stub); stub.with { $0.commands = [] }
        for bad in ["", "host", "host:0", "host:65536", "-x:80", "a b:80", "h;rm:80", "h:80 ", "[::1]:80", "h:8a"] {
            #expect(await mode.setPublicAddress(bad)?.words == "Check the address")
        }
        #expect(stub.with { $0.commands }.isEmpty)
        #expect(await mode.setPublicAddress("203.0.113.7:6882") == nil)
        #expect(stub.with { $0.commands.first } == ["config", "seller", "set", "publicAddress", "203.0.113.7:6882"])
    }

    @Test func theDashboardOpensWithoutKeepingItsToken() async {
        let stub = Stub(), mode = await ready(stub)
        mode.openDashboard()
        #expect(stub.with { $0.starts.first?.arguments } == ["ants", "--no-open"]); #expect(mode.dashboard == .starting)
        stub.say(101, ["Starting dashboard", "Dashboard ready at http://127.0.0.1:3118/#token=s3cret."])
        await eventually { mode.log[.dashboard]?.count == 2 }
        #expect(mode.dashboard == .on); #expect(stub.with { $0.opened } == [URL(string: "http://127.0.0.1:3118/#token=s3cret")!])
        #expect(mode.log[.dashboard] == ["Starting dashboard", "Dashboard opened in your browser"])
        // Repeat #token= line after dashboard is already .on must not reopen browser
        stub.say(101, ["Dashboard ready at http://127.0.0.1:3118/#token=s3cret"])
        try? await Task.sleep(for: .milliseconds(30))
        #expect(stub.with { $0.opened }.count == 1)
    }

    @Test func emptyOrWhitespaceWalletAddressIsMissingNotReady() async {
        let stub = Stub(); stub.with { $0.answers["buyer identity list --json"] = Stub.out(#"[{"name":"default","address":"   "}]"#) }
        let mode = await ready(stub)
        #expect(mode.wallet == .missing)
        #expect(!mode.canUseWallet)
    }

    @Test func concurrentHaltCoalescesIntoSingleStopCall() async {
        let stub = Stub(), mode = await ready(stub)
        mode.startSeller(paymentsOff: true)
        await eventually { stub.with { $0.starts.count } == 1 }
        async let first: Void = mode.stopSeller()
        async let second: Void = mode.stopSeller()
        _ = await (first, second)
        #expect(stub.with { $0.stops.count } == 1)
        #expect(mode.seller == .off)
        #expect(!mode.sellerPaymentsOff)
    }

    @Test func emptyContentOnHttp200ReportsHelpfulFailureInsteadOfBlankAnswer() async {
        let stub = Stub()
        stub.with {
            $0.endpoints["/_antseed/status"] = (200, #"{"ok":true}"#)
            $0.endpoints["/v1/models"] = (200, #"{"data":[{"id":"qwen3.5-9b","name":"Qwen3.5 9B"}]}"#)
            $0.endpoints["/v1/chat/completions"] = (200, #"{"choices":[{"message":{"content":"   "}}]}"#)
        }
        let mode = await ready(stub)
        mode.ask(model: "qwen3.5-9b", prompt: "  hi  ")
        await eventually { if case .failed = mode.reply { true } else { false } }
        guard case .failed(let msg) = mode.reply else { Issue.record("Expected failed reply"); return }
        #expect(msg.contains("empty answer"))
    }

    @Test func cancelSellerUpdateWhenIdleDoesNotStickCancellingMessage() async {
        let stub = Stub(), mode = await ready(stub)
        mode.cancelSellerUpdate()
        #expect(mode.sellerMessage == nil)
        #expect(!mode.cancellingSellerUpdate)
    }

    @Test func enforceCancelsMarketRefreshAndSellerUpdateAndStopForQuitCleansUp() async {
        let stub = Stub(), mode = await ready(stub)
        mode.startBuyer()
        mode.changeSeller("Done") {
            try? await Task.sleep(for: .seconds(5))
            return nil
        }
        await mode.enforce(allowsCloud: false, allowsServing: false)
        #expect(mode.buyer == .off)
        #expect(!mode.loadingMarket)
        await eventually { mode.sellerUpdate == nil }
        #expect(mode.sellerUpdate == nil)
        await mode.stopForQuit()
        #expect(mode.buyer == .off)
    }

    @Test func colonyWorkerNormalizesPoolUrlAndPreservesUnverifiedWarningAcrossReconnect() async throws {
        let stub = Stub()
        let model = AntseedLocalModel(server: "Ollama", baseURL: "http://127.0.0.1:11434", model: "qwen3.5:9b")
        let mockTransport = MockColonyTransport()
        let crypto = LiveColonyCryptoClient()
        let testKeys = try ColonyWorkerKeys.ephemeral(
            privateKeyHex: "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
            crypto: crypto
        )
        var parts = stub.parts
        parts.localModels = { [model] }
        parts.colonyCrypto = crypto
        parts.colonyTransport = mockTransport
        parts.colonyKeyLoader = { _ in testKeys }
        parts.colonyChainFactory = { urls in
            ColonyChainClient(rpcURLs: urls, timeout: 2, crypto: crypto) { _, body, _ in
                let req = (try? JSONSerialization.jsonObject(with: body) as? [String: Any]) ?? [:]
                let method = req["method"] as? String ?? ""
                if method == "eth_chainId" { return Data(#"{"jsonrpc":"2.0","id":1,"result":"0x2105"}"#.utf8) }
                return Data(#"{"jsonrpc":"2.0","id":1,"result":"0x"}"#.utf8) // no contract -> unverified warning
            }
        }
        let mode = AntseedMode(parts: parts)
        await mode.colony.checkInstallation()
        mode.colony.plan.pool = "wss://pool.example.org"
        mode.colony.plan.service = "qwen3.5-9b"
        mode.colony.plan.modelID = model.id
        mode.colony.start(model: model)
        await eventually { mockTransport.latestConnection != nil }
        let conn = try #require(mockTransport.latestConnection)
        conn.pushIncoming(#"{"t":"challenge","version":1,"pool":"demo-pool","nonce":"n-1","seller":"0x1111111111111111111111111111111111111111"}"#)
        await eventually { conn.sentFrames.contains { $0["t"] as? String == "hello" } }
        conn.pushIncoming(#"{"t":"welcome","workerId":"w-1","accepted":["qwen3.5-9b"],"rejected":[],"workerShareBps":8500,"prices":{"qwen3.5-9b":{"inputUsdPerMillion":0,"outputUsdPerMillion":0}}}"#)
        await eventually { mode.colony.phase == .sharing && mode.colony.poolContractUnverified }
        #expect(mode.colony.session?.share == "85")
        conn.pushIncoming(#"{"t":"welcome","workerId":"w-1","accepted":["qwen3.5-9b"],"rejected":[],"workerShareBps":9000,"prices":{"qwen3.5-9b":{"inputUsdPerMillion":0,"outputUsdPerMillion":0}}}"#)
        await eventually { mode.colony.session?.share == "90" }
        #expect(mode.colony.phase == .sharing)
        #expect(mode.colony.poolContractUnverified)
        #expect(mode.colony.session?.share == "90")
        let confirmed = await mode.colony.stopAndConfirm()
        #expect(confirmed)
        #expect(mode.colony.phase == .stopped)
    }

    @Test func marketRefreshAllowsFiveMinuteClockSkewAndRejectsFarFutureTimestamp() async throws {
        let nowMs = Int(Date.now.timeIntervalSince1970 * 1_000)
        func decodeMarket(updatedAt: Int) throws -> AntseedMarket {
            let json = #"{"status":"live","updatedAt":\#(updatedAt),"totals":{"activePeers":1,"activeOfferings":0,"uniqueServices":0,"sellerCount":1},"sellers":[],"offerings":[]}"#
            return try JSONDecoder().decode(AntseedMarket.self, from: Data(json.utf8))
        }
        let skewedMarket = try decodeMarket(updatedAt: nowMs + 60_000)
        let farFutureMarket = try decodeMarket(updatedAt: nowMs + 600_000)

        let stub = Stub()
        var parts = stub.parts
        parts.fetchMarket = { skewedMarket }
        let mode = AntseedMode(parts: parts)
        await mode.tick()
        await mode.refreshMarket()
        #expect(mode.market?.updatedAt == skewedMarket.updatedAt)
        #expect(mode.marketFailure == nil)

        var badParts = stub.parts
        badParts.fetchMarket = { farFutureMarket }
        let badMode = AntseedMode(parts: badParts)
        await badMode.tick()
        await badMode.refreshMarket()
        #expect(badMode.market == nil)
        #expect(badMode.marketFailure?.words == "Antscan returned an invalid snapshot time")
    }

    @Test func enforceGenerationBumpRejectsStaleMarketFetchAndReusesDownloadedCloakModel() async throws {
        let nowMs = Int(Date.now.timeIntervalSince1970 * 1_000)
        let marketJSON = #"{"status":"live","updatedAt":\#(nowMs),"totals":{"activePeers":1,"activeOfferings":0,"uniqueServices":0,"sellerCount":1},"sellers":[],"offerings":[]}"#
        let market = try JSONDecoder().decode(AntseedMarket.self, from: Data(marketJSON.utf8))

        let stub = Stub()
        var parts = stub.parts
        let startedFetch = Mutex(false)
        parts.fetchMarket = {
            startedFetch.withLock { $0 = true }
            try? await Task.sleep(for: .milliseconds(120))
            return market
        }
        let downloaded = AntseedDownloadedModel(
            id: "mlx-community/Qwen3.5-9B-4bit",
            name: "Qwen3.5 9B (MLX)",
            sizeBytes: 5_000_000_000,
            memoryBytes: 6_500_000_000
        )
        let runningManaged = AntseedLocalModel(
            server: "Cloak mlx-serve",
            baseURL: "http://127.0.0.1:8743",
            model: downloaded.id,
            managedByCloak: true
        )
        let startedOnce = Mutex(false)
        parts.downloadedModels = { [downloaded] }
        parts.localModels = { startedOnce.withLock { $0 } ? [runningManaged] : [] }
        parts.startDownloadedModel = { id in
            #expect(id == downloaded.id)
            startedOnce.withLock { $0 = true }
            return runningManaged
        }

        let mode = AntseedMode(parts: parts)
        let fetchTask = Task { await mode.refreshMarket() }
        await eventually { startedFetch.withLock { $0 } }
        await mode.enforce(allowsCloud: false, allowsServing: false)
        await fetchTask.value
        #expect(mode.market == nil)
        #expect(!mode.loadingMarket)

        await mode.refreshModels()
        #expect(mode.downloadedModels == [downloaded])
        let started = await mode.startDownloadedCloakModel(downloaded.id)
        #expect(started == runningManaged)
        #expect(started?.isManagedByCloak == true)
        #expect(mode.localModels.contains(runningManaged))
        #expect(mode.downloadedModels.isEmpty)
        #expect(
            ColonyMemorySizing.estimatedLeaseBytes(
                service: "qwen3.5-9b", pin: "", modelName: runningManaged.model, managedByCloak: true
            ) == ColonyMemorySizing.managedWorkerOverheadBytes
        )
    }

    @Test func verifierDriftParsingInspectionAndOwnerApprovedRepair() async throws {
        let exact = """
        Pinned peer 0c90fa28fa0c... failed required verification (verifier not prepared: Plugin \
        "@antseed/antseed-verifier" is version-locked to 0.1.13 but version 0.1.14 is installed. \
        Reinstall the pinned version: cd /Users/test/.antseed/plugins && npm install --ignore-scripts @antseed/antseed-verifier@0.1.13).
        """
        let parsed = AntseedVerifierDrift.parseError(exact)
        #expect(parsed?.pinned == "0.1.13")
        #expect(parsed?.installed == "0.1.14")
        #expect(AntseedVerifierDrift.parseError("Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.13;id but version 0.1.14 is installed.") == nil)
        #expect(AntseedAction.repairVerifier(pinned: "0.1.13", installed: "0.1.14").valid)
        #expect(!AntseedAction.repairVerifier(pinned: "0.1.13;rm", installed: nil).valid)

        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-verifier-test-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: root) }
        let cliBin = root.appending(path: "cli/dist/cli/index.js")
        let regJS = root.appending(path: "cli/dist/plugins/registry.js")
        let pluginsDir = root.appending(path: "home/.antseed/plugins", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: cliBin.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: regJS.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("#!/usr/bin/env node\n".utf8).write(to: cliBin)
        try Data("export const TRUSTED_VERIFIER_PLUGINS = [{ name: 'antseed-verifier', package: '@antseed/antseed-verifier', version: '0.1.13' }];".utf8).write(to: regJS)

        let tool = Antseed.Tool(binary: cliBin, version: "0.1.278", path: "/usr/bin:/bin")
        #expect(Antseed.inspectVerifierDrift(tool: tool, pluginsDir: pluginsDir) == .missing(pinned: "0.1.13"))
        #expect(!FileManager.default.fileExists(atPath: pluginsDir.path))

        let pkgDir = pluginsDir.appending(path: "node_modules/@antseed/antseed-verifier", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: pkgDir.appending(path: "dist", directoryHint: .isDirectory), withIntermediateDirectories: true)
        try Data(#"{"version":"0.1.14"}"#.utf8).write(to: pkgDir.appending(path: "package.json"))
        try Data("export default {};".utf8).write(to: pkgDir.appending(path: "dist/index.js"))
        #expect(Antseed.inspectVerifierDrift(tool: tool, pluginsDir: pluginsDir) == .drifted(pinned: "0.1.13", installed: "0.1.14"))

        try Data(#"{"version":"0.1.13"}"#.utf8).write(to: pkgDir.appending(path: "package.json"))
        #expect(Antseed.inspectVerifierDrift(tool: tool, pluginsDir: pluginsDir) == .aligned(pinned: "0.1.13"))

        let symPlugins = root.appending(path: "sym-plugins")
        try FileManager.default.createSymbolicLink(at: symPlugins, withDestinationURL: pluginsDir)
        if case .unsafePath = Antseed.inspectVerifierDrift(tool: tool, pluginsDir: symPlugins) {
        } else {
            Issue.record("Expected symlinked plugins dir to be refused as .unsafePath")
        }

        // End-to-end AntseedMode press(.repairVerifier) succeeds without a wallet, requires OwnerAuth,
        // refreshes verifierDrift, and restarts an owned buyer with --require-verifier.
        let stub = Stub(wallet: nil)
        let repaired = Mutex(false)
        var parts = stub.parts
        parts.inspectVerifier = { _ in
            repaired.withLock { $0 } ? .aligned(pinned: "0.1.13") : .drifted(pinned: "0.1.13", installed: "0.1.14")
        }
        parts.perform = { _, action in
            if case .repairVerifier(let pin, _) = action {
                #expect(pin == "0.1.13")
                repaired.withLock { $0 = true }
                return AntseedActionResult(succeeded: true, output: "Installed @antseed/antseed-verifier@0.1.13")
            }
            return AntseedActionResult(succeeded: true, output: "OK")
        }
        let mode = AntseedMode(parts: parts)
        await mode.recheck()
        #expect(mode.wallet == .missing)
        #expect(mode.verifierDrift == .drifted(pinned: "0.1.13", installed: "0.1.14"))
        mode.startBuyer(requireVerifier: false)
        #expect(mode.owns(.buyer))
        await mode.press(
            .repairVerifier(pinned: "0.1.13", installed: "0.1.14"),
            title: "Repair Antseed verifier (0.1.13)",
            reason: "Authenticate to install pinned @antseed/antseed-verifier@0.1.13."
        )
        #expect(mode.verifierDrift == .aligned(pinned: "0.1.13"))
        #expect(stub.with { $0.reasons.count } == 1)
        #expect(stub.with { $0.starts.last?.arguments } == ["buyer", "start", "--require-verifier"])
        #expect(!mode.repairingVerifier)
    }
}
