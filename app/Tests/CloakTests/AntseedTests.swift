import CloakAntseed
import Foundation
import Testing

@Suite(.timeLimit(.minutes(1)))
struct AntseedTests {
    private static func folder() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "antseed-test-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); return dir
    }
    private static func write(_ body: String, to dir: URL) throws {
        let file = dir.appending(path: "antseed"); try Data("#!/bin/sh\n\(body)\n".utf8).write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
    }
    private static func tool(_ body: String) throws -> (URL, Antseed.Tool) {
        let dir = try folder(); try write(body, to: dir)
        return (dir, Antseed.Tool(binary: dir.appending(path: "antseed"), version: "0.1.278", path: "/usr/bin:/bin"))
    }

    @Test func findTakesTheFirstToolReadsItsVersionOnceAndJudgesItsAge() async throws {
        let empty = try Self.folder(), dir = try Self.folder(), later = try Self.folder(), old = try Self.folder()
        defer { for d in [empty, dir, later, old] { try? FileManager.default.removeItem(at: d) } }
        try Self.write("echo run >> '\(dir.path)/count'; echo 0.1.278", to: dir); try Self.write("echo 9.9.9", to: later); try Self.write("echo 0.1.100", to: old)
        let ready = Antseed.Lookup.ready(.init(binary: dir.appending(path: "antseed"), version: "0.1.278", path: "\(empty.path):\(dir.path):\(later.path):/usr/bin:/bin:/usr/sbin:/sbin"))
        #expect(try await Antseed.find(searchDirectories: [empty, dir, later]) == ready)
        #expect(try await Antseed.find(searchDirectories: [empty, dir, later]) == ready)
        #expect(try String(contentsOf: dir.appending(path: "count"), encoding: .utf8) == "run\n")
        #expect(try await Antseed.find(searchDirectories: [old]) == .outdated(version: "0.1.100"))
        #expect(try await Antseed.find(searchDirectories: [empty]) == .missing)
    }

    @Test(arguments: ["echo 0.1.278; exit 1", "echo no release here", "exec /usr/bin/env node -e 'process.exit(3)'"])
    func findThrowsWhenTheToolCannotAnswer(_ body: String) async throws {
        let (dir, _) = try Self.tool(body); defer { try? FileManager.default.removeItem(at: dir) }
        await #expect(throws: AntseedFailure.self) { try await Antseed.find(searchDirectories: [dir]) }
    }

    @Test func runKeepsOutputAndErrorsApartWithTheExitStatus() async throws {
        let (dir, tool) = try Self.tool("printf '%s|' \"$@\"; echo; echo err >&2; exit 3"); defer { try? FileManager.default.removeItem(at: dir) }
        #expect(try await Antseed.run(tool, ["a b", "--json"]) == Antseed.Output(status: 3, stdout: "a b|--json|\n", stderr: "err\n"))
    }

    @Test func runStopsAToolThatOverstaysItsTimeout() async throws {
        let (dir, tool) = try Self.tool("sleep 30"); defer { try? FileManager.default.removeItem(at: dir) }
        let clock = ContinuousClock(), start = clock.now
        await #expect(throws: AntseedFailure.self) { try await Antseed.run(tool, [], timeout: .seconds(1)) }
        #expect(clock.now - start < .seconds(10))
    }

    @Test func runGivesTheToolAMinimalEnvironmentInsideCloaksOwnFolder() async throws {
        setenv("CLOAK_ANTSEED_SENTINEL", "leak", 1); defer { unsetenv("CLOAK_ANTSEED_SENTINEL") }
        let (dir, tool) = try Self.tool("env; pwd -P"); defer { try? FileManager.default.removeItem(at: dir) }
        let out = try await Antseed.run(tool, []), lines = out.stdout.split(separator: "\n").map(String.init)
        #expect(out.status == 0); #expect(lines.contains("DO_NOT_TRACK=1")); #expect(lines.contains("ANTSEED_TELEMETRY=0")); #expect(lines.contains("NO_UPDATE_NOTIFIER=1"))
        #expect(!out.stdout.contains("CLOAK_ANTSEED_SENTINEL"))
        let cwd = try #require(lines.last)
        #expect(URL(filePath: cwd).resolvingSymlinksInPath().path == FileManager.default.temporaryDirectory.appending(path: "cloak-antseed-run").resolvingSymlinksInPath().path)
    }

    @Test func decodeReadsAnswersAndPassesOnTheToolsReason() async throws {
        struct Answer: Decodable, Equatable, Sendable { let ok: Bool }
        let (dir, tool) = try Self.tool(#"if [ "$1" = good ]; then echo '{"ok":true}'; echo working >&2; else echo '{"ok":false}'; echo 'no wallet' >&2; exit 2; fi"#)
        defer { try? FileManager.default.removeItem(at: dir) }
        let good = try await Antseed.run(tool, ["good"]), bad = try await Antseed.run(tool, ["bad"])
        #expect(try Antseed.decode(good, as: Answer.self) == Answer(ok: true))
        let failure = #expect(throws: AntseedFailure.self) { try Antseed.decode(bad, as: Answer.self) }
        #expect(failure?.detail == "no wallet")
        #expect(try Antseed.decode(bad, as: Answer.self, anyStatus: true) == Answer(ok: false))
    }

    @Test func marketDecodesTheLiveListingAndSearchesIt() throws {
        let market = try JSONDecoder().decode(AntseedMarket.self, from: Data(Self.fixture.utf8))
        #expect(market.status == "live"); #expect(market.updatedAt == 1_797_012_471_553)
        #expect(market.totals.activePeers == 94); #expect(market.totals.activeOfferings == 2742); #expect(market.totals.uniqueServices == 1072); #expect(market.totals.sellerCount == 94)
        #expect(market.sellers.count == 4); #expect(market.offerings.count == 4)
        let byService = Dictionary(uniqueKeysWithValues: market.offerings.map { ($0.service, $0) })
        let colony = try #require(byService["qwen3.5-9b"]), router = try #require(byService["levanto-router"])
        let video = try #require(byService["seedance-2.5"]), s1 = try #require(byService["s1-llm-auto-router"])
        #expect(colony.isFree); #expect(router.isFree); #expect(!video.isFree); #expect(!s1.isFree)
        #expect(colony.route == "f04b5ef3da8b3ea1c2ac635c690bf965b12173f6@qwen3.5-9b")
        #expect(colony.sellerOnChainReputationScore == nil); #expect(colony.cachedInputUsdPerMillion == 0); #expect(s1.cachedInputUsdPerMillion == nil); #expect(s1.inputUsdPerMillion == 0.001)
        #expect(market.sellers.first { $0.name == "Mac colony" }?.onChainReputationScore == nil)
        #expect(market.sellers.first { $0.name == "Decision Models" }?.offeringCount == 9)
        #expect(market.offerings(matching: "", freeOnly: false, limit: 10).map(\.service) == ["levanto-router", "qwen3.5-9b", "s1-llm-auto-router", "seedance-2.5"])
        #expect(market.offerings(matching: " ", freeOnly: true, limit: 10).map(\.service) == ["levanto-router", "qwen3.5-9b"])
        #expect(market.offerings(matching: "ROUTER", freeOnly: false, limit: 10).map(\.service) == ["levanto-router", "s1-llm-auto-router"])
        #expect(market.offerings(matching: "banter", freeOnly: false, limit: 10).map(\.service) == ["seedance-2.5"])
        #expect(market.offerings(matching: "Qwen3.5 9", freeOnly: false, limit: 10).map(\.service) == ["qwen3.5-9b"])
        #expect(market.offerings(matching: "", freeOnly: false, limit: 2).map(\.service) == ["levanto-router", "qwen3.5-9b"])
    }

    @Test(arguments: [
        (AntseedAction.authorizeSelf, ["buyer", "set-authorized-wallet", "--self"], true),
        (.buyerWithdraw(usdc: "0.5"), ["buyer", "withdraw", "0.5"], true),
        (.sellerRegister, ["seller", "register"], true),
        (.stake(ants: "500", agent: 47218, epochs: 52), ["ants", "stake", "500", "--agent", "47218", "--epochs", "52"], true),
        (.claimRewards, ["ants", "rewards", "claim"], true),
        (.extend(position: 7, epochs: 4), ["ants", "extend", "7", "--epochs", "4"], true),
        (.maxLock(position: 7, on: true), ["ants", "max-lock", "7"], true),
        (.maxLock(position: 7, on: false), ["ants", "max-lock", "7", "--off"], true),
        (.withdrawPreview(positions: [3, 9]), ["ants", "withdraw", "3", "9", "--preview"], false),
        (.withdraw(positions: [3, 9], acceptBurn: false), ["ants", "withdraw", "3", "9", "--yes"], true),
        (.withdraw(positions: [3], acceptBurn: true), ["ants", "withdraw", "3", "--yes", "--accept-slashing"], true),
    ])
    func actionsSpellTheirExactCommandLines(_ action: AntseedAction, _ arguments: [String], _ movesValue: Bool) {
        #expect(action.arguments == arguments); #expect(action.movesValue == movesValue)
    }

    @Test(arguments: [
        ("5", 6, "5"), ("0.5", 6, "0.5"), ("5.000000", 6, "5.000000"), (" 12 ", 6, "12"), ("1.000000000000000001", 18, "1.000000000000000001"),
        ("", 6, nil), ("0", 6, nil), ("0.0", 6, nil), ("-1", 6, nil), ("+1", 6, nil), ("1e5", 6, nil), ("5,5", 6, nil), (".5", 6, nil), ("5.", 6, nil),
        ("1.0000001", 6, nil), (String(repeating: "9", count: 40), 18, nil), ("1.2.3", 6, nil), ("５", 6, nil), ("0x10", 6, nil), ("1.5", 0, nil),
    ] as [(String, Int, String?)])
    func amountAcceptsOnlyPlainPositiveDecimals(_ text: String, _ decimals: Int, _ expected: String?) {
        #expect(AntseedAction.amount(text, decimals: decimals) == expected)
    }

    @Test(arguments: [
        (AntseedAction.authorizeSelf, true), (.sellerRegister, true), (.claimRewards, true), (.buyerWithdraw(usdc: "5.25"), true), (.buyerWithdraw(usdc: "0"), false),
        (.buyerWithdraw(usdc: "1.0000001"), false), (.stake(ants: "1.000000000000000001", agent: 3, epochs: 104), true), (.stake(ants: "5", agent: 0, epochs: 4), false),
        (.stake(ants: "5", agent: 3, epochs: 105), false), (.stake(ants: "5", agent: 3, epochs: 0), false), (.stake(ants: "five", agent: 3, epochs: 4), false),
        (.extend(position: 1, epochs: 104), true), (.extend(position: 0, epochs: 4), false), (.extend(position: 1, epochs: 105), false), (.maxLock(position: 2, on: false), true),
        (.maxLock(position: -1, on: true), false), (.withdrawPreview(positions: []), false), (.withdrawPreview(positions: [4]), true),
        (.withdraw(positions: [2, 0], acceptBurn: false), false), (.withdraw(positions: [2, 5], acceptBurn: true), true),
    ])
    func actionsKnowWhetherTheirDetailsAreValid(_ action: AntseedAction, _ valid: Bool) { #expect(action.valid == valid) }

    @Test(arguments: [
        ("1234500000000000000", 18, 4, "1.2345"), ("1234599999999999999", 18, 4, "1.2345"), ("1999999999999999999", 18, 4, "1.9999"), ("0", 18, 4, "0"),
        ("1", 18, 4, "0"), ("100000000000000", 18, 4, "0.0001"), ("5000000", 6, 4, "5"), ("5250000", 6, 4, "5.25"), ("000123", 2, 4, "1.23"), ("42", 0, 4, "42"),
        ("123456789000000000000000", 18, 2, "123456.78"), ("2100000000000000", 18, 6, "0.0021"),
    ])
    func unitsShowBaseUnitsWithoutRoundingUp(_ base: String, _ decimals: Int, _ places: Int, _ shown: String) {
        #expect(Antseed.units(base, decimals: decimals, places: places) == shown)
    }

    // Hand-written from the source's types at 0.1.278, not captured output.
    @Test func readShapesDecodeTheFieldsCloakShows() throws {
        func decode<T: Decodable>(_ json: String, as _: T.Type) throws -> T { try JSONDecoder().decode(T.self, from: Data(json.utf8)) }
        let balance = try decode(#"{"address":"0x1111111111111111111111111111111111111111","walletUSDC":"12.5","depositsAvailable":"5.0","depositsReserved":"0.25"}"#, as: AntseedBalance.self)
        #expect(balance.walletUSDC == "12.5"); #expect(balance.depositsAvailable == "5.0"); #expect(balance.depositsReserved == "0.25")
        let seller = try decode(#"{"state":"seeding","peerCount":3,"earningsToday":"0.42","tokensToday":12800,"activeChannels":1,"walletAddress":null,"notices":["Gas is low"],"onChain":{"agentId":47218,"registryBound":true,"eligible":false,"activePoolStake":"0","minPoolStake":null},"onChainError":null,"health":{"available":true,"running":true,"peerId":"f04b","gas":{"depleted":false,"balanceEth":0.0021},"models":[{"service":"qwen3.5-9b","status":"failing","reason":"Upstream refused"}]}}"#, as: AntseedSellerStatus.self)
        #expect(seller.state == "seeding"); #expect(seller.earningsToday == "0.42"); #expect(seller.notices == ["Gas is low"]); #expect(seller.onChain?.agentId == 47218)
        #expect(seller.onChain?.minPoolStake == nil); #expect(seller.health?.running == true); #expect(seller.health?.gas?.balanceEth == 0.0021); #expect(seller.health?.models?.first?.reason == "Upstream refused")
        let idle = try decode(#"{"state":"idle","peerCount":0,"earningsToday":"0","tokensToday":0,"activeChannels":0,"walletAddress":null,"notices":[],"onChain":null,"onChainError":"RPC down","health":{"available":false}}"#, as: AntseedSellerStatus.self)
        #expect(idle.onChain == nil); #expect(idle.onChainError == "RPC down"); #expect(idle.health?.running == nil)
        let config = try decode(#"{"maxConcurrentBuyers":1,"publicAddress":"203.0.113.7:6882","providers":{"local-llm":{"plugin":"local-llm","baseUrl":"http://localhost:11434","services":{"qwen3.5-9b":{"upstreamModel":"qwen3.5:9b","pricing":{"inputUsdPerMillion":0.1,"outputUsdPerMillion":0.4}}}}}}"#, as: AntseedSellerConfig.self)
        #expect(config.maxConcurrentBuyers == 1); #expect(config.providers?["local-llm"]?.services?["qwen3.5-9b"]?.pricing?.outputUsdPerMillion == 0.4)
        #expect(try decode(#"{"maxConcurrentBuyers":4,"providers":{}}"#, as: AntseedSellerConfig.self).publicAddress == nil)
        let reach = try decode(#"{"configuredAddress":null,"classification":"private","publiclyRoutable":false,"localTcpProbe":{"reachable":true},"healthy":false}"#, as: AntseedReach.self)
        #expect(reach.classification == "private"); #expect(reach.localTcpProbe?.reachable == true); #expect(reach.healthy == false)
        let ants = try decode(#"{"phase":"active","epoch":{"current":12,"epochDuration":604800,"secondsToBoundary":3600},"wallet":{"address":"0x3333333333333333333333333333333333333333","ants":"1234500000000000000","eth":"2100000000000000","canTransfer":false,"totalActiveStake":"0","positionCount":1,"agentId":47218,"sellerBound":true},"notices":[],"rewards":{"total":null}}"#, as: AntseedAntsStatus.self)
        #expect(ants.epoch?.secondsToBoundary == 3600); #expect(ants.wallet?.ants == "1234500000000000000"); #expect(ants.wallet?.sellerBound == true); #expect(ants.rewards?.total == nil)
        let positions = try decode(#"{"currentEpoch":12,"config":{"minStakeEpochs":1,"maxStakeEpochs":104},"positions":[{"id":3,"agentId":47218,"amount":"500000000000000000000","stakeEndEpoch":64,"epochsRemaining":52,"state":"active","changePending":false,"maxLocked":true,"projectedSlashBps":2500,"pendingReward":null}],"totals":{"activeStake":"500000000000000000000","pendingRewards":null}}"#, as: AntseedPositions.self)
        #expect(positions.config?.maxStakeEpochs == 104); #expect(positions.positions?.map(\.id) == [3]); #expect(positions.positions?.first?.projectedSlashBps == 2500); #expect(positions.totals?.pendingRewards == nil)
        let pools = try decode(#"{"currentEpoch":12,"sourceError":null,"pools":[{"agentId":47218,"seller":null,"profile":{"name":"Mac colony"},"stakeable":true,"activeStake":"0","powerShareBps":120,"lastEpochRewardPer1kPower":null,"projectedRewardPer1kPower":"31000000000000000","yourStake":"0"},{"agentId":9,"seller":"0x4444444444444444444444444444444444444444","profile":null,"stakeable":false,"activeStake":"7","powerShareBps":0,"lastEpochRewardPer1kPower":"1","projectedRewardPer1kPower":null,"yourStake":"7"}]}"#, as: AntseedPools.self)
        #expect(pools.pools?.map(\.id) == [47218, 9]); #expect(pools.pools?.first?.profile?.name == "Mac colony"); #expect(pools.pools?.last?.profile == nil)
        let status = try decode(#"{"ok":true,"peerCount":5,"discovering":false,"uptimeMs":91000}"#, as: AntseedBuyerStatus.self)
        #expect(status.ok == true); #expect(status.peerCount == 5)
        let models = try decode(#"[{"id":"qwen3.5-9b","name":"Qwen3.5 9B","type":"chat","reference_price":{"input_usd_per_million":0.1,"output_usd_per_million":0.4},"peers":[{"peerId":"a","x":[1]},"b"]},{"id":"bare"}]"#, as: [AntseedModel].self)
        #expect(models.map(\.id) == ["qwen3.5-9b", "bare"]); #expect(models.first?.price?.output == 0.4); #expect(models.first?.peers == 2); #expect(models.last?.peers == nil)
        let deposit = try decode(#"{"watcher":true,"reason":null,"status":{"usdcBalance":"5000000","lastEvent":{"phase":"credited","amountBaseUnits":"5000000"}}}"#, as: AntseedDeposits.self)
        #expect(deposit.status?.lastEvent?.phase == "credited"); #expect(deposit.status?.usdcBalance == "5000000")
        let off = try decode(#"{"watcher":false,"reason":"No RPC","status":null}"#, as: AntseedDeposits.self)
        #expect(off.watcher == false); #expect(off.status == nil)
    }

    @Test func performReportsSuccessCleanLinesAndEachTransactionOnce() async throws {
        let hash = "0x" + String(repeating: "ab12", count: 16), link = "https://basescan.org/tx/\(hash)"
        let (dir, tool) = try Self.tool("printf '\\033[32mWithdrew\\033[0m %s\\n' \"$*\"; echo; echo '  \(link)'; echo 'Transaction: \(hash)' >&2")
        defer { try? FileManager.default.removeItem(at: dir) }
        let result = await Antseed.perform(tool, .buyerWithdraw(usdc: "5"))
        #expect(result.succeeded); #expect(result.lines == ["Withdrew buyer withdraw 5", "  \(link)", "Transaction: \(hash)"]); #expect(result.transactions == [URL(string: link)!])
    }

    @Test func performKeepsWhatTheToolPrintedBeforeItTimedOut() async throws {
        let link = "https://basescan.org/tx/0x" + String(repeating: "cd34", count: 16)
        let (dir, tool) = try Self.tool("echo 'Submitted \(link)'; sleep 30"); defer { try? FileManager.default.removeItem(at: dir) }
        let clock = ContinuousClock(), start = clock.now
        let result = await Antseed.perform(tool, .claimRewards, timeout: .milliseconds(500))
        #expect(clock.now - start < .seconds(10)); #expect(!result.succeeded)
        #expect(result.lines == ["Submitted \(link)", "Timed out"]); #expect(result.transactions == [URL(string: link)!])
    }

    @Test func performRunsNothingForInvalidDetails() async throws {
        let (dir, tool) = try Self.tool("touch \"$(dirname \"$0\")/ran\""); defer { try? FileManager.default.removeItem(at: dir) }
        let result = await Antseed.perform(tool, .stake(ants: "0", agent: 3, epochs: 4))
        #expect(!result.succeeded); #expect(!FileManager.default.fileExists(atPath: dir.appending(path: "ran").path))
        #expect(await Antseed.perform(tool, .claimRewards).succeeded); #expect(FileManager.default.fileExists(atPath: dir.appending(path: "ran").path))
    }

    @Test func performReportsFailureWithTheToolsReason() async throws {
        let (dir, tool) = try Self.tool("echo 'Not enough USDC in deposits' >&2; exit 1"); defer { try? FileManager.default.removeItem(at: dir) }
        let refused = await Antseed.perform(tool, .buyerWithdraw(usdc: "5"))
        #expect(!refused.succeeded); #expect(refused.lines.contains("Not enough USDC in deposits")); #expect(refused.transactions.isEmpty)
        let missing = await Antseed.perform(Antseed.Tool(binary: dir.appending(path: "absent"), version: "0.1.278", path: "/usr/bin:/bin"), .claimRewards)
        #expect(!missing.succeeded); #expect(!missing.lines.isEmpty)
    }

    @Test func startStreamsLinesAndStopEndsTheWholeGroup() async throws {
        let (dir, tool) = try Self.tool("trap 'exit 0' TERM; printf '\\033[1mready\\033[0m\\n'; while :; do sleep 1; done"); defer { try? FileManager.default.removeItem(at: dir) }
        let (lines, heard) = AsyncStream.makeStream(of: String.self), (exits, ended) = AsyncStream.makeStream(of: Int32.self)
        let process = try Antseed.start(tool, [], onLine: { heard.yield($0) }, onExit: { ended.yield($0) })
        var iterator = lines.makeAsyncIterator(); let first = await iterator.next()
        #expect(first == "ready"); #expect(Antseed.isAlive(process))
        let clock = ContinuousClock(), start = clock.now
        await Antseed.stop(process, grace: .seconds(5))
        #expect(clock.now - start < .seconds(5)); #expect(!Antseed.isAlive(process))
        var statuses = exits.makeAsyncIterator(); let status = await statuses.next()
        #expect(status == 0); #expect(kill(process.pid, 0) == -1 && errno == ESRCH)
    }

    @Test func stopSignalsOnlyTheExactProcessAndForcesOneThatIgnoresIt() async throws {
        func spawn(_ script: String) throws -> Process {
            let p = Process(); p.executableURL = URL(filePath: "/bin/sh"); p.arguments = ["-c", script]; try p.run(); return p
        }
        let calm = try spawn("exec sleep 30"), stubborn = try spawn("trap '' TERM; while :; do sleep 1; done")
        defer { for p in [calm, stubborn] where p.isRunning { kill(-p.processIdentifier, SIGKILL) } }
        let me = try #require(Antseed.identity(of: calm.processIdentifier)), impostor = AntseedProcess(pid: me.pid, started: me.started + 1)
        #expect(Antseed.isAlive(me)); #expect(!Antseed.isAlive(impostor)); #expect(Antseed.identity(of: 0) == nil)
        await Antseed.stop(impostor, grace: .seconds(1))
        #expect(calm.isRunning)
        await Antseed.stop(me, grace: .seconds(5))
        #expect(!Antseed.isAlive(me))
        while calm.isRunning { try await Task.sleep(for: .milliseconds(20)) }
        #expect(calm.terminationReason == .uncaughtSignal); #expect(calm.terminationStatus == SIGTERM)
        let held = try #require(Antseed.identity(of: stubborn.processIdentifier)), clock = ContinuousClock(), start = clock.now
        await Antseed.stop(held, grace: .milliseconds(500))
        while stubborn.isRunning { try await Task.sleep(for: .milliseconds(20)) }
        #expect(clock.now - start >= .milliseconds(500)); #expect(stubborn.terminationStatus == SIGKILL)
    }

    private static let fixture = #"{"status":"live","source":"local-dht","updatedAt":1797012471553,"totals":{"activePeers":94,"activeProviders":31,"activeOfferings":2742,"uniqueServices":1072,"sellerCount":94,"totalRequests":"0","totalInputTokens":"0","totalOutputTokens":"0","settlementCount":0,"lastUpdatedAt":null},"sellers":[{"address":"0x412282c48584073c5aee6a79945f105a7777e194","peerId":"412282c48584073c5aee6a79945f105a7777e194","name":"\ud83d\udcac Banter","reputationScore":null,"onChainReputationScore":84.1,"providers":["openai","venice-video"],"services":["gpt-6.1-sol","glm-5.2","claude-sonnet-5"],"offeringCount":39,"minInputUsdPerMillion":0,"minOutputUsdPerMillion":0,"maxConcurrency":500,"currentLoad":108,"onChainAgentId":null,"onChainRequests":"0","onChainInputTokens":"0","onChainOutputTokens":"0","onChainSettlements":0,"onChainUniqueBuyers":0,"onChainUniqueChannels":0,"onChainChannelCount":10005,"onChainGhostCount":1,"region":"unknown","lastSeenAtMs":1797012409321,"freeTier":null,"modelFreeTiers":{"deepseek-v4.1-flash-free-for-stakers":{"maxRequestsPerAddress":1000,"maxRequestsPerIp":null,"windowMs":86400000,"stakersOnly":true,"stakeTiers":[{"minPower":26000,"antsLockedForYear":500,"multiplier":1,"maxRequests":1000}]},"glm-5.3-flash-free-for-stakers":{"maxRequestsPerAddress":1000,"maxRequestsPerIp":null,"windowMs":86400000,"stakersOnly":true,"stakeTiers":[{"minPower":26000,"antsLockedForYear":500,"multiplier":1,"maxRequests":1000}]}},"trust":{"score":84.13373245008918,"history":{"score":0,"channelCount":10005,"totalVolumeUsdcMicros":12797830972},"usage":{"score":20.02167790288319,"shareBps":498,"epoch":34},"power":{"score":49.94977678698884,"shareBps":687,"epoch":35},"identity":{"score":0.1479492834218789,"kind":"domain","claim":"antseedmarkets.com"},"freeModels":{"score":5,"service":"deepseek-v4.1-flash-free-for-stakers"},"washFlagged":false,"verification":{"multiplierBps":11200,"sameCount":6,"diffCount":0,"change":9.01432847679527,"penalty":0},"agentId":47218,"poolStakeAnts":298625.50781574496,"usageLastEpochUsdcMicros":3391741095,"fetchedAt":1797012659947}},{"address":"0x65f21ca284de7be09696e5758e13ae558b9c988c","peerId":"65f21ca284de7be09696e5758e13ae558b9c988c","name":"Decision Models","reputationScore":null,"onChainReputationScore":35.7,"providers":["typesafe","irp-router"],"services":["s1-fast","s1-pro","reax-1"],"offeringCount":9,"minInputUsdPerMillion":0,"minOutputUsdPerMillion":0,"maxConcurrency":60,"currentLoad":0,"onChainAgentId":null,"onChainRequests":"0","onChainInputTokens":"0","onChainOutputTokens":"0","onChainSettlements":0,"onChainUniqueBuyers":0,"onChainUniqueChannels":0,"onChainChannelCount":130,"onChainGhostCount":0,"region":"unknown","lastSeenAtMs":1797012414246,"freeTier":null,"modelFreeTiers":{},"trust":{"score":35.689965951971956,"history":{"score":0,"channelCount":130,"totalVolumeUsdcMicros":225600},"usage":{"score":0,"shareBps":0,"epoch":34},"power":{"score":30.54839585897195,"shareBps":97,"epoch":35},"identity":{"score":0.14157009300001086,"kind":"domain","claim":"system1models.ai"},"freeModels":{"score":5,"service":"decision-models-router"},"washFlagged":false,"verification":null,"agentId":98108,"poolStakeAnts":70000,"usageLastEpochUsdcMicros":4600,"fetchedAt":1797012659947}},{"address":"0x4c63288576d1befdbdd5f4734b4c9d4c3d8791be","peerId":"4c63288576d1befdbdd5f4734b4c9d4c3d8791be","name":"Sage by Levanto Labs","reputationScore":null,"onChainReputationScore":35.5,"providers":["sage-router"],"services":["levanto-router"],"offeringCount":1,"minInputUsdPerMillion":0,"minOutputUsdPerMillion":0,"maxConcurrency":50,"currentLoad":0,"onChainAgentId":null,"onChainRequests":"0","onChainInputTokens":"0","onChainOutputTokens":"0","onChainSettlements":0,"onChainUniqueBuyers":0,"onChainUniqueChannels":0,"onChainChannelCount":30,"onChainGhostCount":0,"region":"unknown","lastSeenAtMs":1797012409047,"freeTier":null,"modelFreeTiers":{},"trust":{"score":35.54839585897195,"history":{"score":0,"channelCount":30,"totalVolumeUsdcMicros":34240000},"usage":{"score":0,"shareBps":0,"epoch":34},"power":{"score":30.54839585897195,"shareBps":97,"epoch":35},"identity":null,"freeModels":{"score":5,"service":"levanto-router"},"washFlagged":false,"verification":null,"agentId":73233,"poolStakeAnts":70001,"usageLastEpochUsdcMicros":0,"fetchedAt":1797012659947}},{"address":"0xf04b5ef3da8b3ea1c2ac635c690bf965b12173f6","peerId":"f04b5ef3da8b3ea1c2ac635c690bf965b12173f6","name":"Mac colony","reputationScore":null,"onChainReputationScore":null,"providers":["colony-pool"],"services":["qwen3.5-9b"],"offeringCount":1,"minInputUsdPerMillion":0,"minOutputUsdPerMillion":0,"maxConcurrency":50,"currentLoad":0,"onChainAgentId":null,"onChainRequests":"0","onChainInputTokens":"0","onChainOutputTokens":"0","onChainSettlements":0,"onChainUniqueBuyers":0,"onChainUniqueChannels":0,"onChainChannelCount":0,"onChainGhostCount":0,"region":"unknown","lastSeenAtMs":1797012414028,"freeTier":null,"modelFreeTiers":{},"trust":null}],"offerings":[{"id":"0x4c63288576d1befdbdd5f4734b4c9d4c3d8791be:sage-router:levanto-router","sellerAddress":"0x4c63288576d1befdbdd5f4734b4c9d4c3d8791be","peerId":"4c63288576d1befdbdd5f4734b4c9d4c3d8791be","sellerName":"Sage by Levanto Labs","sellerReputationScore":null,"sellerOnChainReputationScore":35.5,"sellerOnChainChannelCount":30,"provider":"sage-router","service":"levanto-router","categories":[],"protocols":["irp-suggest"],"inputUsdPerMillion":0,"cachedInputUsdPerMillion":null,"outputUsdPerMillion":0,"unitPrices":{"completed_requests":{"minUsd":0,"maxUsd":0}},"hasPricedUnits":false,"maxConcurrency":50,"currentLoad":0,"region":"unknown","lastSeenAtMs":1797012409047,"serviceDisplayName":"Levanto Router"},{"id":"0x65f21ca284de7be09696e5758e13ae558b9c988c:typesafe:s1-llm-auto-router","sellerAddress":"0x65f21ca284de7be09696e5758e13ae558b9c988c","peerId":"65f21ca284de7be09696e5758e13ae558b9c988c","sellerName":"Decision Models","sellerReputationScore":null,"sellerOnChainReputationScore":35.7,"sellerOnChainChannelCount":130,"provider":"typesafe","service":"s1-llm-auto-router","categories":["decision","router","classification","fast"],"protocols":["typesafe-systemone"],"inputUsdPerMillion":0.001,"cachedInputUsdPerMillion":null,"outputUsdPerMillion":0,"unitPrices":{},"hasPricedUnits":false,"maxConcurrency":20,"currentLoad":0,"region":"unknown","lastSeenAtMs":1797012414246,"serviceDisplayName":"S1 LLM Auto Router"},{"id":"0x412282c48584073c5aee6a79945f105a7777e194:venice-video:seedance-2.5","sellerAddress":"0x412282c48584073c5aee6a79945f105a7777e194","peerId":"412282c48584073c5aee6a79945f105a7777e194","sellerName":"\ud83d\udcac Banter","sellerReputationScore":null,"sellerOnChainReputationScore":84.1,"sellerOnChainChannelCount":10005,"provider":"venice-video","service":"seedance-2.5","categories":["video"],"protocols":["venice-video"],"inputUsdPerMillion":0,"cachedInputUsdPerMillion":null,"outputUsdPerMillion":0,"unitPrices":{"video_seconds":{"minUsd":0.1113,"maxUsd":0.495}},"hasPricedUnits":true,"maxConcurrency":50,"currentLoad":0,"region":"unknown","lastSeenAtMs":1797012409321,"serviceDisplayName":"Seedance 2.5"},{"id":"0xf04b5ef3da8b3ea1c2ac635c690bf965b12173f6:colony-pool:qwen3.5-9b","sellerAddress":"0xf04b5ef3da8b3ea1c2ac635c690bf965b12173f6","peerId":"f04b5ef3da8b3ea1c2ac635c690bf965b12173f6","sellerName":"Mac colony","sellerReputationScore":null,"sellerOnChainReputationScore":null,"sellerOnChainChannelCount":0,"provider":"colony-pool","service":"qwen3.5-9b","categories":["chat","free","colony-test-pool"],"protocols":["openai-chat-completions"],"inputUsdPerMillion":0,"cachedInputUsdPerMillion":0,"outputUsdPerMillion":0,"unitPrices":{},"hasPricedUnits":false,"maxConcurrency":50,"currentLoad":0,"region":"unknown","lastSeenAtMs":1797012414028,"serviceDisplayName":"Qwen3.5 9b"}]}"#
}
