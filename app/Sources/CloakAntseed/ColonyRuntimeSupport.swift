import CloakControl
import CloakFFI
import CryptoKit
import Foundation
#if canImport(AppKit)
import AppKit
#endif
#if canImport(CFNetwork)
import CFNetwork
#endif
#if canImport(Darwin)
import Darwin
#endif
#if canImport(IOKit)
import IOKit.ps
#endif

// MARK: - Wave 1: Exact-Effect ApprovalBindingV3 Preflight & Execution-Time Revalidation

/// Shared exact-effect approval helper for Antseed value-moving actions and Colony payout links.
public enum AntseedApprovalPreflight {
    public static func canonicalArgsDigest(_ arguments: [String: String]) -> String {
        let data = (try? JSONSerialization.data(
            withJSONObject: arguments,
            options: [.sortedKeys, .withoutEscapingSlashes]
        )) ?? Data("{}".utf8)
        let digest = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        return "sha256:\(digest)"
    }

    public static func stage(for action: AntseedAction) -> ApprovalStage {
        switch action {
        case .sellerRegister: .finalPublish
        case .authorizeSelf, .buyerWithdraw, .stake, .extend, .maxLock, .claimRewards, .withdraw: .claimOrFund
        case .withdrawPreview, .repairVerifier: .execute
        }
    }

    public static func makeBinding(
        opId: String,
        stage: ApprovalStage,
        destination: String,
        arguments: [String: String],
        maxCostMicroUSD: UInt64 = 0,
        currency: String = "USDC",
        policyEpoch: UInt64,
        postureHash: String,
        ttlSeconds: TimeInterval = 300,
        now: Date = .now
    ) -> ApprovalBindingV3 {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        let expiry = formatter.string(from: now.addingTimeInterval(max(30, ttlSeconds)))
        let nonceBytes = (0..<16).map { _ in UInt8.random(in: 0...255) }
        let nonce = nonceBytes.map { String(format: "%02x", $0) }.joined()
        return ApprovalBindingV3(
            schemaVersion: 3,
            approvalId: UUID(),
            operationKind: opId,
            stage: stage,
            destination: destination.trimmingCharacters(in: .whitespacesAndNewlines),
            artifactOrArgsSha256: canonicalArgsDigest(arguments),
            maxCostMicroUsd: maxCostMicroUSD,
            currency: currency,
            expiresAtRfc3339: expiry,
            policyEpoch: policyEpoch,
            postureHash: postureHash,
            challengeNonce: nonce,
            approvingPrincipalId: UUID(),
            approvingDeviceId: "local-macos-owner"
        )
    }

    /// Revalidates an approved binding immediately before execution (signing / CLI dispatch).
    /// Returns `nil` when valid, or an actionable error message explaining what drifted.
    public static func revalidateBeforeExecution(
        _ binding: ApprovalBindingV3,
        expectedStage: ApprovalStage,
        liveDestination: String,
        liveArguments: [String: String],
        livePolicyEpoch: UInt64,
        livePostureHash: String,
        now: Date = .now
    ) -> String? {
        guard binding.schemaVersion == 3 else {
            return "Unsupported approval binding schema v\(binding.schemaVersion)."
        }
        guard binding.stage == expectedStage else {
            return "Approval stage mismatch (\(binding.stage.rawValue) cannot authorize \(expectedStage.rawValue))."
        }
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        guard let expiry = formatter.date(from: binding.expiresAtRfc3339), now < expiry else {
            return "Approval expired before execution. Review and authorize again."
        }
        guard binding.destination == liveDestination.trimmingCharacters(in: .whitespacesAndNewlines) else {
            return "Target destination changed after owner approval. Re-approve before continuing."
        }
        guard binding.artifactOrArgsSha256 == canonicalArgsDigest(liveArguments) else {
            return "Action parameters changed after owner approval. Re-approve before continuing."
        }
        guard livePolicyEpoch > 0, livePostureHash.hasPrefix("sha256:"), livePostureHash.count == 71 else {
            return "Authoritative Rust policy posture hash unavailable. Refresh Cloak policy state and approve again."
        }
        guard binding.policyEpoch == livePolicyEpoch, binding.postureHash == livePostureHash else {
            return "Security posture changed after owner approval. Check Settings and approve again."
        }
        return nil
    }
}

// MARK: - Wave 2: Dynamic Model-Sized MemoryGovernor Leases

