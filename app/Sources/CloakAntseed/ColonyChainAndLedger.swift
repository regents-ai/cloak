import CloakControl
import Foundation

/// Known Antseed Colony contract deployments & runtime bytecode hashes (matching Antseed `GeneratedContractAddresses`).
public enum ColonyContractConfig {
    public static let baseMainnetChannels = "0xBA66d3b4fbCf472F6F11D6F9F96aaCE96516F09d"
    public static let baseSepoliaChannels = "0x3b0b94AC27C042CAC17103A897Fb5cEb7D8b4cf7"

    public static let trustedChannelsByChainId: [UInt64: String] = [
        8453: baseMainnetChannels,
        84532: baseSepoliaChannels,
    ]

    public static let poolCodeHashesByChainId: [UInt64: String] = [
        8453: "0x2cd3fe0a54bfd531efc875476944b1751e21be522703ee9dc7bd243e289c8c3d",
        84532: "0x1a89a1f1729fb7a39b3bc8ca5d6d276d53371f0ad6dda646b6f4d776d2d3efc0",
        31337: "0x72fe6c86ca216139d60dd357ea8bafd72d814713aae660b77eb0f9ddfb6a97af",
    ]

    public static func defaultRPCURLs(for chain: ColonyPlan.Chain) -> [URL] {
        switch chain {
        case .base:
            return [
                "https://base.gateway.tenderly.co",
                "https://base.drpc.org",
                "https://base-public.nodies.app",
                "https://mainnet.base.org",
            ].compactMap(URL.init(string:))
        case .test:
            return ["https://sepolia.base.org"].compactMap(URL.init(string:))
        }
    }

    public static func trustedChannels(chainId: UInt64, override: String?) -> String? {
        if let override, !override.isEmpty { return override }
        return trustedChannelsByChainId[chainId]
    }
}

/// Token prices declared by a pool's `welcome` frame (USD per 1M tokens).
public struct ColonyServicePrice: Equatable, Sendable {
    public let input, output: Double
    public let cachedInput: Double?

    public var isChargeable: Bool { input > 0 || output > 0 || (cachedInput ?? 0) > 0 }

    public init(input: Double, output: Double, cachedInput: Double? = nil) {
        self.input = input
        self.output = output
        self.cachedInput = cachedInput
    }

    public init?(_ value: Any?) {
        guard let f = value as? [String: Any],
              let i = (f["inputUsdPerMillion"] as? NSNumber)?.doubleValue,
              let o = (f["outputUsdPerMillion"] as? NSNumber)?.doubleValue,
              i.isFinite, o.isFinite, i >= 0, o >= 0 else { return nil }
        let c = (f["cachedInputUsdPerMillion"] as? NSNumber)?.doubleValue
        if let c, !c.isFinite || c < 0 { return nil }
        self.init(input: i, output: o, cachedInput: c)
    }

    /// USDC base units (`1e-6` USD) matching Antseed `computeCostUsdc`.
    public func costUnits(promptTokens: Int, cachedTokens: Int, completionTokens: Int) -> UInt64 {
        let fresh = Double(max(0, promptTokens - cachedTokens))
        let usd = (fresh * input + Double(cachedTokens) * (cachedInput ?? input) + Double(completionTokens) * output) / 1_000_000
        let units = (usd * 1_000_000).rounded(.toNearestOrAwayFromZero)
        return units > 0 ? (units >= Double(UInt64.max) ? .max : UInt64(units)) : 0
    }
}

/// Minimal EVM JSON-RPC client for AntseedChannels & AntseedColonyPool verification.
public struct ColonyChainClient: Sendable {
    public typealias RPCTransport = @Sendable (URL, Data, TimeInterval) async throws -> Data

    public struct ChannelState: Equatable, Sendable {
        public let belongs: Bool?
        public let deposit: UInt64
        public let closed: Bool
        public let ended: Bool
    }

    public struct PoolCredit: Equatable, Sendable {
        public let settled, credited, held: UInt64
        public let channels: String?
    }

    public enum RPCError: Error, LocalizedError, Equatable {
        case failed(String)
        case noContract

        public var errorDescription: String? {
            switch self {
            case .failed(let msg): msg
            case .noContract: "This pool has no contract on-chain."
            }
        }
    }

