import Foundation

public struct AntseedFailure: Error, Equatable, Sendable {
    public var words: String; public var detail: String?
    public init(_ words: String, detail: String? = nil) { self.words = words; self.detail = detail }
}

public struct AntseedMarket: Decodable, Equatable, Sendable {
    public struct Totals: Decodable, Equatable, Sendable { public var activePeers, activeOfferings, uniqueServices, sellerCount: Int }

    public struct Seller: Decodable, Identifiable, Hashable, Sendable {
        public struct Trust: Decodable, Hashable, Sendable {
            public struct Verification: Decodable, Hashable, Sendable { public var sameCount, diffCount: Int? }
            public struct Identity: Decodable, Hashable, Sendable { public var kind, claim: String? }
            public var score, poolStakeAnts, usageLastEpochUsdcMicros: Double?
            public var washFlagged: Bool?; public var agentId, fetchedAt: Int?
            public var verification: Verification?; public var identity: Identity?
        }
        public var address, peerId, name: String; public var onChainReputationScore: Double?; public var offeringCount, maxConcurrency, currentLoad: Int
        public var onChainChannelCount: Int?; public var region: String?; public var trust: Trust?
        public var id: String { address }
    }

    public struct Offering: Decodable, Identifiable, Hashable, Sendable {
        public struct Key: Hashable, Sendable {
            public let id, seller, peer, provider, service: String
            public init(id: String, seller: String, peer: String, provider: String, service: String) {
                self.id = id; self.seller = seller; self.peer = peer; self.provider = provider; self.service = service
            }
        }
        public struct UnitPrice: Decodable, Hashable, Sendable { public var minUsd, maxUsd: Double? }
        public var id, sellerAddress, peerId, sellerName, provider, service: String; public var serviceDisplayName: String?
        public var sellerOnChainReputationScore: Double?; public var categories, protocols: [String]
        public var inputUsdPerMillion, outputUsdPerMillion: Double; public var cachedInputUsdPerMillion: Double?
        public var hasPricedUnits: Bool; public var maxConcurrency, currentLoad, lastSeenAtMs: Int
        public var region: String?; public var sellerOnChainChannelCount: Int?; public var unitPrices: [String: UnitPrice]?
        public var key: Key { Key(id: id, seller: sellerAddress, peer: peerId, provider: provider, service: service) }
        public var isFree: Bool { inputUsdPerMillion == 0 && outputUsdPerMillion == 0 && (cachedInputUsdPerMillion ?? 0) == 0 && !hasPricedUnits }
        public var route: String { peerId.isEmpty ? service : "\(peerId)@\(service)" }
        fileprivate var order: (Int, Double, Double, String) {
            let sum = inputUsdPerMillion + outputUsdPerMillion
            let rep = sellerOnChainReputationScore.flatMap { $0.isFinite ? $0 : nil }
            return (hasPricedUnits ? 1 : 0, sum.isFinite ? sum : .infinity, -(rep ?? -.infinity), id)
        }
    }

    public var status: String; public var source: String?; public var updatedAt: Int; public var totals: Totals; public var sellers: [Seller]; public var offerings: [Offering]

    public func offerings(matching query: String, freeOnly: Bool, limit: Int) -> [Offering] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let hits = offerings.filter { o in
            (!freeOnly || o.isFree) && (q.isEmpty || [o.service, o.serviceDisplayName ?? "", o.sellerName].contains { $0.range(of: q, options: .caseInsensitive) != nil })
        }
        return Array(hits.sorted { $0.order < $1.order }.prefix(limit))
    }
}

public enum AntseedVerifierDrift: Equatable, Sendable {
    case unknown
    case aligned(pinned: String)
    case missing(pinned: String)
    case drifted(pinned: String, installed: String)
    case unsafePath(String)

    public static let packageName = "@antseed/antseed-verifier"
    public static let npmPackageURL = URL(string: "https://www.npmjs.com/package/@antseed/antseed-verifier")!

    public var pinnedVersion: String? {
        switch self {
        case .aligned(let pinned), .missing(let pinned), .drifted(let pinned, _): pinned
        case .unknown, .unsafePath: nil
        }
    }

    public var installedVersion: String? {
        switch self {
        case .aligned(let pinned): pinned
        case .drifted(_, let installed): installed
        case .unknown, .missing, .unsafePath: nil
        }
    }

    public var needsRepair: Bool {
        switch self {
        case .drifted, .missing: true
        case .unknown, .aligned, .unsafePath: false
        }
    }

