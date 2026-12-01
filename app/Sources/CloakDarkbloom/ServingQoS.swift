import Foundation

/// Quality-of-Service guardrails and resource caps for Darkbloom Earn (in-use vs.
/// idle compute & unified RAM ceilings, battery, thermal safety, and quiet-hours
/// scheduling) so Cloak protects laptop ergonomics better than a raw background daemon.
public struct ServingQoSPolicy: Codable, Equatable, Sendable {
    /// Pause network serving automatically while running on battery power.
    public var pauseOnBattery: Bool
    /// Pause network serving automatically when macOS reports serious or critical thermal pressure.
    public var pauseOnHighThermal: Bool
    /// Pause network serving during configured quiet hours (local 24-hour clock).
    public var quietHoursEnabled: Bool
    /// Inclusive start hour (0...23) when quiet hours begin (e.g. 9 = 9:00 AM).
    public var quietStartHour: Int
    /// Exclusive end hour (0...23) when quiet hours end (e.g. 18 = 6:00 PM).
    /// Supports overnight wrap-around (e.g. 22 -> 7 pauses 10 PM through 7 AM).
    public var quietEndHour: Int
    /// Max compute share (%) while this Mac is actively in use (`0` = pause network serving while in use).
    public var inUseComputePercent: Int
    /// Max unified RAM (GB) allowed for serving while this Mac is actively in use (`0` = automatic / paused when compute is 0%).
    public var inUseMaxRAMGB: Int
    /// Max compute share (%) when this Mac is idle (25...100).
    public var idleComputePercent: Int
    /// Max unified RAM (GB) allowed for serving when this Mac is idle (`0` = automatic hardware budget).
    public var idleMaxRAMGB: Int
    /// Minutes of keyboard/mouse inactivity before switching from in-use to idle limits (1...120, default 2).
    public var idleAfterMinutes: Int

    public static let `default` = ServingQoSPolicy(
        pauseOnBattery: true,
        pauseOnHighThermal: true,
        quietHoursEnabled: false,
        quietStartHour: 9,
        quietEndHour: 18,
        inUseComputePercent: 0,
        inUseMaxRAMGB: 0,
        idleComputePercent: 100,
        idleMaxRAMGB: 0,
        idleAfterMinutes: 2)

    public init(
        pauseOnBattery: Bool = true,
        pauseOnHighThermal: Bool = true,
        quietHoursEnabled: Bool = false,
        quietStartHour: Int = 9,
        quietEndHour: Int = 18,
        inUseComputePercent: Int = 0,
        inUseMaxRAMGB: Int = 0,
        idleComputePercent: Int = 100,
        idleMaxRAMGB: Int = 0,
        idleAfterMinutes: Int = 2
    ) {
        self.pauseOnBattery = pauseOnBattery
        self.pauseOnHighThermal = pauseOnHighThermal
        self.quietHoursEnabled = quietHoursEnabled
        self.quietStartHour = max(0, min(23, quietStartHour))
        self.quietEndHour = max(0, min(23, quietEndHour))
        self.inUseComputePercent = max(0, min(100, inUseComputePercent))
        self.inUseMaxRAMGB = max(0, inUseMaxRAMGB)
        self.idleComputePercent = max(25, min(100, idleComputePercent))
        self.idleMaxRAMGB = max(0, idleMaxRAMGB)
        self.idleAfterMinutes = max(1, min(120, idleAfterMinutes))
    }

    /// Signature of launch-time CLI flags affected by resource caps so the UI
    /// knows when changing in-use/idle behavior needs a restart of the running service.
    public var launchFlagSignature: String {
        "\(inUseComputePercent > 0)|\(inUseMaxRAMGB)|\(idleAfterMinutes)"
    }
}

/// Live host power, thermal, idle, and local clock state sampled before evaluating `ServingQoSPolicy`.
public struct ServingHostCondition: Equatable, Sendable {
    public enum ThermalLevel: Int, Comparable, Equatable, Sendable {
        case nominal = 0
        case fair = 1
        case serious = 2
        case critical = 3

        public static func < (lhs: Self, rhs: Self) -> Bool {
            lhs.rawValue < rhs.rawValue
        }