    private static let activeStatus: UInt8 = 1
    public let rpcURLs: [URL]
    public let timeout: TimeInterval
    private let crypto: any ColonyCryptoClient
    private let post: RPCTransport

    public init(
        rpcURLs: [URL],
        timeout: TimeInterval = 5,
        crypto: any ColonyCryptoClient = LiveColonyCryptoClient(),
        post: RPCTransport? = nil
    ) {
        self.rpcURLs = rpcURLs
        self.timeout = timeout
        self.crypto = crypto
        self.post = post ?? Self.livePost
    }

    private static let rpcSession = URLSession.cloakEphemeralNoRedirect(
        requestTimeout: 5,
        resourceTimeout: 10
    ) { cfg in
        cfg.urlCredentialStorage = nil
        cfg.httpCookieAcceptPolicy = .never
    }

    private static let maxRPCResponseBytes = 2 * 1024 * 1024

    private static let livePost: RPCTransport = { url, body, timeout in
        try await Task.detached(priority: .userInitiated) {
            try ColonyPlan.validateResolvedHostForConnection(url: url)
        }.value
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.timeoutInterval = timeout
        req.setValue("application/json", forHTTPHeaderField: "content-type")
        req.httpBody = body
        let (data, http) = try await rpcSession.cloakBoundedData(for: req, maxBytes: maxRPCResponseBytes)
        if !(200..<300).contains(http.statusCode) {
            throw RPCError.failed("RPC answered HTTP \(http.statusCode)")
        }
        return data
    }

    private func selector(_ sig: String) throws -> Data {
        let hex = try crypto.keccak256Hex(Data(sig.utf8))
        guard let bytes = Data(colonyHexString: hex), bytes.count >= 4 else { throw RPCError.failed("Selector hash failed") }
        return bytes.prefix(4)
    }

    private func addressWord(_ addr: String) throws -> Data {
        guard let raw = Data(colonyHexString: addr), raw.count == 20 else { throw RPCError.failed("Invalid EVM address") }
        return Data(repeating: 0, count: 12) + raw
    }