    public var repairCommand: String? {
        pinnedVersion.map { "npm install --ignore-scripts \(Self.packageName)@\($0)" }
    }

    public var summary: String {
        switch self {
        case .unknown: "Not checked"
        case .aligned(let pinned): "Aligned (\(pinned))"
        case .missing(let pinned): "Missing (\(pinned) required)"
        case .drifted(let pinned, let installed): "\(installed) installed · \(pinned) required"
        case .unsafePath(let detail): detail
        }
    }

    public static func strictSemver(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed == raw, !trimmed.isEmpty, trimmed.utf8.count <= 32,
              trimmed.utf8.allSatisfy({ $0 < 128 }) else { return nil }
        let split = trimmed.split(separator: "-", maxSplits: 1, omittingEmptySubsequences: false)
        let core = split[0].split(separator: ".", omittingEmptySubsequences: false)
        guard core.count == 3, core.allSatisfy({ seg in
            !seg.isEmpty
                && seg.utf8.allSatisfy({ (0x30...0x39).contains($0) })
                && !(seg.count > 1 && seg.first == "0")
        }) else { return nil }
        if split.count == 2 {
            let pre = split[1].split(separator: ".", omittingEmptySubsequences: false)
            guard !pre.isEmpty, pre.allSatisfy({ ident in
                !ident.isEmpty && ident.utf8.allSatisfy { b in
                    (0x30...0x39).contains(b) || (0x41...0x5A).contains(b)
                        || (0x61...0x7A).contains(b) || b == 0x2D
                }
            }) else { return nil }
        }
        return trimmed
    }

    public static func parseError(_ message: String) -> (pinned: String, installed: String?)? {
        guard message.contains(packageName),
              let lockRange = message.range(of: "version-locked to ") else { return nil }
        let rest = message[lockRange.upperBound...]
        let trimChars = CharacterSet(charactersIn: ".,;)\"'")
        guard let rawPin = rest.split(whereSeparator: \.isWhitespace).first else { return nil }
        let cleanedPin = String(rawPin).trimmingCharacters(in: trimChars)
        guard let pinned = strictSemver(cleanedPin) else { return nil }
        var installed: String?
        if let instRange = rest.range(of: "but version "),
           let rawInst = rest[instRange.upperBound...].split(whereSeparator: \.isWhitespace).first {
            installed = strictSemver(String(rawInst).trimmingCharacters(in: trimChars))
        }
        return (pinned, installed)
    }
}

public enum AntseedAction: Hashable, Sendable {
    case authorizeSelf, buyerWithdraw(usdc: String), sellerRegister, stake(ants: String, agent: Int, epochs: Int), claimRewards
    case extend(position: Int, epochs: Int), maxLock(position: Int, on: Bool), withdrawPreview(positions: [Int]), withdraw(positions: [Int], acceptBurn: Bool)
    case repairVerifier(pinned: String, installed: String?)

    public var arguments: [String] {
        switch self {
        case .authorizeSelf: ["buyer", "set-authorized-wallet", "--self"]
        case .buyerWithdraw(let usdc): ["buyer", "withdraw", usdc]
        case .sellerRegister: ["seller", "register"]
        case .stake(let ants, let agent, let epochs): ["ants", "stake", ants, "--agent", String(agent), "--epochs", String(epochs)]
        case .claimRewards: ["ants", "rewards", "claim"]
        case .extend(let position, let epochs): ["ants", "extend", String(position), "--epochs", String(epochs)]
        case .maxLock(let position, let on): ["ants", "max-lock", String(position)] + (on ? [] : ["--off"])
        case .withdrawPreview(let positions): ["ants", "withdraw"] + positions.map(String.init) + ["--preview"]
        case .withdraw(let positions, let burn): ["ants", "withdraw"] + positions.map(String.init) + ["--yes"] + (burn ? ["--accept-slashing"] : [])
        case .repairVerifier(let pinned, _): ["install", "--ignore-scripts", "\(AntseedVerifierDrift.packageName)@\(pinned)"]
        }
    }

    public var movesValue: Bool { if case .withdrawPreview = self { false } else { true } }

    public var requiresWallet: Bool {
        if case .repairVerifier = self { false } else { true }
    }