        public init(_ state: ProcessInfo.ThermalState) {
            switch state {
            case .nominal: self = .nominal
            case .fair: self = .fair
            case .serious: self = .serious
            case .critical: self = .critical
            @unknown default: self = .nominal
            }
        }
    }

    public var onBattery: Bool
    /// Whether macOS Low Power Mode is currently enabled (`ProcessInfo.isLowPowerModeEnabled`).
    public var lowPowerMode: Bool
    public var thermal: ThermalLevel
    /// Local hour of day (0...23).
    public var hour: Int
    /// Seconds since last keyboard/mouse/trackpad input on this Mac (nil when not sampled).
    public var idleSeconds: Double?
    /// Memory footprint (GB) of the currently selected/serving model (nil when none selected).
    public var selectedModelMemoryGB: Double?

    public init(
        onBattery: Bool,
        lowPowerMode: Bool = false,
        thermal: ThermalLevel,
        hour: Int,
        idleSeconds: Double? = nil,
        selectedModelMemoryGB: Double? = nil
    ) {
        self.onBattery = onBattery
        self.lowPowerMode = lowPowerMode
        self.thermal = thermal
        self.hour = ((hour % 24) + 24) % 24
        self.idleSeconds = idleSeconds
        self.selectedModelMemoryGB = selectedModelMemoryGB
    }
}

/// Deterministic QoS evaluation result.
public enum ServingQoSDecision: Equatable, Sendable {
    case allow
    case pause(reason: PauseReason)

    public enum PauseReason: Equatable, Sendable {
        case onBattery
        case lowPowerMode
        case highThermal
        case quietHours(start: Int, end: Int)
        case exceedsInUseRAMLimit(modelGB: Double, limitGB: Int)

        public var summary: String {
            switch self {
            case .onBattery:
                "Paused on battery — plug in to resume earning."
            case .lowPowerMode:
                "Paused in Low Power Mode — disable Low Power Mode to resume earning."
            case .highThermal:
                "Paused for Mac thermal safety — resumes once cool."
            case .quietHours(let start, let end):
                "Paused during quiet hours (\(Self.formatHour(start))–\(Self.formatHour(end)))."
            case .exceedsInUseRAMLimit(let modelGB, let limitGB):
                "Paused while Mac is in use — model (\(modelGB.formatted(.number.precision(.fractionLength(1)))) GB) exceeds your \(limitGB) GB active RAM cap; resumes when idle."
            }
        }

        private static func formatHour(_ h: Int) -> String {
            let normalized = ((h % 24) + 24) % 24
            let suffix = normalized >= 12 ? "PM" : "AM"
            let display = normalized % 12 == 0 ? 12 : normalized % 12
            return "\(display)\(suffix)"
        }
    }
}

/// Pure QoS evaluator, resource-cap resolver, Earn-to-Spend translator, and pluggable Serving Network catalog.
public enum ServingQoS {
    /// Highest configurable unified RAM ceiling (GB) for Darkbloom on a Mac with `totalRAMGB`,
    /// always leaving macOS headroom (e.g. 44 GB on 48 GB Mac, 28 GB on 32 GB Mac, 12 GB on 16 GB Mac).
    public static func maxConfigurableRAMGB(totalRAMGB: Int) -> Int {
        let clampedTotal = max(8, totalRAMGB)
        let reserve = max(4, clampedTotal / 12)
        return max(4, clampedTotal - reserve)
    }

    /// Sensible default idle RAM ceiling (GB) displayed when the user hasn't picked a custom cap yet.
    public static func defaultIdleMaxRAMGB(totalRAMGB: Int) -> Int {
        let cap = maxConfigurableRAMGB(totalRAMGB: totalRAMGB)
        let comfortable = max(4, totalRAMGB - max(8, totalRAMGB / 6))
        return max(4, min(cap, (comfortable / 2) * 2))
    }

    /// Sensible default in-use RAM ceiling (GB) when the user opts into serving while actively working.
    public static func defaultInUseMaxRAMGB(totalRAMGB: Int) -> Int {
        let cap = defaultIdleMaxRAMGB(totalRAMGB: totalRAMGB)
        let raw = max(4, min(cap, totalRAMGB / 3))
        return max(4, (raw / 2) * 2)
    }

