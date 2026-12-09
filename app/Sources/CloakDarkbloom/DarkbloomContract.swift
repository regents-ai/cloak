import Foundation

public struct DarkbloomFailure: Error, Equatable, Sendable {
    public var words: String; public var detail: String?
    public init(_ words: String, detail: String? = nil) { self.words = words; self.detail = detail }
}

public enum DarkbloomError: Error, Equatable, Sendable {
    case unreachable, unreadable, refused(String)
    public var reason: String {
        switch self {
        case .unreachable: "Darkbloom's control service isn't answering."
        case .unreadable: "Darkbloom answered in a way Cloak doesn't know."
        case .refused(let words): words
        }
    }
}

public enum DarkbloomAction: Equatable, Sendable {
    case download(model: String), remove(model: String), cancel(operation: String), stop, link, accountSignIn

    public var body: Data {
        var f = ["id": UUID().uuidString.lowercased()]
        switch self {
        case .download(let m): f["action"] = "download"; f["model"] = m
        case .remove(let m): f["action"] = "remove"; f["model"] = m
        case .cancel(let op): f["action"] = "cancel"; f["operation"] = op
        case .stop: f["action"] = "stop"; case .link: f["action"] = "link"; case .accountSignIn: f["action"] = "account-signin"
        }
        return try! JSONEncoder().encode(f)
    }
}

public struct DarkbloomReasons: Equatable, Sendable {
    private var failure: String?; private var last: String?
    public init() {}
    public var reason: String? { failure ?? last }

    public mutating func hear(_ line: String) {
        let text = line.trimmingCharacters(in: .whitespaces); guard !text.isEmpty else { return }
        if text.hasPrefix("✗") || text.hasPrefix("Error:") { failure = Self.clean(text) } else { last = Self.clean(text) }
    }

    public static func clean(_ line: String) -> String {
        String(line
            .replacing(/^(✗|Error:)\s*/, with: "")
            .replacing(/(https?:\/\/[^\s?#]+)[?#]\S*/) { $0.output.1 }
            .replacing(/(?i)\b(token|key|secret|password|authorization)\s*[:=]\s*(bearer\s+)?\S+/) { "\($0.output.1) …" }
            .replacing(/(?i)\bbearer\s+\S+/, with: "Bearer …")
            .replacing(/[A-Za-z0-9+\/=_-]{32,}/, with: "…").prefix(200))
    }
}

private extension KeyedDecodingContainer {
    func flexInt(_ k: Key) -> Int? { (try? decode(Int.self, forKey: k)) ?? (try? decode(String.self, forKey: k)).flatMap(Int.init) }
    func flexUInt64(_ k: Key) -> UInt64? { (try? decode(UInt64.self, forKey: k)) ?? (try? decode(String.self, forKey: k)).flatMap(UInt64.init) }
}

public struct DarkbloomSnapshot: Decodable, Equatable, Sendable {
    public var `protocol`: Int; public var version, state: String; public var linked: Bool
    public var accountRevision, resourceRevision, providerStatus, catalogError: String?
    public var models: [Model]; public var operations: [Operation]; public var memory: Memory
    public var endpoint: Endpoint?; public var link: Link?; public var account: Account?
    public var machine: Machine?; public var settings: Settings?; public var activity: Activity?
    public var metrics, stats: Metrics?

    public init(
        protocol: Int = 1, version: String = "0.10.19", linked: Bool = false, accountRevision: String? = nil, resourceRevision: String? = nil,
        state: String = "stopped", providerStatus: String? = nil, models: [Model] = [], operations: [Operation] = [],
        memory: Memory = Memory(totalGb: 48, pinBudgetGb: 32), endpoint: Endpoint? = nil, link: Link? = nil, account: Account? = nil,
        machine: Machine? = nil, settings: Settings? = nil, catalogError: String? = nil, activity: Activity? = nil, metrics: Metrics? = nil, stats: Metrics? = nil
    ) {
        self.protocol = `protocol`; self.version = version; self.linked = linked; self.accountRevision = accountRevision; self.resourceRevision = resourceRevision
        self.state = state; self.providerStatus = providerStatus; self.models = models; self.operations = operations; self.memory = memory
        self.endpoint = endpoint; self.link = link; self.account = account; self.machine = machine; self.settings = settings
        self.catalogError = catalogError; self.activity = activity; self.metrics = metrics; self.stats = stats
    }

    public var liveMetrics: Metrics? { metrics ?? stats }
    public var providerName: String? { [machine?.name, settings?.name].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } }

    public struct Activity: Decodable, Equatable, Sendable {
        public var startedAt: Double?
        public var requests, countedRequests, tokens, processedTokens, processedInputTokens, processedOutputTokens: Int?
        public var earningsMicroUsd: UInt64?
        public var resolvedRequests: Int? { requests ?? countedRequests }
        public var resolvedTokens: Int? { processedOutputTokens ?? processedTokens ?? tokens }

        public init(startedAt: Double? = nil, requests: Int? = nil, countedRequests: Int? = nil, tokens: Int? = nil, processedTokens: Int? = nil, processedInputTokens: Int? = nil, processedOutputTokens: Int? = nil, earningsMicroUsd: UInt64? = nil) {
            self.startedAt = startedAt; self.requests = requests; self.countedRequests = countedRequests; self.tokens = tokens
            self.processedTokens = processedTokens; self.processedInputTokens = processedInputTokens; self.processedOutputTokens = processedOutputTokens; self.earningsMicroUsd = earningsMicroUsd
        }

        private enum CodingKeys: String, CodingKey { case startedAt, requests, countedRequests, tokens, processedTokens, processedInputTokens, processedOutputTokens, earningsMicroUsd }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            startedAt = try? c.decode(Double.self, forKey: .startedAt)
            requests = c.flexInt(.requests); countedRequests = c.flexInt(.countedRequests); tokens = c.flexInt(.tokens)
            processedTokens = c.flexInt(.processedTokens); processedInputTokens = c.flexInt(.processedInputTokens)
            processedOutputTokens = c.flexInt(.processedOutputTokens); earningsMicroUsd = c.flexUInt64(.earningsMicroUsd)
        }
    }

    public struct Account: Decodable, Equatable, Sendable {
        public var signedIn, legacyData: Bool?; public var email, username, displayName, name, handle: String?
        public init(signedIn: Bool? = nil, email: String? = nil, username: String? = nil, displayName: String? = nil, name: String? = nil, handle: String? = nil, legacyData: Bool? = nil) {
            self.signedIn = signedIn; self.email = email; self.username = username; self.displayName = displayName; self.name = name; self.handle = handle; self.legacyData = legacyData
        }
        public var identity: String? { [email, username, handle, displayName, name].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } }
    }