    public var valid: Bool {
        switch self {
        case .authorizeSelf, .sellerRegister, .claimRewards: true
        case .buyerWithdraw(let usdc): Self.amount(usdc, decimals: 6) != nil
        case .stake(let ants, let agent, let epochs): Self.amount(ants, decimals: 18) != nil && agent > 0 && (1...104).contains(epochs)
        case .extend(let position, let epochs): position > 0 && (1...104).contains(epochs)
        case .maxLock(let position, _): position > 0
        case .withdrawPreview(let positions), .withdraw(let positions, _): !positions.isEmpty && positions.allSatisfy { $0 > 0 }
        case .repairVerifier(let pinned, _): AntseedVerifierDrift.strictSemver(pinned) != nil
        }
    }

    public static func amount(_ text: String, decimals: Int) -> String? {
        decimal(text, decimals: decimals).flatMap { $0.utf8.contains(where: { (0x31...0x39).contains($0) }) ? $0 : nil }
    }

    public static func decimal(_ text: String, decimals: Int) -> String? {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines), parts = t.split(separator: ".", omittingEmptySubsequences: false)
        let digits = { (s: Substring) in !s.isEmpty && s.utf8.allSatisfy { (0x30...0x39).contains($0) } }
        guard t.utf8.count <= 30, (1...2).contains(parts.count), parts.allSatisfy(digits), parts.count == 1 || parts[1].utf8.count <= decimals else { return nil }
        return t
    }
}

public struct AntseedActionResult: Equatable, Sendable {
    public var succeeded: Bool; public var lines: [String]; public var transactions: [URL]

    public init(succeeded: Bool, output: String) {
        self.succeeded = succeeded
        lines = output.split(whereSeparator: { $0 == "\n" || $0 == "\r\n" }).compactMap { raw in
            let shown = Antseed.plain(String(raw.split(separator: "\r").last ?? raw)).replacing(/^[\u{2800}-\u{28FF}]+ ?|\s+$/, with: "")
            return shown.isEmpty ? nil : shown
        }
        var seen = Set<String>(); transactions = []
        for line in lines where line.contains("basescan.org/tx/") || line.trimmingCharacters(in: .whitespaces).hasPrefix("Transaction:") {
            for hash in line.matches(of: /0x[0-9a-fA-F]{64}(?![0-9a-fA-F])/).map({ $0.output.lowercased() }) where seen.insert(hash).inserted {
                transactions.append(URL(string: "https://basescan.org/tx/\(hash)")!)
            }
        }
    }
}

public struct AntseedBalance: Decodable, Equatable, Sendable { public var address, walletUSDC, depositsAvailable, depositsReserved: String? }

public struct AntseedSellerStatus: Decodable, Equatable, Sendable {
    public struct OnChain: Decodable, Equatable, Sendable { public var agentId: Int?; public var registryBound, eligible: Bool?; public var activePoolStake, minPoolStake: String? }
    public struct Health: Decodable, Equatable, Sendable {
        public struct Gas: Decodable, Equatable, Sendable { public var depleted: Bool?; public var balanceEth: Double? }
        public struct Model: Decodable, Equatable, Sendable { public var service, status, reason: String? }
        public var available, running: Bool?; public var peerId: String?; public var gas: Gas?; public var models: [Model]?
    }
    public var state, earningsToday, walletAddress, onChainError: String?; public var peerCount, tokensToday, activeChannels: Int?
    public var notices: [String]?; public var onChain: OnChain?; public var health: Health?
}

public struct AntseedSellerConfig: Decodable, Equatable, Sendable {
    public struct Provider: Decodable, Equatable, Sendable { public var plugin, baseUrl: String?; public var services: [String: Service]? }
    public struct Service: Decodable, Equatable, Sendable { public var upstreamModel: String?; public var pricing: Pricing? }
    public struct Pricing: Decodable, Equatable, Sendable { public var inputUsdPerMillion, outputUsdPerMillion: Double? }
    public var maxConcurrentBuyers: Int?; public var publicAddress: String?; public var providers: [String: Provider]?
}

public struct AntseedReach: Decodable, Equatable, Sendable {
    public struct Probe: Decodable, Equatable, Sendable { public var reachable: Bool? }
    public var configuredAddress, classification: String?; public var publiclyRoutable, healthy: Bool?; public var localTcpProbe: Probe?
}

public struct AntseedAntsStatus: Decodable, Equatable, Sendable {
    public struct Epoch: Decodable, Equatable, Sendable { public var current, epochDuration, secondsToBoundary: Int? }
    public struct Wallet: Decodable, Equatable, Sendable {
        public var address, ants, eth, totalActiveStake: String?; public var canTransfer, sellerBound: Bool?; public var positionCount, agentId: Int?
    }
    public struct Rewards: Decodable, Equatable, Sendable { public var total: String? }
    public var phase: String?; public var epoch: Epoch?; public var wallet: Wallet?; public var notices: [String]?; public var rewards: Rewards?
}