    private func call<T>(_ method: String, _ params: [Any], decode: (Any) throws -> T) async throws -> T {
        let body = try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 1, "method": method, "params": params])
        var lastErr: Error = RPCError.failed("No RPC endpoint configured")
        for url in rpcURLs {
            try Task.checkCancellation()
            do {
                let data = try await post(url, body, timeout)
                guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                    throw RPCError.failed("Malformed RPC answer")
                }
                if let err = obj["error"] as? [String: Any] {
                    throw RPCError.failed(err["message"] as? String ?? "RPC error")
                }
                guard let result = obj["result"] else { throw RPCError.failed("Missing RPC result") }
                return try decode(result)
            } catch {
                lastErr = error
            }
        }
        throw lastErr
    }

    private static func decodeHex(_ result: Any) throws -> Data {
        guard let hex = result as? String, hex.hasPrefix("0x"), let data = Data(colonyHexString: hex) else {
            throw RPCError.failed("Malformed hex RPC answer")
        }
        return data
    }

    private static func decodeQuantity(_ result: Any) throws -> UInt64 {
        guard let hex = result as? String, hex.hasPrefix("0x"), let val = UInt64(hex.dropFirst(2), radix: 16) else {
            throw RPCError.failed("Malformed quantity RPC answer")
        }
        return val
    }

    private static func abiUInt64(_ slice: Data) -> UInt64 {
        let sig = slice.drop { $0 == 0 }
        guard sig.count <= 8 else { return .max }
        return sig.reduce(0) { ($0 << 8) | UInt64($1) }
    }

    public func chainId() async throws -> UInt64 {
        try await call("eth_chainId", [], decode: Self.decodeQuantity)
    }

    public func code(at address: String) async throws -> Data {
        try await call("eth_getCode", [address, "latest"], decode: Self.decodeHex)
    }

    public func poolCodeVerdict(pool: String) async -> ColonyPoolCodeVerdict {
        do {
            async let runtimeCode = code(at: pool)
            async let cid = chainId()
            let (bytes, id) = try await (runtimeCode, cid)
            if bytes.isEmpty { return .noContract }
            let hash = try crypto.keccak256Hex(bytes).lowercased()
            let expected = ColonyContractConfig.poolCodeHashesByChainId[id]?.lowercased()
            return hash == expected ? .verified : .unverified(hash)
        } catch {
            return .unreadable
        }
    }

    public func ethCall(to: String, data: Data, block: String = "latest") async throws -> Data {
        try await call("eth_call", [["to": to, "data": data.colonyPrefixedHex], block], decode: Self.decodeHex)
    }

    public func channelState(channel: String, buyer: String, pool: String, channels: String) async throws -> ChannelState {
        guard let id = Data(colonyHexString: channel), id.count == 32 else { throw RPCError.failed("Channel id must be 32 bytes") }
        let res = try await ethCall(to: channels, data: try selector("channels(bytes32)") + id)
        return Self.classifyChannel(res, buyer: buyer, pool: pool)
    }

    public static func classifyChannel(_ result: Data, buyer: String, pool: String) -> ChannelState {
        let bytes = [UInt8](result)
        guard bytes.count >= 9 * 32 else { return ChannelState(belongs: nil, deposit: 0, closed: false, ended: false) }
        let deposit = abiUInt64(Data(bytes[64..<96]))
        let onChainBuyer = Data(bytes[12..<32]).colonyPrefixedHex
        let onChainSeller = Data(bytes[44..<64]).colonyPrefixedHex
        if onChainBuyer == "0x" + String(repeating: "0", count: 40) {
            return ChannelState(belongs: nil, deposit: deposit, closed: false, ended: false)
        }
        let status = bytes[8 * 32 + 31]
        let statusHighZero = bytes[(8 * 32)..<(8 * 32 + 31)].allSatisfy { $0 == 0 }
        let closeRequested = bytes[(7 * 32)..<(8 * 32)].contains { $0 != 0 }
        let parties = onChainBuyer.lowercased() == buyer.lowercased() && onChainSeller.lowercased() == pool.lowercased()
        let active = statusHighZero && status == activeStatus && !closeRequested
        let closed = parties && !active
        return ChannelState(belongs: parties && active, deposit: deposit, closed: closed, ended: closed && status != activeStatus)
    }

    public func poolCredit(channel: String, worker: String, pool: String) async throws -> PoolCredit? {
        guard let id = Data(colonyHexString: channel), id.count == 32 else { throw RPCError.failed("Channel id must be 32 bytes") }
        let latest = try await call("eth_blockNumber", []) { raw -> String in
            guard let s = raw as? String, s.hasPrefix("0x") else { throw RPCError.failed("Malformed block number") }
            return s
        }
        let creditData = try selector("workerCredit(bytes32,address)") + id + (try addressWord(worker))
        let heldData = try selector("heldUnattributed(bytes32)") + id
        let regData = try selector("registry()")
        let chSel = try selector("channels()")

        async let creditWords = ethCall(to: pool, data: creditData, block: latest)
        async let heldWords = ethCall(to: pool, data: heldData, block: latest)
        async let regWord = ethCall(to: pool, data: regData, block: latest)
        let words = try await creditWords
        if words.isEmpty {
            let deployed = !(try await code(at: pool)).isEmpty
            if !deployed { return nil }
        }
        guard words.count == 64 else { throw RPCError.failed("Malformed workerCredit answer") }
        let held = try await heldWords
        guard held.count == 64 else { throw RPCError.failed("Malformed heldUnattributed answer") }
        var settledChannels: String?
        if let r = try? await regWord, r.count == 32,
           let chWord = try? await ethCall(to: Data(r.suffix(20)).colonyPrefixedHex, data: chSel, block: latest),
           chWord.count == 32 {
            settledChannels = Data(chWord.suffix(20)).colonyPrefixedHex
        }
        return PoolCredit(
            settled: Self.abiUInt64(words.subdata(in: 0..<32)),
            credited: Self.abiUInt64(words.subdata(in: 32..<64)),
            held: Self.abiUInt64(held.subdata(in: 0..<32)),
            channels: settledChannels
        )
    }

    public func payoutOf(worker: String, pool: String) async throws -> String? {
        let word = try await ethCall(to: pool, data: try selector("payoutOf(address)") + (try addressWord(worker)))
        if word.isEmpty { throw RPCError.noContract }
        guard word.count == 32 else { throw RPCError.failed("Malformed payoutOf answer") }
        let addr = word.suffix(20)
        return addr.allSatisfy { $0 == 0 } ? nil : Data(addr).colonyPrefixedHex
    }

    public func payoutNonce(worker: String, pool: String) async throws -> UInt64 {
        let word = try await ethCall(to: pool, data: try selector("payoutNonce(address)") + (try addressWord(worker)))
        guard word.count == 32 else { throw RPCError.failed("Malformed payoutNonce answer") }
        return Self.abiUInt64(word)
    }
}