    public struct Machine: Decodable, Equatable, Sendable { public var name: String?; public init(name: String? = nil) { self.name = name } }
    public struct Settings: Decodable, Equatable, Sendable { public var name: String?; public init(name: String? = nil) { self.name = name } }

    public struct Metrics: Decodable, Equatable, Sendable {
        public var tokensPerSecond, tps, uptimeSeconds: Double?
        public var requestsServed, totalRequests, activeRequests, inFlight: Int?
        public init(tokensPerSecond: Double? = nil, tps: Double? = nil, requestsServed: Int? = nil, totalRequests: Int? = nil, activeRequests: Int? = nil, inFlight: Int? = nil, uptimeSeconds: Double? = nil) {
            self.tokensPerSecond = tokensPerSecond; self.tps = tps; self.requestsServed = requestsServed; self.totalRequests = totalRequests
            self.activeRequests = activeRequests; self.inFlight = inFlight; self.uptimeSeconds = uptimeSeconds
        }
        public var resolvedTPS: Double? { tokensPerSecond ?? tps }
        public var resolvedRequests: Int? { requestsServed ?? totalRequests }
        public var resolvedActive: Int? { activeRequests ?? inFlight }
    }

    public struct Model: Decodable, Equatable, Sendable, Identifiable {
        public var id, displayName: String; public var sizeGb, memoryGb: Double?; public var quantization, description, registration: String?
        public var contextLength: Int?; public var downloaded, serving, loaded, eligible, network: Bool
        public init(id: String, displayName: String, sizeGb: Double? = nil, memoryGb: Double? = nil, quantization: String? = nil, description: String? = nil, contextLength: Int? = nil, downloaded: Bool = false, serving: Bool = false, loaded: Bool = false, eligible: Bool = true, network: Bool = true, registration: String? = nil) {
            self.id = id; self.displayName = displayName; self.sizeGb = sizeGb; self.memoryGb = memoryGb; self.quantization = quantization
            self.description = description; self.contextLength = contextLength; self.downloaded = downloaded; self.serving = serving
            self.loaded = loaded; self.eligible = eligible; self.network = network; self.registration = registration
        }
    }

