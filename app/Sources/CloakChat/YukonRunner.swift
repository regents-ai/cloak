import Foundation

public enum YukonLens: String, CaseIterable, Identifiable, Codable, Sendable {
    case profiler, transfer, systems, contrarian
    public var id: String { rawValue }
    public var title: String {
        switch self {
        case .profiler: "Lens A · Profiler"
        case .transfer: "Lens B · Paper Transfer"
        case .systems: "Lens C · Systems Hot Path"
        case .contrarian: "Lens D · Contrarian / MTP"
        }
    }
    public var instruction: String {
        switch self {
        case .profiler: "Measure prefill vs decode wall time, Metal occupancy, register spills, and CPU-to-GPU bubbles before editing code."
        case .transfer: "Ban micro-tuning; port a structurally new mechanism from EAGLE, Medusa, SGLang, vLLM, or MLX-Swift onto editablePaths."
        case .systems: "Eliminate Swift ARC churn, actor/queue hops, sync barriers, buffer copies, and KV stride overhead in ContinuousBatchingV2."
        case .contrarian: "Invert the frontier assumption and test bounded Colab/local mtp-head.manifest.json falsifiers first."
        }
    }
}

public struct YukonRunnerConfig: Codable, Equatable, Sendable {
    public static let defaultBenchmark = "eigenlabs/mlxfast-inkling2-mini"
    public static let skillURL = URL(string: "https://regents.sh/keyfleet/skills/yukon/SKILL.md")!
    public static let supportedAgents = ["claude", "codex", "opencode", "pi"]

    public var enabled: Bool, benchmark: String, fleetID: String, lens: YukonLens, agentCLI: String
    public var pauseOnBattery: Bool, pauseOnHighThermal: Bool, overnightOnly: Bool
    public var windowStartHour: Int, windowEndHour: Int

    public init(
        enabled: Bool = false, benchmark: String = defaultBenchmark, fleetID: String = "",
        lens: YukonLens = .profiler, agentCLI: String = "claude", pauseOnBattery: Bool = true,
        pauseOnHighThermal: Bool = true, overnightOnly: Bool = true,
        windowStartHour: Int = 23, windowEndHour: Int = 7
    ) {
        self.enabled = enabled
        self.benchmark = benchmark.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? Self.defaultBenchmark : benchmark.trimmingCharacters(in: .whitespacesAndNewlines)
        self.fleetID = fleetID.trimmingCharacters(in: .whitespacesAndNewlines)
        self.lens = lens
        self.agentCLI = Self.supportedAgents.contains(agentCLI) ? agentCLI : "claude"
        self.pauseOnBattery = pauseOnBattery; self.pauseOnHighThermal = pauseOnHighThermal; self.overnightOnly = overnightOnly
        self.windowStartHour = ((windowStartHour % 24) + 24) % 24
        self.windowEndHour = ((windowEndHour % 24) + 24) % 24
    }
}

public struct YukonHostCondition: Equatable, Sendable {
    public let onBattery, lowPowerMode: Bool, thermalState: ProcessInfo.ThermalState, hour: Int
    public let cloakDoorOpen, spendGuardEnabled, secretTripwireEnabled, securityProfileAllowsCloud: Bool

    public init(
        onBattery: Bool, lowPowerMode: Bool = false, thermalState: ProcessInfo.ThermalState = .nominal, hour: Int,
        cloakDoorOpen: Bool, spendGuardEnabled: Bool, secretTripwireEnabled: Bool, securityProfileAllowsCloud: Bool
    ) {
        self.onBattery = onBattery; self.lowPowerMode = lowPowerMode; self.thermalState = thermalState
        self.hour = ((hour % 24) + 24) % 24; self.cloakDoorOpen = cloakDoorOpen
        self.spendGuardEnabled = spendGuardEnabled; self.secretTripwireEnabled = secretTripwireEnabled
        self.securityProfileAllowsCloud = securityProfileAllowsCloud
    }
}

public enum YukonBlockReason: Equatable, Sendable {
    case disabled, securityProfileBlocked, cloakDoorClosed, spendCapRequired, secretTripwireRequired
    case onBattery, lowPowerMode, highThermal, outsideWindow(start: Int, end: Int)

    public var summary: String {
        switch self {
        case .disabled: "Off"
        case .securityProfileBlocked: "Blocked by Security Profile (choose All modes to run cloud coding agents)."
        case .cloakDoorClosed: "Waiting for CloakDoor localhost gateway to open."
        case .spendCapRequired: "Blocked: turn on Daily spend cap above before unattended Yukon runs."
        case .secretTripwireRequired: "Blocked: turn on Secret Tripwire so API keys cannot leak into submission notes."
        case .onBattery: "Paused on battery. Plug in power to run benchmarks."
        case .lowPowerMode: "Paused in Low Power Mode."
        case .highThermal: "Paused while this Mac is thermally throttled."
        case .outsideWindow(let s, let e): "Waiting for overnight window (\(Self.fmt(s))–\(Self.fmt(e)))."
        }
    }
    private static func fmt(_ h: Int) -> String { let n = ((h % 24) + 24) % 24; return "\(n % 12 == 0 ? 12 : n % 12)\(n >= 12 ? "PM" : "AM")" }
}

public enum YukonRunDecision: Equatable, Sendable { case allow, blocked(YukonBlockReason) }