/// Request admission gate (concurrency = 1, bounded pool checks, rolling-hour free quota, replay protection).
@MainActor
public final class ColonyRequestGate {
    public static let maxConcurrency = 1
    public static let checkBodyBytes = 8 * 1024
    public static let checkMaxTokens = 16
    public static let checksPerHour = 240
    public static let maxRequestLifetime: TimeInterval = 660

    public enum Admission: Equatable {
        case full
        case free
        case check(maxTokens: Int)
        case refused(String)
    }

    private var active: Set<String> = []
    private var checkTimes: [Date] = []
    private var freeTimes: [Date] = []
    private var served: [String: Date] = [:]

    public init() {}

    public func reserve(_ id: String) -> String? {
        if active.contains(id) { return "Duplicate request id" }
        guard active.count < Self.maxConcurrency else { return "Worker busy: \(Self.maxConcurrency) request at a time" }
        active.insert(id)
        return nil
    }

    public func release(_ id: String) { active.remove(id) }

    public func claimOnce(bindingHex: String, expires: Date, now: Date = .now) -> String? {
        guard expires >= now else { return "Request has expired" }
        guard expires.timeIntervalSince(now) <= Self.maxRequestLifetime else { return "Request expiry is too far ahead" }
        let key = bindingHex.lowercased()
        guard served[key] == nil else { return "Request was already served" }
        served = served.filter { $0.value >= now }
        served[key] = expires
        return nil
    }

    public func admitNonChannel(
        buyer: String?, channel: String?, poolCheck: Bool, bodyBytes: Int,
        price: ColonyServicePrice?, freePerHour: Int, now: Date = .now
    ) -> Admission? {
        if poolCheck {
            guard buyer == nil else { return .refused("A pool check carries no buyer binding") }
            guard bodyBytes <= Self.checkBodyBytes else { return .refused("Check request too large") }
            checkTimes.removeAll { now.timeIntervalSince($0) >= 3600 }
            guard checkTimes.count < Self.checksPerHour else { return .refused("Check rate limit exceeded") }
            checkTimes.append(now)
            return .check(maxTokens: Self.checkMaxTokens)
        }
        guard buyer != nil, let channel else {
            return .refused("Buyer requests must be signed by the buyer and bound to a payment channel")
        }
        if channel.allSatisfy({ $0 == "0" || $0 == "x" || $0 == "X" }) {
            let isZeroPrice = price.map { !$0.isChargeable } ?? false
            guard isZeroPrice else {
                return .refused("The pool prices this model above zero: buyer requests must use a payment channel")
            }
            guard freePerHour > 0 else {
                return .refused("Free requests are disabled in this worker's settings")
            }
            freeTimes.removeAll { now.timeIntervalSince($0) >= 3600 }
            guard freeTimes.count < freePerHour else {
                return .refused("Hourly free request limit (\(freePerHour)/hr) reached")
            }
            return .free
        }
        return nil // Paid channel: caller verifies on-chain channel + SpendingAuth.
    }

    /// Records a served free request AFTER replay/expiry checks pass so replayed free requests cannot exhaust quota.
    public func recordFreeAccepted(now: Date = .now) {
        freeTimes.removeAll { now.timeIntervalSince($0) >= 3600 }
        freeTimes.append(now)
    }

    public func reset() {
        active.removeAll()
        checkTimes.removeAll()
        freeTimes.removeAll()
        served.removeAll()
    }
}

/// Paid-before-served payment ledger and answer delivery tracker (matching Antseed `WorkerPaymentLedger`).
@MainActor
public final class ColonyPaymentLedger {
    public static let maxUnpaidAnswers = 2
    public static let maxInterruptedAnswers = 2
    public static let interruptedWindow: TimeInterval = 30 * 60