    public struct Operation: Decodable, Equatable, Sendable {
        public var id, action, state, message: String; public var cancellable: Bool; public var model: String?; public var progress: Double?
        public init(id: String, action: String, state: String, message: String = "", cancellable: Bool = false, model: String? = nil, progress: Double? = nil) {
            self.id = id; self.action = action; self.state = state; self.message = message; self.cancellable = cancellable; self.model = model; self.progress = progress
        }
    }

    public struct Memory: Decodable, Equatable, Sendable {
        public var totalGb: Double; public var pinBudgetGb: Double?
        public init(totalGb: Double, pinBudgetGb: Double? = nil) { self.totalGb = totalGb; self.pinBudgetGb = pinBudgetGb }
    }
    public struct Endpoint: Decodable, Equatable, Sendable {
        public var baseUrl: String; public var authenticated: Bool
        public init(baseUrl: String, authenticated: Bool) { self.baseUrl = baseUrl; self.authenticated = authenticated }
    }
    public struct Link: Decodable, Equatable, Sendable {
        public var url, code: String
        public init(url: String, code: String) { self.url = url; self.code = code }
    }
}

public struct DarkbloomCloudEarnings: Decodable, Equatable, Sendable {
    public var linked: Bool
    public var balanceMicroUsd, lifetimeMicroUsd, weekMicroUsd, localDayMicroUsd, localLifetimeMicroUsd, localEarningsMicroUsd: UInt64?
    public var settledRecords: Int?; public var earningsComplete: Bool?; public var error: String?
    private enum CodingKeys: String, CodingKey { case linked, balanceMicroUsd, lifetimeMicroUsd, weekMicroUsd, localDayMicroUsd, localLifetimeMicroUsd, localEarningsMicroUsd, settledRecords, earningsComplete, error }

    public init(linked: Bool, balanceMicroUsd: UInt64? = nil, lifetimeMicroUsd: UInt64? = nil, weekMicroUsd: UInt64? = nil, localDayMicroUsd: UInt64? = nil, localLifetimeMicroUsd: UInt64? = nil, localEarningsMicroUsd: UInt64? = nil, settledRecords: Int? = nil, earningsComplete: Bool? = nil, error: String? = nil) {
        self.linked = linked; self.balanceMicroUsd = balanceMicroUsd; self.lifetimeMicroUsd = lifetimeMicroUsd; self.weekMicroUsd = weekMicroUsd
        self.localDayMicroUsd = localDayMicroUsd; self.localLifetimeMicroUsd = localLifetimeMicroUsd; self.localEarningsMicroUsd = localEarningsMicroUsd
        self.settledRecords = settledRecords; self.earningsComplete = earningsComplete; self.error = error
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        linked = (try? c.decode(Bool.self, forKey: .linked)) ?? false
        balanceMicroUsd = c.flexUInt64(.balanceMicroUsd); lifetimeMicroUsd = c.flexUInt64(.lifetimeMicroUsd); weekMicroUsd = c.flexUInt64(.weekMicroUsd)
        localDayMicroUsd = c.flexUInt64(.localDayMicroUsd); localLifetimeMicroUsd = c.flexUInt64(.localLifetimeMicroUsd); localEarningsMicroUsd = c.flexUInt64(.localEarningsMicroUsd)
        settledRecords = c.flexInt(.settledRecords); earningsComplete = try? c.decode(Bool.self, forKey: .earningsComplete); error = try? c.decode(String.self, forKey: .error)
    }

    public static func formatMicroUSD(_ micro: UInt64) -> String {
        if micro == 0 { return "$0.00" }
        let dollars = micro / 1_000_000, remainder = micro % 1_000_000
        if dollars > 0 || remainder >= 100_000 { let cents = (remainder + 5_000) / 10_000; return String(format: "$%llu.%02llu", dollars + cents / 100, cents % 100) }
        let tenThousandths = (remainder + 50) / 100
        if tenThousandths == 0 { return "<$0.0001" }
        var frac = String(format: "%04llu", tenThousandths); while frac.count > 2, frac.hasSuffix("0") { frac.removeLast() }
        return "$0.\(frac)"
    }
}