    /// Effective model RAM budget (GB) taking both Darkbloom's hardware budget beside Cloak
    /// and the user's configured idle RAM ceiling into account.
    public static func effectiveIdleRAMBudgetGB(policy: ServingQoSPolicy, hardwareRoomGB: Double) -> Double {
        guard policy.idleMaxRAMGB > 0 else { return hardwareRoomGB }
        return min(hardwareRoomGB, Double(policy.idleMaxRAMGB))
    }

    /// Whether Darkbloom should keep serving the network while the user is actively using this Mac
    /// (`--no-me-first`) versus pausing network jobs until idle (`--me-first`).
    public static func shouldServeWhileInUse(policy: ServingQoSPolicy, modelMemoryGB: Double?) -> Bool {
        guard policy.inUseComputePercent > 0 else { return false }
        if policy.inUseMaxRAMGB > 0, let modelMemoryGB, modelMemoryGB > Double(policy.inUseMaxRAMGB) {
            return false
        }
        return true
    }

    /// Whether `condition` indicates the Mac has been idle at least `policy.idleAfterMinutes`.
    public static func isMacIdle(policy: ServingQoSPolicy, condition: ServingHostCondition) -> Bool? {
        guard let idleSeconds = condition.idleSeconds else { return nil }
        return idleSeconds >= Double(policy.idleAfterMinutes * 60)
    }

    public static func evaluate(
        policy: ServingQoSPolicy,
        condition: ServingHostCondition
    ) -> ServingQoSDecision {
        if policy.pauseOnHighThermal, condition.thermal >= .serious {
            return .pause(reason: .highThermal)
        }
        if policy.pauseOnBattery, condition.onBattery {
            return .pause(reason: .onBattery)
        }
        if policy.pauseOnBattery, condition.lowPowerMode {
            return .pause(reason: .lowPowerMode)
        }
        if policy.quietHoursEnabled, isInQuietHours(hour: condition.hour, start: policy.quietStartHour, end: policy.quietEndHour) {
            return .pause(reason: .quietHours(start: policy.quietStartHour, end: policy.quietEndHour))
        }
        if policy.inUseComputePercent > 0,
            policy.inUseMaxRAMGB > 0,
            isMacIdle(policy: policy, condition: condition) == false,
            let modelGB = condition.selectedModelMemoryGB,
            modelGB > Double(policy.inUseMaxRAMGB)
        {
            return .pause(reason: .exceedsInUseRAMLimit(modelGB: modelGB, limitGB: policy.inUseMaxRAMGB))
        }
        return .allow
    }

    /// Next strictly-future quiet-hours transition timestamp (`quietStartHour:00` or
    /// `quietEndHour:00`), or `nil` when quiet hours are disabled or empty.
    public static func nextQuietHoursBoundary(
        policy: ServingQoSPolicy,
        after now: Date,
        calendar: Calendar = .current
    ) -> Date? {
        guard policy.quietHoursEnabled else { return nil }
        let start = ((policy.quietStartHour % 24) + 24) % 24
        let end = ((policy.quietEndHour % 24) + 24) % 24
        guard start != end else { return nil }
        let candidates = [start, end].compactMap { boundaryHour in
            calendar.nextDate(
                after: now,
                matching: DateComponents(hour: boundaryHour, minute: 0, second: 0),
                matchingPolicy: .nextTime
            )
        }
        return candidates.min()
    }