    struct Checkpoint: Codable, Equatable { var cumulative, attributed: UInt64 }
    struct Account: Codable {
        var paid: UInt64 = 0, credited: UInt64 = 0, settledCost: UInt64 = 0
        var owed: [UInt64] = [], provisional: [UInt64] = [], checkpoints: [Checkpoint] = []
        var interrupted: [Double] = []
        var running = 0
        var closed = false
        enum CodingKeys: String, CodingKey { case paid, credited, settledCost, owed, provisional, checkpoints, interrupted, closed }
    }
    private struct Snapshot: Codable {
        var channels: [String: Account]
        var order: [String]
    }

    private static let maxChannels = 10_000, maxCheckpoints = 16, maxProvisional = 64
    private let file: URL?
    private let now: () -> Date
    private var accounts: [String: Account] = [:]
    private var order: [String] = []
    private var pendingDeliveries: [String: (channel: String, cost: UInt64)] = [:]
    private var earlyDeliveries = Set<String>()

    public init(file: URL? = nil, now: @escaping () -> Date = Date.init) {
        self.file = file
        self.now = now
        if let file, let data = try? Data(contentsOf: file), let snap = try? JSONDecoder().decode(Snapshot.self, from: data) {
            accounts = snap.channels
            order = snap.order.filter { snap.channels[$0] != nil }
        }
    }

    public static func redeemable(attributed: UInt64, cumulative: UInt64, settled: UInt64, credited: UInt64, held: UInt64) -> UInt64 {
        guard cumulative >= settled else { return min(attributed, credited) }
        let (partial, ov1) = credited.addingReportingOverflow(cumulative - settled)
        let (cap, ov2) = partial.addingReportingOverflow(held)
        return (ov1 || ov2) ? attributed : min(attributed, cap)
    }

    public func awaitingDelivery(_ id: String) -> Bool { pendingDeliveries[id] != nil }

    public func admit(channel: String, attributed: UInt64, cumulative: UInt64, credited: UInt64) -> String? {
        let key = channel.lowercased()
        var acc: Account
        if let existing = accounts[key] {
            acc = existing
            order.removeAll { $0 == key }
        } else {
            if accounts.count >= Self.maxChannels, !evictOne() {
                return "Worker is tracking too many active channels to admit another"
            }
            let covered = max(attributed, credited)
            acc = Account(paid: covered, credited: credited, settledCost: covered)
        }
        order.append(key)
        defer { save() }
        guard !acc.closed else {
            accounts[key] = acc
            return "Channel is closed"
        }
        if attributed > acc.paid {
            acc.paid = attributed
            acc.checkpoints.append(Checkpoint(cumulative: cumulative, attributed: attributed))
            if acc.checkpoints.count > Self.maxCheckpoints { acc.checkpoints.removeFirst() }
        }
        Self.apply(credited: credited, to: &acc)
        guard acc.owed.count + acc.running + 1 <= Self.maxUnpaidAnswers else {
            accounts[key] = acc
            return "Payment for earlier answers on this channel has not arrived (\(acc.owed.count) unpaid)"
        }
        let cutoff = now().timeIntervalSince1970 - Self.interruptedWindow
        acc.interrupted.removeAll { $0 <= cutoff }
        if acc.interrupted.count >= Self.maxInterruptedAnswers {
            accounts[key] = acc
            let retryIn = max(1, Int((acc.interrupted[0] - cutoff).rounded(.up)))
            return "\(acc.interrupted.count) answers on this channel were cut off recently; retry in \(retryIn)s"
        }
        acc.running += 1
        accounts[key] = acc
        return nil
    }

