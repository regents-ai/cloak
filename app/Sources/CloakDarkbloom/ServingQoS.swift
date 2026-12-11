import Foundation

private func mod24(_ h: Int) -> Int { ((h % 24) + 24) % 24 }

public struct ServingQoSPolicy: Codable, Equatable, Sendable {
    public var pauseOnBattery, pauseOnHighThermal, quietHoursEnabled: Bool
    public var quietStartHour, quietEndHour, inUseComputePercent, inUseMaxRAMGB, idleComputePercent, idleMaxRAMGB, idleAfterMinutes: Int
    public static let `default` = ServingQoSPolicy()

    public init(
        pauseOnBattery: Bool = true, pauseOnHighThermal: Bool = true, quietHoursEnabled: Bool = false,
        quietStartHour: Int = 9, quietEndHour: Int = 18, inUseComputePercent: Int = 0, inUseMaxRAMGB: Int = 0,
        idleComputePercent: Int = 100, idleMaxRAMGB: Int = 0, idleAfterMinutes: Int = 2
    ) {
        self.pauseOnBattery = pauseOnBattery; self.pauseOnHighThermal = pauseOnHighThermal; self.quietHoursEnabled = quietHoursEnabled
        self.quietStartHour = max(0, min(23, quietStartHour)); self.quietEndHour = max(0, min(23, quietEndHour))
        self.inUseComputePercent = max(0, min(100, inUseComputePercent)); self.inUseMaxRAMGB = max(0, inUseMaxRAMGB)
        self.idleComputePercent = max(25, min(100, idleComputePercent)); self.idleMaxRAMGB = max(0, idleMaxRAMGB)
        self.idleAfterMinutes = max(1, min(120, idleAfterMinutes))
    }

    public func launchFlagSignature(supportsComputeCap: Bool) -> String {
        supportsComputeCap ? "\(inUseComputePercent > 0)|\(inUseComputePercent)|\(idleComputePercent)|\(inUseMaxRAMGB)|\(idleAfterMinutes)" : "\(inUseComputePercent > 0)|\(inUseMaxRAMGB)|\(idleAfterMinutes)"
    }
    public var launchFlagSignature: String { launchFlagSignature(supportsComputeCap: false) }
}

public struct ServingHostCondition: Equatable, Sendable {
    public enum ThermalLevel: Int, Comparable, Equatable, Sendable {
        case nominal = 0, fair = 1, serious = 2, critical = 3
        public static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }
        public init(_ state: ProcessInfo.ThermalState) {
            switch state {
            case .nominal: self = .nominal; case .fair: self = .fair; case .serious: self = .serious; case .critical: self = .critical
            @unknown default: self = .nominal
            }
        }
    }

    public var onBattery, lowPowerMode: Bool; public var thermal: ThermalLevel; public var hour: Int
    public var idleSeconds, selectedModelMemoryGB: Double?

    public init(onBattery: Bool, lowPowerMode: Bool = false, thermal: ThermalLevel, hour: Int, idleSeconds: Double? = nil, selectedModelMemoryGB: Double? = nil) {
        self.onBattery = onBattery; self.lowPowerMode = lowPowerMode; self.thermal = thermal
        self.hour = mod24(hour); self.idleSeconds = idleSeconds; self.selectedModelMemoryGB = selectedModelMemoryGB
    }
}

public enum ServingQoSDecision: Equatable, Sendable {
    case allow, pause(reason: PauseReason)

    public enum PauseReason: Equatable, Sendable {
        case onBattery, lowPowerMode, highThermal, quietHours(start: Int, end: Int), exceedsInUseRAMLimit(modelGB: Double, limitGB: Int)

        public var summary: String {
            switch self {
            case .onBattery: "Paused on battery. Plug in to keep earning."
            case .lowPowerMode: "Paused in Low Power Mode. Turn it off to keep earning."
            case .highThermal: "Paused while this Mac is hot. Resumes when it cools."
            case .quietHours(let s, let e): "Paused during quiet hours (\(Self.formatHour(s))–\(Self.formatHour(e)))."
            case .exceedsInUseRAMLimit(let m, let l): "Paused while you use this Mac: the model needs \(m.formatted(.number.precision(.fractionLength(1)))) GB, over your \(l) GB limit. Resumes when idle."
            }
        }
        private static func formatHour(_ h: Int) -> String { let n = mod24(h); return "\(n % 12 == 0 ? 12 : n % 12)\(n >= 12 ? "PM" : "AM")" }
    }
}