public enum ColonyMemorySizing {
    public static let minLeaseBytes: UInt64 = 2 * 1_073_741_824
    public static let defaultLeaseBytes: UInt64 = 4 * 1_073_741_824
    /// Overhead reservation when serving a Cloak-managed `mlx-serve` model whose weights
    /// are already governed in `MemoryGovernor`'s `LocalChat` slot (prevents double-counting).
    public static let managedWorkerOverheadBytes: UInt64 = 256 * 1_048_576

    /// Computes unified-memory reservation size (in bytes) for MemoryGovernor work leases.
    /// Prefers measured weight bytes (+25% KV headroom) when known; otherwise maps Colony model tiers.
    public static func estimatedLeaseBytes(
        service: String,
        pin: String,
        modelName: String,
        knownWeightBytes: UInt64? = nil,
        managedByCloak: Bool = false
    ) -> UInt64 {
        if managedByCloak { return managedWorkerOverheadBytes }
        if let weights = knownWeightBytes, weights > 0 {
            let headroom = weights / 4
            let (total, overflow) = weights.addingReportingOverflow(headroom)
            return max(minLeaseBytes, overflow ? UInt64.max : total)
        }
        let haystack = "\(service) \(pin) \(modelName)".lowercased()
        let tiers: [(keys: [String], gib: UInt64)] = [
            (["glm-5.3", "glm-4", "110g", "120b"], 120),
            (["70b", "72b", "65b"], 48),
            (["27b", "30b", "32b", "35b"], 24),
            (["14b", "12b"], 14),
            (["8b", "9b", "7b"], 10),
            (["2b", "3b", "4b"], 4),
        ]
        guard let matched = tiers.first(where: { tier in tier.keys.contains { haystack.contains($0) } }) else {
            return defaultLeaseBytes
        }
        return max(minLeaseBytes, matched.gib * 1_073_741_824)
    }

    static func writeOwnerOnly(_ data: Data, to url: URL) {
        let dir = url.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
        try? data.write(to: url, options: [.atomic])
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }

    public static func formattedGiB(_ bytes: UInt64) -> String {
        let gib = Double(bytes) / 1_073_741_824.0
        if gib.rounded() == gib { return "\(Int(gib)) GiB" }
        return String(format: "%.1f GiB", gib)
    }
}

// MARK: - Wave 2: External AntseedColony.app Collision & VPN/Proxy Diagnostics

public struct ColonyExternalAppStatus: Equatable, Sendable {
    public var isRunning: Bool
    public var matchedProcesses: [String]

    public init(isRunning: Bool = false, matchedProcesses: [String] = []) {
        self.isRunning = isRunning
        self.matchedProcesses = matchedProcesses
    }

    public var collisionNotice: String? {
        guard isRunning else { return nil }
        let names = matchedProcesses.isEmpty ? "AntseedColony.app" : matchedProcesses.joined(separator: ", ")
        return "External Colony worker detected (\(names)). Quit it from the menu bar before starting Cloak’s built-in "
            + "worker so both do not drop in and out of the pool or collide on unified memory."
    }
}

public struct ColonyNetworkConflictStatus: Equatable, Sendable {
    public var vpnOrTunnelActive: Bool
    public var systemProxyEnabled: Bool
    public var tunnelInterfaces: [String]

    public init(vpnOrTunnelActive: Bool = false, systemProxyEnabled: Bool = false, tunnelInterfaces: [String] = []) {
        self.vpnOrTunnelActive = vpnOrTunnelActive
        self.systemProxyEnabled = systemProxyEnabled
        self.tunnelInterfaces = tunnelInterfaces
    }

    public var hasPotentialConflict: Bool { vpnOrTunnelActive || systemProxyEnabled }

    public var diagnosticHint: String? {
        guard hasPotentialConflict else { return nil }
        var parts: [String] = []
        if vpnOrTunnelActive {
            let ifaces = tunnelInterfaces.isEmpty ? "VPN tunnel" : "VPN/tunnel (\(tunnelInterfaces.prefix(3).joined(separator: ", ")))"
            parts.append(ifaces)
        }
        if systemProxyEnabled { parts.append("system HTTP/SOCKS proxy") }
        return "Active \(parts.joined(separator: " and ")) detected. If connecting to the pool stalls, "
            + "pause VPN, proxy, or firewall apps and retry."
    }
}