public struct AntseedPositions: Decodable, Equatable, Sendable {
    public struct Config: Decodable, Equatable, Sendable { public var minStakeEpochs, maxStakeEpochs: Int? }
    public struct Position: Decodable, Identifiable, Equatable, Sendable {
        public var id: Int; public var agentId, stakeEndEpoch, epochsRemaining, projectedSlashBps: Int?; public var amount, state, pendingReward: String?
        public var changePending, maxLocked: Bool?
    }
    public struct Totals: Decodable, Equatable, Sendable { public var activeStake, pendingRewards: String? }
    public var currentEpoch: Int?; public var config: Config?; public var positions: [Position]?; public var totals: Totals?
}

public struct AntseedPools: Decodable, Equatable, Sendable {
    public struct Pool: Decodable, Identifiable, Equatable, Sendable {
        public struct Profile: Decodable, Equatable, Sendable { public var name: String? }
        public var agentId: Int; public var seller, activeStake, lastEpochRewardPer1kPower, projectedRewardPer1kPower, yourStake: String?
        public var profile: Profile?; public var stakeable: Bool?; public var powerShareBps: Int?
        public var id: Int { agentId }
    }
    public var currentEpoch: Int?; public var sourceError: String?; public var pools: [Pool]?
}

public struct AntseedBuyerStatus: Decodable, Equatable, Sendable { public var ok, discovering: Bool?; public var peerCount, uptimeMs: Int? }

public struct AntseedModel: Decodable, Identifiable, Equatable, Sendable {
    public struct Price: Decodable, Equatable, Sendable {
        public var input, output: Double?
        enum CodingKeys: String, CodingKey { case input = "input_usd_per_million", output = "output_usd_per_million" }
    }
    public var id: String; public var name, type: String?; public var price: Price?; public var peers: Int?
    enum CodingKeys: String, CodingKey { case id, name, type, price = "reference_price", peers }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id); name = try c.decodeIfPresent(String.self, forKey: .name); type = try c.decodeIfPresent(String.self, forKey: .type)
        price = try c.decodeIfPresent(Price.self, forKey: .price); peers = c.contains(.peers) ? try c.nestedUnkeyedContainer(forKey: .peers).count : nil
    }
}

public struct AntseedDeposits: Decodable, Equatable, Sendable {
    public struct Status: Decodable, Equatable, Sendable { public var usdcBalance: String?; public var lastEvent: Event? }
    public struct Event: Decodable, Equatable, Sendable { public var phase, amountBaseUnits, error: String? }
    public var watcher: Bool?; public var reason: String?; public var status: Status?
}

public extension Antseed {
    private static let posixLocale = Locale(identifier: "en_US_POSIX")

    /// Exact sign check for unsigned integer base-unit strings (e.g. 18-decimal wei). `nil` if missing or non-numeric.
    static func hasPositiveUnits(_ base: String?) -> Bool? {
        guard let raw = base?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty,
              raw.utf8.allSatisfy({ (0x30...0x39).contains($0) }) else { return nil }
        return raw.utf8.contains { (0x31...0x39).contains($0) }
    }

    /// Exact sign check for decimal strings (e.g. USDC). `nil` if missing or unparseable.
    static func hasPositiveDecimal(_ text: String?) -> Bool? {
        guard let raw = text?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty,
              let dec = Decimal(string: raw, locale: posixLocale), !dec.isNaN else { return nil }
        return dec > 0
    }

    /// Exact comparison of two decimal strings without Double rounding drift.
    static func compareDecimal(_ lhs: String, _ rhs: String) -> ComparisonResult? {
        guard let a = Decimal(string: lhs.trimmingCharacters(in: .whitespacesAndNewlines), locale: posixLocale),
              let b = Decimal(string: rhs.trimmingCharacters(in: .whitespacesAndNewlines), locale: posixLocale),
              !a.isNaN, !b.isNaN else { return nil }
        if a < b { return .orderedAscending }
        if a > b { return .orderedDescending }
        return .orderedSame
    }

    /// Rejects 1970 epoch placeholders (< 2000-01-01) and bogus future timestamps (> 5 min ahead).
    static func saneEpochDate(ms: Int, now: Date = .now) -> Date? {
        guard ms >= 946_684_800_000 else { return nil }
        let date = Date(timeIntervalSince1970: Double(ms) / 1_000)
        guard date.timeIntervalSince(now) <= 300 else { return nil }
        return date
    }
}