public struct YukonToolStatus: Equatable, Sendable {
    public let yukonPath: String?, regentsPath: String?
    public init(yukonPath: String? = nil, regentsPath: String? = nil) { self.yukonPath = yukonPath; self.regentsPath = regentsPath }
}

public enum YukonSkillError: Error, LocalizedError, Equatable, Sendable {
    case invalidFrontmatter, downloadFailed(String)
    public var errorDescription: String? {
        switch self {
        case .invalidFrontmatter: "Downloaded file did not contain regents-yukon SKILL.md frontmatter."
        case .downloadFailed(let msg): "Could not install regents-yukon skill: \(msg)"
        }
    }
}

public enum YukonRunner {
    public static func evaluate(config: YukonRunnerConfig, condition: YukonHostCondition) -> YukonRunDecision {
        guard config.enabled else { return .blocked(.disabled) }
        guard condition.securityProfileAllowsCloud else { return .blocked(.securityProfileBlocked) }
        guard condition.cloakDoorOpen else { return .blocked(.cloakDoorClosed) }
        guard condition.spendGuardEnabled else { return .blocked(.spendCapRequired) }
        guard condition.secretTripwireEnabled else { return .blocked(.secretTripwireRequired) }
        if config.pauseOnHighThermal, condition.thermalState == .serious || condition.thermalState == .critical { return .blocked(.highThermal) }
        if config.pauseOnBattery, condition.onBattery { return .blocked(.onBattery) }
        if config.pauseOnBattery, condition.lowPowerMode { return .blocked(.lowPowerMode) }
        if config.overnightOnly, !isWithinWindow(hour: condition.hour, start: config.windowStartHour, end: config.windowEndHour) {
            return .blocked(.outsideWindow(start: config.windowStartHour, end: config.windowEndHour))
        }
        return .allow
    }

    public static func isWithinWindow(hour: Int, start: Int, end: Int) -> Bool {
        let h = ((hour % 24) + 24) % 24, s = ((start % 24) + 24) % 24, e = ((end % 24) + 24) % 24
        guard s != e else { return true }
        return s < e ? (h >= s && h < e) : (h >= s || h < e)
    }

    public static func detectTools(searchDirectories: [URL]? = nil, home: URL = FileManager.default.homeDirectoryForCurrentUser) -> YukonToolStatus {
        let fm = FileManager.default, dirs = searchDirectories ?? LocalToolDetector.defaultSearchDirectories(home: home)
        func find(_ bin: String) -> String? { dirs.map { $0.appending(path: bin).path }.first { fm.isExecutableFile(atPath: $0) } }
        return YukonToolStatus(yukonPath: find("yukon"), regentsPath: find("regents"))
    }

    public static func skillDestinations(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> [URL] {
        let fm = FileManager.default
        var roots = [home.appending(path: ".agents/skills")]
        if fm.fileExists(atPath: home.appending(path: ".claude").path) { roots.append(home.appending(path: ".claude/skills")) }
        return roots.map { $0.appending(path: "regents-yukon/SKILL.md") }
    }

    public static func isSkillInstalled(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> Bool {
        skillDestinations(home: home).contains { FileManager.default.fileExists(atPath: $0.path) }
    }

    public static func writeSkill(_ content: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) throws -> [URL] {
        guard content.contains("name: regents-yukon") else { throw YukonSkillError.invalidFrontmatter }
        let fm = FileManager.default, data = Data(content.utf8)
        let targets = skillDestinations(home: home)
        for dest in targets {
            try fm.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
            let tmp = dest.deletingLastPathComponent().appending(path: ".skill-\(UUID().uuidString).tmp")
            try data.write(to: tmp, options: .atomic)
            if fm.fileExists(atPath: dest.path) { _ = try fm.replaceItemAt(dest, withItemAt: tmp) } else { try fm.moveItem(at: tmp, to: dest) }
        }
        return targets
    }

    public static func installSkill(
        from url: URL = YukonRunnerConfig.skillURL,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        session: URLSession = .shared
    ) async throws -> [URL] {
        var req = URLRequest(url: url); req.setValue("text/markdown", forHTTPHeaderField: "Accept")
        let (data, resp) = try await session.data(for: req)
        guard let http = resp as? HTTPURLResponse, (200..<300).contains(http.statusCode),
              let text = String(data: data, encoding: .utf8) else { throw YukonSkillError.downloadFailed("HTTP error") }
        return try writeSkill(text, home: home)
    }

    public static func launchCommand(config: YukonRunnerConfig, doorPort: UInt16 = 8742, apiKey: String = "<cloak-app-key>") -> String {
        let fleetClause = config.fleetID.isEmpty ? "" : " Log every run via `regents yukon run --fleet \(config.fleetID) --task <task#N> --lens \(config.lens.rawValue)` so dead ends sync to Keyfleet."
        let prompt = "[\(config.lens.title)] \(config.lens.instruction) Follow regents-yukon SKILL.md and edit only benchmark.json editablePaths.\(fleetClause)"
        let escapedPrompt = prompt.replacingOccurrences(of: "'", with: "'\"'\"'")
        return """
        ANTHROPIC_BASE_URL=http://127.0.0.1:\(doorPort) \\
        ANTHROPIC_API_KEY=\(apiKey) \\
        OPENAI_BASE_URL=http://127.0.0.1:\(doorPort)/v1 \\
        OPENAI_API_KEY=\(apiKey) \\
        CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \\
        yukon automining dispatch \(config.benchmark) --agent \(config.agentCLI) --stop-on-promoted --prompt '\(escapedPrompt)'
        """
    }
}