public enum ColonyEnvironmentDiagnostics {
    private static let externalColonyTokens = [
        "antseedcolony",
        "antseed colony",
        "antseedmacworker",
        "antseed-pool-worker",
        "com.antseed.colony",
    ]

    /// Detects running external `AntseedColony.app` / `AntseedMacWorker` processes using Darwin APIs (zero shell exec).
    @MainActor
    public static func detectExternalColony() -> ColonyExternalAppStatus {
        var found: [String] = []
        #if canImport(AppKit)
        for app in NSWorkspace.shared.runningApplications {
            let bundle = (app.bundleIdentifier ?? "").lowercased()
            let name = (app.localizedName ?? "").lowercased()
            let exec = (app.executableURL?.lastPathComponent ?? "").lowercased()
            if externalColonyTokens.contains(where: { bundle.contains($0) || name.contains($0) || exec.contains($0) }) {
                let label = app.localizedName ?? app.executableURL?.lastPathComponent ?? app.bundleIdentifier ?? "AntseedColony"
                if !found.contains(label) { found.append(label) }
            }
        }
        #endif
        #if canImport(Darwin)
        for procName in runningBSDProcessNames() {
            let lower = procName.lowercased()
            if externalColonyTokens.contains(where: { lower.contains($0) }) && !found.contains(procName) {
                found.append(procName)
            }
        }
        #endif
        return ColonyExternalAppStatus(isRunning: !found.isEmpty, matchedProcesses: found)
    }