public enum ServingQoS {
    public static func maxConfigurableRAMGB(totalRAMGB: Int) -> Int { let c = max(8, totalRAMGB); return max(4, c - max(4, c / 12)) }
    public static func defaultIdleMaxRAMGB(totalRAMGB: Int) -> Int { max(4, min(maxConfigurableRAMGB(totalRAMGB: totalRAMGB), (max(4, totalRAMGB - max(8, totalRAMGB / 6)) / 2) * 2)) }
    public static func defaultInUseMaxRAMGB(totalRAMGB: Int) -> Int { max(4, (max(4, min(defaultIdleMaxRAMGB(totalRAMGB: totalRAMGB), totalRAMGB / 3)) / 2) * 2) }
    public static func effectiveIdleRAMBudgetGB(policy: ServingQoSPolicy, hardwareRoomGB: Double) -> Double { policy.idleMaxRAMGB > 0 ? min(hardwareRoomGB, Double(policy.idleMaxRAMGB)) : hardwareRoomGB }
    public static func shouldServeWhileInUse(policy: ServingQoSPolicy, modelMemoryGB: Double?) -> Bool {
        policy.inUseComputePercent > 0 && !(policy.inUseMaxRAMGB > 0 && modelMemoryGB.map { $0 > Double(policy.inUseMaxRAMGB) } == true)
    }
    public static func isMacIdle(policy: ServingQoSPolicy, condition: ServingHostCondition) -> Bool? { condition.idleSeconds.map { $0 >= Double(policy.idleAfterMinutes * 60) } }

    private static func nonIdlePauseReason(policy: ServingQoSPolicy, condition: ServingHostCondition) -> ServingQoSDecision.PauseReason? {
        if policy.pauseOnHighThermal, condition.thermal >= .serious { return .highThermal }
        if policy.pauseOnBattery, condition.onBattery { return .onBattery }
        if policy.pauseOnBattery, condition.lowPowerMode { return .lowPowerMode }
        if policy.quietHoursEnabled, isInQuietHours(hour: condition.hour, start: policy.quietStartHour, end: policy.quietEndHour) { return .quietHours(start: policy.quietStartHour, end: policy.quietEndHour) }
        return nil
    }

    public static func evaluate(policy: ServingQoSPolicy, condition: ServingHostCondition) -> ServingQoSDecision {
        if let reason = nonIdlePauseReason(policy: policy, condition: condition) { return .pause(reason: reason) }
        if policy.inUseComputePercent > 0, policy.inUseMaxRAMGB > 0, isMacIdle(policy: policy, condition: condition) == false,
           let m = condition.selectedModelMemoryGB, m > Double(policy.inUseMaxRAMGB) { return .pause(reason: .exceedsInUseRAMLimit(modelGB: m, limitGB: policy.inUseMaxRAMGB)) }
        return .allow
    }

    public static func nextQuietHoursBoundary(policy: ServingQoSPolicy, after now: Date, calendar: Calendar = .current) -> Date? {
        let s = mod24(policy.quietStartHour), e = mod24(policy.quietEndHour)
        guard policy.quietHoursEnabled, s != e else { return nil }
        return [s, e].compactMap { calendar.nextDate(after: now, matching: DateComponents(hour: $0, minute: 0, second: 0), matchingPolicy: .nextTime) }.min()
    }

    public static func nextScheduledEvaluationDelay(policy: ServingQoSPolicy, condition: ServingHostCondition, now: Date = .now, calendar: Calendar = .current) -> TimeInterval? {
        var delays: [TimeInterval] = []
        if let b = nextQuietHoursBoundary(policy: policy, after: now, calendar: calendar) { delays.append(max(1.0, b.timeIntervalSince(now) + 1.0)) }
        if nonIdlePauseReason(policy: policy, condition: condition) == nil, policy.inUseComputePercent > 0, policy.inUseMaxRAMGB > 0,
           let m = condition.selectedModelMemoryGB, m > Double(policy.inUseMaxRAMGB), let idle = condition.idleSeconds {
            let threshold = Double(policy.idleAfterMinutes * 60)
            delays.append(idle < threshold ? max(5.0, (threshold - idle) + 1.0) : 30.0)
        }
        return delays.min()
    }

    public static func isInQuietHours(hour: Int, start: Int, end: Int) -> Bool {
        let h = mod24(hour), s = mod24(start), e = mod24(end); guard s != e else { return false }
        return s < e ? (h >= s && h < e) : (h >= s || h < e)
    }

    public static func equivalentPrivatePrompts(microUSD: UInt64) -> Int { microUSD > 0 ? Int(microUSD / 5_000) : 0 }
    public static func earnToSpendCaption(microUSD: UInt64) -> String? {
        let p = equivalentPrivatePrompts(microUSD: microUSD); guard p >= 1 else { return nil }
        return p == 1 ? "Pays for about 1 Private Cloud prompt" : "Pays for about \(p.formatted()) Private Cloud prompts"
    }
}

public struct ServingNetworkDescriptor: Identifiable, Equatable, Sendable {
    public enum Status: String, Equatable, Sendable { case active = "Active", evaluating = "Researching" }
    public let id, name, settlement: String; public let status: Status; public let summary: String; public let depositsToPrivateFunds: Bool

    public static let catalog: [ServingNetworkDescriptor] = [
        .init(id: "darkbloom", name: "Darkbloom", settlement: "Account balance · console.darkbloom.dev", status: .active, summary: "Serves models from this Mac while it is idle. Your own apps come first.", depositsToPrivateFunds: true),
        .init(id: "antseed", name: "Antseed", settlement: "USDC on Base · ANTS", status: .active, summary: "A peer-to-peer market for AI inference. Open it from the Antseed tab.", depositsToPrivateFunds: false),
        .init(id: "gonka", name: "Gonka", settlement: "Network rewards (DePIN)", status: .evaluating, summary: "A shared AI compute network. Support for Macs is early.", depositsToPrivateFunds: false),
    ]
}