    @discardableResult
    public func reconcile(channel: String, settled: UInt64, credited: UInt64, held: UInt64) -> Bool {
        let key = channel.lowercased()
        guard var acc = accounts[key] else { return false }
        acc.credited = max(acc.credited, credited)
        let curCredited = acc.credited
        func counted(_ cp: Checkpoint) -> UInt64 {
            Self.redeemable(attributed: cp.attributed, cumulative: cp.cumulative, settled: settled, credited: curCredited, held: held)
        }
        let short = acc.checkpoints.contains { counted($0) < $0.attributed }
        acc.checkpoints.removeAll { $0.cumulative < settled }
        if short {
            let best = acc.checkpoints.map(counted).reduce(curCredited, max)
            if best < acc.paid {
                acc.paid = best
                while acc.settledCost > best, let c = acc.provisional.popLast() {
                    acc.settledCost -= c
                    acc.owed.insert(c, at: 0)
                }
                if acc.settledCost > best {
                    acc.owed.insert(acc.settledCost - best, at: 0)
                    acc.settledCost = best
                }
            }
        }
        Self.apply(credited: curCredited, to: &acc)
        accounts[key] = acc
        save()
        return short
    }

    public func markClosed(channel: String) {
        let key = channel.lowercased()
        guard var acc = accounts[key], !acc.closed else { return }
        acc.closed = true
        accounts[key] = acc
        save()
    }

    public func sent(_ id: String, channel: String, cost: UInt64) {
        if earlyDeliveries.remove(id) != nil { served(channel: channel, cost: cost) }
        else { pendingDeliveries[id] = (channel, cost) }
    }

    public func delivered(_ id: String, running: Bool) {
        if let ans = pendingDeliveries.removeValue(forKey: id) { served(channel: ans.channel, cost: ans.cost) }
        else if running { earlyDeliveries.insert(id) }
    }

    public func cancelled(_ id: String) {
        earlyDeliveries.remove(id)
        if let ans = pendingDeliveries.removeValue(forKey: id) { interrupted(channel: ans.channel) }
    }

    public func finished(_ id: String) { earlyDeliveries.remove(id) }

    public func connectionEnded() {
        for ans in pendingDeliveries.values { interrupted(channel: ans.channel) }
        pendingDeliveries.removeAll()
        earlyDeliveries.removeAll()
        var mutated = false
        for (key, var acc) in accounts where acc.running > 0 {
            acc.running = 0
            accounts[key] = acc
            mutated = true
        }
        if mutated { save() }
    }

    public func served(channel: String, cost: UInt64) {
        let key = channel.lowercased()
        guard var acc = accounts[key] else { return }
        acc.running = max(0, acc.running - 1)
        if cost > 0 { acc.owed.append(cost) }
        accounts[key] = acc
        save()
    }

    public func interrupted(channel: String) {
        let key = channel.lowercased()
        guard var acc = accounts[key] else { return }
        acc.running = max(0, acc.running - 1)
        acc.interrupted.append(now().timeIntervalSince1970)
        if acc.interrupted.count > Self.maxInterruptedAnswers { acc.interrupted.removeFirst() }
        accounts[key] = acc
        save()
    }

    public func released(channel: String) {
        let key = channel.lowercased()
        guard var acc = accounts[key] else { return }
        acc.running = max(0, acc.running - 1)
        accounts[key] = acc
    }

    private static func apply(credited: UInt64, to acc: inout Account) {
        acc.credited = max(acc.credited, credited)
        acc.paid = max(acc.paid, acc.credited)
        while let first = acc.owed.first {
            let (settled, ov) = acc.settledCost.addingReportingOverflow(first)
            guard !ov, settled <= acc.paid else { break }
            acc.settledCost = settled
            acc.owed.removeFirst()
            acc.provisional.append(first)
            if acc.provisional.count > maxProvisional { acc.provisional.removeFirst() }
        }
        let pending = acc.provisional.reduce(UInt64(0)) { sum, c in
            let (t, ov) = sum.addingReportingOverflow(c)
            return ov ? .max : t
        }
        var final = acc.settledCost - min(acc.settledCost, pending)
        while let first = acc.provisional.first {
            let (cov, ov) = final.addingReportingOverflow(first)
            guard !ov, cov <= acc.credited else { break }
            final = cov
            acc.provisional.removeFirst()
        }
    }

    private func evictOne() -> Bool {
        guard let idx = order.firstIndex(where: { accounts[$0].map { $0.running == 0 && !$0.closed } ?? true }) else { return false }
        accounts.removeValue(forKey: order.remove(at: idx))
        return true
    }

    private func save() {
        guard let file, let data = try? JSONEncoder().encode(Snapshot(channels: accounts, order: order)) else { return }
        ColonyMemorySizing.writeOwnerOnly(data, to: file)
    }
}