    #if canImport(Darwin)
    private static func runningBSDProcessNames() -> [String] {
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_ALL, 0]
        var size = 0
        guard sysctl(&mib, 3, nil, &size, nil, 0) == 0, size > 0 else { return [] }
        let count = size / MemoryLayout<kinfo_proc>.stride + 16
        var procs = Array(repeating: kinfo_proc(), count: count)
        var actualSize = count * MemoryLayout<kinfo_proc>.stride
        guard sysctl(&mib, 3, &procs, &actualSize, nil, 0) == 0 else { return [] }
        let actualCount = min(count, actualSize / MemoryLayout<kinfo_proc>.stride)
        var names: [String] = []
        for i in 0..<actualCount {
            let comm = procs[i].kp_proc.p_comm
            let name = withUnsafeBytes(of: comm) { raw -> String in
                let bytes = raw.prefix { $0 != 0 }
                return String(decoding: bytes, as: UTF8.self)
            }
            if !name.isEmpty { names.append(name) }
        }
        return names
    }
    #endif

    /// Detects active VPN/tunnel interfaces (with non-link-local addresses) and system proxies.
    public static func detectNetworkConflicts() -> ColonyNetworkConflictStatus {
        var tunnels: [String] = []
        #if canImport(Darwin)
        var ifaddrPtr: UnsafeMutablePointer<ifaddrs>?
        if getifaddrs(&ifaddrPtr) == 0, let first = ifaddrPtr {
            defer { freeifaddrs(first) }
            var cur: UnsafeMutablePointer<ifaddrs>? = first
            while let ptr = cur {
                defer { cur = ptr.pointee.ifa_next }
                let flags = Int32(ptr.pointee.ifa_flags)
                guard (flags & IFF_UP) != 0, (flags & IFF_RUNNING) != 0, (flags & IFF_LOOPBACK) == 0,
                      let addr = ptr.pointee.ifa_addr else { continue }
                let iface = String(cString: ptr.pointee.ifa_name)
                guard iface.hasPrefix("utun") || iface.hasPrefix("ipsec") || iface.hasPrefix("ppp") else { continue }
                let family = Int32(addr.pointee.sa_family)
                if formatNonLinkLocalIP(addr: addr, family: family) != nil, !tunnels.contains(iface) {
                    tunnels.append(iface)
                }
            }
        }
        #endif
        var proxyEnabled = false
        #if canImport(CFNetwork)
        if let settings = CFNetworkCopySystemProxySettings()?.takeRetainedValue() as? [String: Any] {
            let http = (settings["HTTPEnable"] as? Int) == 1
            let https = (settings["HTTPSEnable"] as? Int) == 1
            let socks = (settings["SOCKSEnable"] as? Int) == 1
            proxyEnabled = http || https || socks
        }
        #endif
        return ColonyNetworkConflictStatus(
            vpnOrTunnelActive: !tunnels.isEmpty,
            systemProxyEnabled: proxyEnabled,
            tunnelInterfaces: tunnels.sorted()
        )
    }

    #if canImport(Darwin)
    private static func formatNonLinkLocalIP(addr: UnsafeMutablePointer<sockaddr>, family: Int32) -> String? {
        let maxLen = family == AF_INET ? Int(INET_ADDRSTRLEN) : (family == AF_INET6 ? Int(INET6_ADDRSTRLEN) : 0)
        guard maxLen > 0 else { return nil }
        var buf = [CChar](repeating: 0, count: maxLen)
        let ok: Bool = if family == AF_INET {
            addr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) {
                var a = $0.pointee.sin_addr
                return inet_ntop(AF_INET, &a, &buf, socklen_t(maxLen)) != nil
            }
        } else {
            addr.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) {
                var a = $0.pointee.sin6_addr
                return inet_ntop(AF_INET6, &a, &buf, socklen_t(maxLen)) != nil
            }
        }
        guard ok else { return nil }
        let s = String(decoding: buf.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self).lowercased()
        return (s.hasPrefix("169.254.") || s.hasPrefix("fe80:")) ? nil : s
    }
    #endif

    /// Reads an optional external `activity.log` safely (rejecting symlinks and bounding to 64 KiB).
    public static func readBoundedExternalLog(at url: URL, maxBytes: Int = 65_536) -> String? {
        var st = stat()
        guard lstat(url.path, &st) == 0,
              (st.st_mode & S_IFMT) == S_IFREG,
              st.st_uid == getuid(),
              let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        let fileSize = UInt64(max(0, st.st_size))
        if fileSize > UInt64(maxBytes) {
            try? handle.seek(toOffset: fileSize - UInt64(maxBytes))
        }
        guard let data = try? handle.readToEnd(), !data.isEmpty else { return nil }
        return String(decoding: data, as: UTF8.self)
    }

    public static var defaultExternalColonyLogURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appending(path: "Library/Application Support/AntseedColonyFree/activity.log")
    }

    /// Scrubs private pool URLs, wallet addresses, private keys, payout codes, and Cloak FFI secrets.
    public static func scrubText(_ raw: String) -> String {
        var text = raw
        text = text.replacing(#/wss?:\/\/[^\s"'<>]+/#, with: "[REDACTED_POOL_URL]")
        text = text.replacing(#/https?:\/\/[^\s"'<>]*sslip\.io[^\s"'<>]*/#, with: "[REDACTED_PRIVATE_URL]")
        text = text.replacing(#/antseed-link:[A-Za-z0-9_\-+=]+/#, with: "antseed-link:[REDACTED]")
        text = text.replacing(#/0x[A-Fa-f0-9]{64}/#, with: "0x[REDACTED_HEX64]")
        text = text.replacing(#/0x[A-Fa-f0-9]{40}/#, with: "0x[REDACTED_ADDR]")
        text = text.replacing(#/MAL1-[A-Za-z0-9_\-]+/#, with: "[REDACTED_INVITE]")
        text = text.replacing(#/(?i)(bearer\s+)[A-Za-z0-9._\-]{12,}/#, with: "$1[REDACTED_TOKEN]")

        if let payload = try? JSONSerialization.data(withJSONObject: ["raw": text]),
           let jsonStr = String(data: payload, encoding: .utf8),
           let out = try? CloakFFI.invokeRawJSONData("diagnostics.redact_text", rawParamsJSON: jsonStr),
           let obj = try? JSONSerialization.jsonObject(with: out) as? [String: Any],
           let redacted = obj["redacted"] as? String {
            return redacted
        }
        return text
    }

    @MainActor
    public static func buildScrubbedDiagnosticReport(
        worker: ColonyWorker,
        externalLogURL: URL? = defaultExternalColonyLogURL
    ) -> String {
        let hc = worker.hostConditions
        let ext = worker.externalColony.isRunning
            ? "YES (\(worker.externalColony.matchedProcesses.joined(separator: ", ")))"
            : "no"
        let svc = worker.plan.trimmedService.isEmpty ? "(unset)" : worker.plan.trimmedService
        var lines = [
            "=== Regents Cloak · Antseed Colony Diagnostics (Scrubbed) ===",
            "Timestamp: \(ISO8601DateFormatter().string(from: .now))",
            "Phase: \(worker.phase) · Chain: \(worker.plan.chain.rawValue) · Service: \(svc)",
            "Free requests/hr: \(worker.plan.freePerHour)",
            "External Colony app running: \(ext)",
            "VPN/Proxy conflict hint: \(worker.networkConflicts.diagnosticHint ?? "none detected")",
            "Host: battery=\(hc.onBattery) lowPower=\(hc.lowPowerMode) "
                + "thermalHigh=\(hc.thermalSeriousOrCritical) ramOK=\(hc.ramHeadroomSufficient)",
        ]
        if let lease = worker.activeLeaseBytes { lines.append("Active MemoryGovernor lease: \(ColonyMemorySizing.formattedGiB(lease))") }
        if let prot = worker.protection { lines.append("Protection: \(prot.summary)") }
        if let verdict = worker.poolCodeVerdict { lines.append("Pool contract verdict: \(verdict)") }
        if let msg = worker.message { lines.append("Last worker message: \(msg)") }
        if let events = worker.session?.events, !events.isEmpty {
            lines.append("\n--- Cloak Colony Session Events (latest \(events.count)) ---")
            let iso = ISO8601DateFormatter()
            lines.append(contentsOf: events.map { "[\(iso.string(from: $0.date))] \($0.text)" })
        }
        if let logURL = externalLogURL, let external = readBoundedExternalLog(at: logURL) {
            lines.append("\n--- External AntseedColonyFree/activity.log (tail, scrubbed) ---")
            lines.append(external)
        }
        return scrubText(lines.joined(separator: "\n"))
    }
}

// MARK: - Wave 2: Live macOS Host Conditions Sensor

public enum AntseedLiveHostMonitor {
    public static func sample(
        requiredMemoryBytes: UInt64 = ColonyMemorySizing.defaultLeaseBytes,
        pauseOnBattery: Bool = true,
        pauseOnHighThermal: Bool = true,
        darkbloomServingActive: Bool = false,
        localInferenceOrTrainingActive: Bool = false
    ) -> AntseedHostConditions {
        var onBattery = false
        #if canImport(IOKit)
        if let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
           let sources = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef] {
            onBattery = sources.contains { src in
                let desc = IOPSGetPowerSourceDescription(info, src)?.takeUnretainedValue() as? [String: Any]
                let powerState = desc?[kIOPSPowerSourceStateKey as String] as? String
                return powerState == (kIOPSBatteryPowerValue as String)
            }
        }
        #endif
        let thermal = ProcessInfo.processInfo.thermalState
        let highThermal = thermal == .serious || thermal == .critical
        let physical = ProcessInfo.processInfo.physicalMemory
        let ramOK = physical >= requiredMemoryBytes
        return AntseedHostConditions(
            onBattery: onBattery,
            pauseOnBattery: pauseOnBattery,
            lowPowerMode: ProcessInfo.processInfo.isLowPowerModeEnabled,
            thermalSeriousOrCritical: highThermal,
            pauseOnHighThermal: pauseOnHighThermal,
            inQuietHours: false,
            ramHeadroomSufficient: ramOK,
            darkbloomServingActive: darkbloomServingActive,
            localInferenceOrTrainingActive: localInferenceOrTrainingActive
        )
    }
}

// MARK: - Unified Action-Graph Readiness Model (Humans & Agents)

public enum AntseedActionStatus: String, Codable, Equatable, Sendable {
    case done, actionNeeded, blocked
}

public enum AntseedActionIntent: String, Codable, Equatable, Sendable {
    case importColonyJoin, inspectColonyPool, setColonyFreeLimit, openLocalModels, refreshLocalModels
    case useChatModel, recheckExternalColony, startColony, switchToColony, checkCliSetup
    case startBuyer, refreshBuyerModels, browseFreeOffers, browseNetwork, refreshBalance
    case switchToUse, stopRestoredSeller, switchToAnts, copyWalletAddress, startDownloadedModel, openPrivateFunds, repairVerifier
}

public struct AntseedReadinessStep: Identifiable, Equatable, Sendable {
    public let id: String
    public let status: AntseedActionStatus
    public let title: String
    public let detail: String
    public var buttonLabel: String? = nil
    public var intent: AntseedActionIntent? = nil
}

/// Pure deterministic action-graph evaluator for every Antseed + Colony screen so users and agents
/// never hit a dead end when a wallet, deposit, ETH gas, local model, CLI, or Join file is missing.
public enum AntseedActionGraph {
    private static func step(
        _ id: String,
        _ status: AntseedActionStatus,
        _ title: String,
        _ detail: String,
        button: String? = nil,
        intent: AntseedActionIntent? = nil
    ) -> AntseedReadinessStep {
        AntseedReadinessStep(
            id: id, status: status, title: title, detail: detail, buttonLabel: button, intent: intent
        )
    }

    @MainActor
    private static func blockedWalletStep(
        id: String,
        mode: AntseedMode,
        missingTitle: String,
        missingDetail: String,
        missingButton: String?,
        missingIntent: AntseedActionIntent?,
        lockedDetail: String,
        lockedButton: String? = nil,
        lockedIntent: AntseedActionIntent? = nil
    ) -> AntseedReadinessStep? {
        switch mode.wallet {
        case .missing:
            return step(id, .actionNeeded, missingTitle, missingDetail, button: missingButton, intent: missingIntent)
        case .locked:
            return step(
                id, .blocked, "Wallet is locked (passphrase / Antseed Desktop)",
                lockedDetail, button: lockedButton, intent: lockedIntent
            )
        case .unknown where !mode.readingWallet:
            return step(
                id, .blocked, "Wallet could not be read",
                "Recheck the local Antseed CLI to read your wallet address.",
                button: "Check Again", intent: .checkCliSetup
            )
        default:
            return nil
        }
    }

    private static func missingLocalModelStep(
        id: String,
        downloadedModels: [AntseedDownloadedModel],
        fallbackTitle: String,
        fallbackDetail: String
    ) -> AntseedReadinessStep {
        if let first = downloadedModels.first {
            return step(
                id, .actionNeeded, "Start your downloaded Cloak model",
                "Reuse \(first.name) directly from Cloak’s verified local weights (0 B extra download).",
                button: "Start & Select", intent: .startDownloadedModel
            )
        }
        return step(id, .actionNeeded, fallbackTitle, fallbackDetail, button: "Open Models", intent: .openLocalModels)
    }

    @MainActor
    public static func colonySteps(
        worker: ColonyWorker,
        localModels: [AntseedLocalModel],
        chosenModel: AntseedLocalModel?,
        chatModel: AntseedLocalModel?,
        downloadedModels: [AntseedDownloadedModel] = []
    ) -> [AntseedReadinessStep] {
        guard !worker.active else { return [] }
        var steps: [AntseedReadinessStep] = []

        if let collision = worker.externalColony.collisionNotice {
            steps.append(step(
                "colony.external", .blocked, "Quit external Antseed Colony app",
                collision, button: "Re-check", intent: .recheckExternalColony
            ))
        }

        let poolReady = worker.plan.poolProblem == nil
            && worker.plan.serviceProblem == nil
            && worker.plan.pinProblem == nil
        if !poolReady {
            let needsPool = worker.plan.poolProblem != nil
            steps.append(step(
                "colony.pool", .actionNeeded,
                needsPool ? "Add a Colony pool" : "Pick a pool service",
                needsPool
                    ? "Import the pool operator’s .command Join file (read as plain text) or paste a wss:// pool address."
                    : "Inspect the pool to pick a supported model, or enter the service name from the pool operator.",
                button: needsPool ? "Import Join File…" : "Inspect Pool Models",
                intent: needsPool ? .importColonyJoin : .inspectColonyPool
            ))
        } else {
            steps.append(step(
                "colony.pool", .done, "Pool configured (\(worker.plan.trimmedService))",
                "Ready to connect directly over wss:// with end-to-end encryption."
            ))
        }

        if worker.poolIsFreePool && worker.plan.freePerHour == 0 {
            steps.append(step(
                "colony.freeLimit", .actionNeeded, "Enable free requests for this Free pool",
                "Free pools price requests at $0 and send zero buyer traffic while Free requests/hr is 0.",
                button: "Set to 120/hr", intent: .setColonyFreeLimit
            ))
        }

        if localModels.isEmpty {
            steps.append(missingLocalModelStep(
                id: "colony.model",
                downloadedModels: downloadedModels,
                fallbackTitle: "Start a local chat model",
                fallbackDetail: "No local model server is running yet. Start a model in Cloak Models "
                    + "(mlx-serve / llama-server), Ollama, or LM Studio."
            ))
        } else if chosenModel == nil {
            steps.append(step(
                "colony.model", .actionNeeded, "Select a local model to share",
                chatModel != nil
                    ? "Pick your running chat model or choose another local model below."
                    : "Choose one of your running local models in the Local model section below.",
                button: chatModel != nil ? "Use Chat Model" : "Refresh Models",
                intent: chatModel != nil ? .useChatModel : .refreshLocalModels
            ))
        } else {
            steps.append(step(
                "colony.model", .done, "Local model ready (\(chosenModel?.model ?? ""))",
                "Decrypted buyer prompts forward only to this local loopback server."
            ))
        }

        if worker.readiness(model: chosenModel) == nil && !(worker.poolIsFreePool && worker.plan.freePerHour == 0) {
            steps.append(step(
                "colony.start", .actionNeeded, "Start sharing on Colony",
                "Cloak reserves unified memory via Memory Governor and pauses automatically if local Chat needs RAM.",
                button: worker.phase == .failed ? "Retry Sharing" : "Start Sharing",
                intent: .startColony
            ))
        }
        return steps
    }

    @MainActor
    public static func useSteps(mode: AntseedMode) -> [AntseedReadinessStep] {
        guard case .ready = mode.setup else { return [] }
        var steps: [AntseedReadinessStep] = []
        let buyerRunning = mode.buyer == .on || mode.buyer == .outside

        switch mode.verifierDrift {
        case .drifted(let pinned, let installed):
            steps.append(step(
                "use.verifierDrift", .actionNeeded, "Peer verifier version drifted (\(installed) → \(pinned))",
                "Antseed locks \(AntseedVerifierDrift.packageName) to \(pinned). Reinstall the pinned version before using verified peers.",
                button: mode.repairingVerifier ? "Repairing…" : "Repair Verifier (\(pinned))…",
                intent: mode.repairingVerifier ? nil : .repairVerifier
            ))
        case .unsafePath(let detail):
            steps.append(step("use.verifierUnsafe", .blocked, "Unsafe Antseed plugins folder", detail))
        default: break
        }

        if let walletBlock = blockedWalletStep(
            id: "use.wallet", mode: mode,
            missingTitle: "Create your Antseed wallet",
            missingDetail: "Antseed generates a local Base wallet automatically the first time you start the buyer.",
            missingButton: buyerRunning ? nil : "Start Buyer",
            missingIntent: buyerRunning ? nil : .startBuyer,
            lockedDetail: "Cloak cannot sign with a passphrase-locked wallet. You can still browse Network offers or use built-in Colony.",
            lockedButton: "Open Built-in Colony",
            lockedIntent: .switchToColony
        ) {
            steps.append(walletBlock)
        } else if case .ready(let address) = mode.wallet {
            let walletPos = Antseed.hasPositiveDecimal(mode.balance?.walletUSDC)
            let creditsPos = Antseed.hasPositiveDecimal(mode.balance?.depositsAvailable)
            if walletPos == false && creditsPos == false {
                steps.append(step(
                    "use.fund", .actionNeeded, "Account not funded yet ($0 USDC)",
                    "Send at least $1 USDC on Base to \(ShieldedWalletAddressShortener.short(address)) "
                        + "for paid models, or try free offers on Network first.",
                    button: "Browse Free Offers", intent: .browseFreeOffers
                ))
            } else if mode.balance == nil && mode.balanceFailure == nil {
                steps.append(step(
                    "use.balance", .actionNeeded, "Check Base USDC balance",
                    "Refresh balance to verify wallet USDC and buyer credits.",
                    button: "Refresh Balance", intent: .refreshBalance
                ))
            }
        }

        if !buyerRunning && mode.wallet != .missing {
            steps.append(step(
                "use.buyer", .actionNeeded, "Start local Antseed buyer",
                "Starts http://127.0.0.1:\(Antseed.buyerPort)/v1 for Cloak Try, Chat, and connected coding agents.",
                button: "Start Buyer", intent: .startBuyer
            ))
        } else if buyerRunning && mode.models.isEmpty && !mode.modelsUnavailable {
            steps.append(step(
                "use.models", .actionNeeded, "Waiting for peer models",
                "Buyer is discovering peers on the network. Refresh or browse Network offers.",
                button: "Refresh Models", intent: .refreshBuyerModels
            ))
        }
        return steps
    }

    @MainActor
    public static func serveSteps(mode: AntseedMode, paid: Bool, nothingListed: Bool) -> [AntseedReadinessStep] {
        guard case .ready = mode.setup else { return [] }
        var steps: [AntseedReadinessStep] = []

        if mode.restoredSeller {
            steps.append(step(
                "serve.restored", .blocked, "Stop restored seller to change payment mode",
                "Cloak adopted a seller started before launch, so its paid/free flag is unknown until stopped.",
                button: "Stop Restored Seller", intent: .stopRestoredSeller
            ))
        }

        if mode.localModels.isEmpty {
            steps.append(missingLocalModelStep(
                id: "serve.localModel",
                downloadedModels: mode.downloadedModels,
                fallbackTitle: "Start a local model server",
                fallbackDetail: "No local models detected. Start a model in Cloak Models, Ollama, or LM Studio, then Refresh."
            ))
        } else if nothingListed {
            steps.append(step(
                "serve.list", .actionNeeded, "Save a model to list",
                "Choose a local model below and click Save before starting direct P2P serving (or use Colony for zero-CLI pool sharing).",
                button: "Open Colony", intent: .switchToColony
            ))
        }

        if paid && !mode.restoredSeller {
            if mode.wallet == .missing {
                steps.append(step(
                    "serve.wallet", .actionNeeded, "Create an Antseed wallet for paid serving",
                    "Paid P2P serving requires an Antseed wallet on Base. Start Buyer or Seller once to initialize it.",
                    button: "Go to Use", intent: .switchToUse
                ))
            } else {
                let gasEmpty = mode.sellerStatus?.health?.gas?.depleted == true
                    || Antseed.hasPositiveUnits(mode.ants?.wallet?.eth) == false
                if gasEmpty {
                    steps.append(step(
                        "serve.gas", .actionNeeded, "Add Base ETH for registration gas",
                        "Copy your Antseed wallet address and send a little ETH on Base to register on-chain.",
                        button: "Copy Wallet Address", intent: .copyWalletAddress
                    ))
                } else if mode.sellerStatus?.onChain?.registryBound == false {
                    steps.append(step(
                        "serve.register", .actionNeeded, "Register this Mac as a seller",
                        "Use Register in the Readiness section below to bind your wallet on Base."
                    ))
                } else if mode.sellerStatus?.onChain?.eligible == false {
                    steps.append(step(
                        "serve.stake", .actionNeeded, "Stake ANTS for paid eligibility",
                        "Paid sellers need staked ANTS to become eligible for paid buyer routing.",
                        button: "Open ANTS", intent: .switchToAnts
                    ))
                }
            }
        }
        return steps
    }

    @MainActor
    public static func antsSteps(mode: AntseedMode) -> [AntseedReadinessStep] {
        guard case .ready = mode.setup else { return [] }
        var steps: [AntseedReadinessStep] = []

        if let walletBlock = blockedWalletStep(
            id: "ants.wallet", mode: mode,
            missingTitle: "Create an Antseed wallet first",
            missingDetail: "Start Antseed once in Use to create your local Base wallet before staking or claiming ANTS.",
            missingButton: "Go to Use",
            missingIntent: .switchToUse,
            lockedDetail: "Staking, claiming, and withdrawals cannot be signed inside Cloak while this wallet is locked."
        ) {
            steps.append(walletBlock)
        } else if case .ready = mode.wallet {
            if Antseed.hasPositiveUnits(mode.ants?.wallet?.eth) == false {
                steps.append(step(
                    "ants.gas", .actionNeeded, "Add Base ETH for transaction gas",
                    "Claiming rewards, staking, extending, Max Lock, and withdrawing ANTS require a little ETH on Base.",
                    button: "Copy Wallet Address", intent: .copyWalletAddress
                ))
            }
            if Antseed.hasPositiveUnits(mode.ants?.wallet?.ants) == false
                && (mode.positions?.positions ?? []).isEmpty {
                steps.append(step(
                    "ants.balance", .actionNeeded, "No ANTS balance yet",
                    "Send ANTS on Base to your Antseed wallet or earn rewards via Colony / P2P serving before staking.",
                    button: "Copy Wallet Address", intent: .copyWalletAddress
                ))
            }
        }
        return steps
    }
}

private enum ShieldedWalletAddressShortener {
    static func short(_ address: String) -> String {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > 12 else { return trimmed }
        return "\(trimmed.prefix(6))…\(trimmed.suffix(4))"
    }
}