public struct DarkbloomSetup: Equatable, Sendable {
    public enum Mode: Equatable, Sendable { case onlyMe, both, network }
    public struct Job: Equatable, Sendable {
        public var mode: Mode; public var bind: String?; public var models: [String]; public var loaded, running, runsAtLoad: Bool
        public var allowWhileInUse: Bool?; public var meFirstIdleMinutes: Int?; public var computePercent: Int?
        public init(mode: Mode, bind: String? = nil, models: [String] = [], loaded: Bool = false, running: Bool = false, runsAtLoad: Bool = false, allowWhileInUse: Bool? = nil, meFirstIdleMinutes: Int? = nil, computePercent: Int? = nil) {
            self.mode = mode; self.bind = bind; self.models = models; self.loaded = loaded; self.running = running; self.runsAtLoad = runsAtLoad
            self.allowWhileInUse = allowWhileInUse; self.meFirstIdleMinutes = meFirstIdleMinutes; self.computePercent = computePercent
        }
    }

    public var job: Job?; public var listens, route: String?
    public init(job: Job? = nil, listens: String? = nil, route: String? = nil) { self.job = job; self.listens = listens; self.route = route }

    public static func route(in toml: String) -> String? {
        var local = false
        for line in toml.split(whereSeparator: \.isNewline) {
            let text = line.trimmingCharacters(in: .whitespaces)
            if text.hasPrefix("[") { local = text == "[local]"; continue }
            let parts = text.split(separator: "=", maxSplits: 1)
            guard local, parts.count == 2, parts[0].trimmingCharacters(in: .whitespaces) == "route" else { continue }
            return parts[1].split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)[0].trimmingCharacters(in: .whitespaces).trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
        }
        return nil
    }

    public static func loopback(_ address: String) -> Bool { address == "127.0.0.1" || address == "::1" }
}

public struct DarkbloomPricing: Decodable, Equatable, Sendable {
    public static let endpoint = URL(string: "https://api.darkbloom.dev/v1/pricing")!

    public struct Price: Decodable, Equatable, Sendable {
        public var model: String; public var inputPrice, outputPrice: Int; public var cacheReadPrice: Int?; public var inputUsd, outputUsd, cacheReadUsd: String?
        public init(model: String, inputPrice: Int, outputPrice: Int, cacheReadPrice: Int? = nil, inputUsd: String? = nil, outputUsd: String? = nil, cacheReadUsd: String? = nil) {
            self.model = model; self.inputPrice = inputPrice; self.outputPrice = outputPrice; self.cacheReadPrice = cacheReadPrice
            self.inputUsd = inputUsd; self.outputUsd = outputUsd; self.cacheReadUsd = cacheReadUsd
        }
        public var inputPerMillion: Double { Double(inputPrice) / 1_000_000.0 }
        public var outputPerMillion: Double { Double(outputPrice) / 1_000_000.0 }
        public var earningScore: Double { inputPerMillion * 0.25 + outputPerMillion * 0.75 }
        public var compactRate: String { "\(Self.format(inputPerMillion)) | \(Self.format(outputPerMillion)) / 1M" }
        private static func format(_ d: Double) -> String { d.formatted(.currency(code: "USD").precision(.fractionLength(2...(d < 0.10 ? 3 : 2)))) }
    }

    public var prices: [Price]; public var fallbackInputPrice, fallbackOutputPrice: Int?
    public init(prices: [Price], fallbackInputPrice: Int? = nil, fallbackOutputPrice: Int? = nil) {
        self.prices = prices; self.fallbackInputPrice = fallbackInputPrice; self.fallbackOutputPrice = fallbackOutputPrice
    }
    public func price(for modelID: String) -> Price? { prices.first { $0.model == modelID } ?? prices.first { $0.model.caseInsensitiveCompare(modelID) == .orderedSame } }
    public var fallbackEarningScore: Double { Double(fallbackInputPrice ?? 50_000) / 1_000_000.0 * 0.25 + Double(fallbackOutputPrice ?? 200_000) / 1_000_000.0 * 0.75 }
}

public extension JSONDecoder {
    static var darkbloom: JSONDecoder { let d = JSONDecoder(); d.keyDecodingStrategy = .convertFromSnakeCase; return d }
}