    /// Computes the next scheduled re-evaluation delay (seconds) needed purely for
    /// time-based guardrails (quiet-hours boundaries and opt-in active-RAM idle checks).
    /// Returns `nil` when all active guardrails are purely OS-event-driven (the default
    /// policy), guaranteeing zero periodic timer wakeups when idle or on battery.
    public static func nextScheduledEvaluationDelay(
        policy: ServingQoSPolicy,
        condition: ServingHostCondition,
        now: Date = .now,
        calendar: Calendar = .current
    ) -> TimeInterval? {
        var delays: [TimeInterval] = []
        if let boundary = nextQuietHoursBoundary(policy: policy, after: now, calendar: calendar) {
            delays.append(max(1.0, boundary.timeIntervalSince(now) + 1.0))
        }
        // Only schedule an idle-transition check when the opt-in active RAM cap actually
        // constrains the active model AND we are not already paused by a power/thermal/quiet gate.
        let blockedByNonIdleGate: Bool = {
            if policy.pauseOnHighThermal, condition.thermal >= .serious { return true }
            if policy.pauseOnBattery, condition.onBattery || condition.lowPowerMode { return true }
            if policy.quietHoursEnabled,
                isInQuietHours(hour: condition.hour, start: policy.quietStartHour, end: policy.quietEndHour)
            {
                return true
            }
            return false
        }()
        if !blockedByNonIdleGate,
            policy.inUseComputePercent > 0,
            policy.inUseMaxRAMGB > 0,
            let modelGB = condition.selectedModelMemoryGB,
            modelGB > Double(policy.inUseMaxRAMGB),
            let idleSeconds = condition.idleSeconds
        {
            let threshold = Double(policy.idleAfterMinutes * 60)
            if idleSeconds < threshold {
                // Sleep until the earliest moment the Mac could become idle.
                delays.append(max(5.0, (threshold - idleSeconds) + 1.0))
            } else {
                // Serving an oversized model on AC while idle: relax to a 30s check.
                delays.append(30.0)
            }
        }
        return delays.min()
    }

    public static func isInQuietHours(hour: Int, start: Int, end: Int) -> Bool {
        let h = ((hour % 24) + 24) % 24
        let s = ((start % 24) + 24) % 24
        let e = ((end % 24) + 24) % 24
        guard s != e else { return false }
        if s < e {
            return h >= s && h < e
        } else {
            // Overnight wrap-around (e.g. 22:00 -> 07:00)
            return h >= s || h < e
        }
    }

    /// Translates micro-USD serving earnings into an intuitive Private Cloud / coding-prompt
    /// equivalent (~$0.005 / 5,000 micro-USD per average private coding turn).
    public static func equivalentPrivatePrompts(microUSD: UInt64) -> Int {
        guard microUSD > 0 else { return 0 }
        return Int(microUSD / 5_000)
    }

    /// Human-readable "Earn -> Spend" caption for the Serving earnings card.
    public static func earnToSpendCaption(microUSD: UInt64) -> String? {
        let prompts = equivalentPrivatePrompts(microUSD: microUSD)
        guard prompts >= 1 else { return nil }
        return prompts == 1
            ? "Offsets ~1 private cloud coding prompt"
            : "Offsets ~\(prompts.formatted()) private cloud coding prompts"
    }
}

/// Pluggable Serving Network catalog preparing Cloak's Serving tab for multi-network
/// selection (`Darkbloom` active today; `Antseed` Mac Colony & `Gonka` under evaluation).
public struct ServingNetworkDescriptor: Identifiable, Equatable, Sendable {
    public enum Status: String, Equatable, Sendable {
        case active = "Active"
        case evaluating = "Researching"
    }

    public let id: String
    public let name: String
    public let settlement: String
    public let status: Status
    public let summary: String

    public static let catalog: [ServingNetworkDescriptor] = [
        ServingNetworkDescriptor(
            id: "darkbloom",
            name: "Darkbloom",
            settlement: "Account balance · console.darkbloom.dev",
            status: .active,
            summary: "Native Swift/MLX serving on macOS 27+ with local-first priority and idle-only network routing."),
        ServingNetworkDescriptor(
            id: "antseed",
            name: "Antseed (Mac Colony)",
            settlement: "USDC on Base + $ANTS",
            status: .evaluating,
            summary: "P2P inference marketplace with Base USDC payment channels and Mac Colony workload pooling."),
        ServingNetworkDescriptor(
            id: "gonka",
            name: "Gonka",
            settlement: "Network rewards (DePIN)",
            status: .evaluating,
            summary: "Decentralized verifiable AI compute protocol with emerging Apple Silicon node support."),
    ]
}
