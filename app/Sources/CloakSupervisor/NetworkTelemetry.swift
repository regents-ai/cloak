import Darwin
import Foundation
import Observation
import os

/// Independent OS-level network traffic watcher for Cloak's process tree (always active in all security profiles).
@MainActor @Observable
public final class NetworkTrafficMonitor {
    public enum TorState: String, Sendable, Equatable { case on, starting, off }
    public enum PolicyVerdict: String, Sendable, Equatable {
        case quiet, torActive, directActive, authorizedProvisioning, authorizedP2pTransfer, authorizedModelSharing, torOnlyDirectLeak, localOnlyLeak, offlineSessionLeak
        public var isAnomaly: Bool { self == .localOnlyLeak || self == .torOnlyDirectLeak || self == .offlineSessionLeak }
    }
    public struct ExternalSocket: Sendable, Equatable, Identifiable {
        public let pid: pid_t; public let processName, remoteAddress: String; public let remotePort: UInt16; public let isTor: Bool
        public var id: String { "\(pid):\(remoteAddress):\(remotePort)" }
    }
    public struct ProcessSample: Sendable, Equatable, Identifiable {
        public let pid: pid_t; public let name: String; public let isTor: Bool
        public let uploadBps, downloadBps, totalUpload, totalDownload: UInt64; public let externalSocketCount: Int
        public var id: pid_t { pid }
    }
    public struct PolicyInput: Sendable, Equatable {
        public let profileRaw: String; public let cloudTorRunning, cloudTorStarting, walletTorRunning, walletTorStarting: Bool
        public let knownTorPIDs: Set<pid_t>; public let provisioningActive, offlineSessionEnforced: Bool
        public let p2pDownloadGrantActive, p2pSharingGrantActive: Bool
        public init(
            profileRaw: String, cloudTorRunning: Bool, cloudTorStarting: Bool, walletTorRunning: Bool,
            walletTorStarting: Bool, knownTorPIDs: Set<pid_t>, provisioningActive: Bool = false, offlineSessionEnforced: Bool = false,
            p2pDownloadGrantActive: Bool = false, p2pSharingGrantActive: Bool = false
        ) {
            self.profileRaw = profileRaw; self.cloudTorRunning = cloudTorRunning; self.cloudTorStarting = cloudTorStarting
            self.walletTorRunning = walletTorRunning; self.walletTorStarting = walletTorStarting; self.knownTorPIDs = knownTorPIDs
            self.provisioningActive = provisioningActive; self.offlineSessionEnforced = offlineSessionEnforced
            self.p2pDownloadGrantActive = p2pDownloadGrantActive; self.p2pSharingGrantActive = p2pSharingGrantActive
        }
    }
    public struct Snapshot: Sendable, Equatable {
        public static let historyLength = 16
        public let timestamp: Date
        public let uploadBps, downloadBps, torUploadBps, torDownloadBps, directUploadBps, directDownloadBps: UInt64
        public let totalUploadBytes, totalDownloadBytes, torTotalUploadBytes, torTotalDownloadBytes, directTotalUploadBytes, directTotalDownloadBytes: UInt64
        public let txHistory, rxHistory: [UInt64]
        public let torState: TorState; public let cloudTorRunning, walletTorRunning: Bool; public let policyRaw: String
        public let verdict: PolicyVerdict; public let anomalyMessage: String?
        public let processes: [ProcessSample]; public let externalSockets: [ExternalSocket]
        public let watcherActive: Bool; public let backend: String
        public let provisioningActive, offlineSessionEnforced: Bool
        public func hasSameContent(as other: Snapshot) -> Bool { semanticallyEquals(other) }
        public static let idle = Snapshot(
            timestamp: .distantPast, uploadBps: 0, downloadBps: 0, torUploadBps: 0, torDownloadBps: 0, directUploadBps: 0, directDownloadBps: 0,
            totalUploadBytes: 0, totalDownloadBytes: 0, torTotalUploadBytes: 0, torTotalDownloadBytes: 0, directTotalUploadBytes: 0, directTotalDownloadBytes: 0,
            txHistory: Array(repeating: 0, count: historyLength), rxHistory: Array(repeating: 0, count: historyLength),
            torState: .off, cloudTorRunning: false, walletTorRunning: false, policyRaw: "privateCloud",
            verdict: .quiet, anomalyMessage: nil, processes: [], externalSockets: [], watcherActive: false, backend: "NetworkStatistics (in-process) + Darwin sockets",
            provisioningActive: false, offlineSessionEnforced: false
        )

        public func semanticallyEquals(_ other: Snapshot) -> Bool {
            uploadBps == other.uploadBps && downloadBps == other.downloadBps
                && torUploadBps == other.torUploadBps && torDownloadBps == other.torDownloadBps
                && directUploadBps == other.directUploadBps && directDownloadBps == other.directDownloadBps
                && totalUploadBytes == other.totalUploadBytes && totalDownloadBytes == other.totalDownloadBytes
                && torTotalUploadBytes == other.torTotalUploadBytes && torTotalDownloadBytes == other.torTotalDownloadBytes
                && directTotalUploadBytes == other.directTotalUploadBytes && directTotalDownloadBytes == other.directTotalDownloadBytes
                && txHistory == other.txHistory && rxHistory == other.rxHistory
                && torState == other.torState && cloudTorRunning == other.cloudTorRunning && walletTorRunning == other.walletTorRunning
                && policyRaw == other.policyRaw && verdict == other.verdict && anomalyMessage == other.anomalyMessage
                && processes == other.processes && externalSockets == other.externalSockets
                && watcherActive == other.watcherActive && backend == other.backend
                && provisioningActive == other.provisioningActive && offlineSessionEnforced == other.offlineSessionEnforced
        }
    }
    public struct NettopRow: Sendable, Equatable {
        public let name: String
        public let pid: pid_t
        public let bytesIn: UInt64
        public let bytesOut: UInt64
    }

    public private(set) var snapshot: Snapshot = .idle
    @ObservationIgnored public var onSnapshot: (@MainActor (Snapshot) -> Void)?
    @ObservationIgnored private var running = false
    @ObservationIgnored private var policyProvider: (@MainActor () -> PolicyInput)?
    @ObservationIgnored private var visibilityProvider: (@MainActor () -> Bool)?
    @ObservationIgnored private var nstatWatcher: InProcessNStatWatcher?
    @ObservationIgnored private var pollTick: Int = 0
    @ObservationIgnored private var quietStreak: Int = 0
    @ObservationIgnored private var cachedVMPIDs: Set<pid_t> = []
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private var prevTotals: [pid_t: (inB: UInt64, outB: UInt64)] = [:]
    @ObservationIgnored private var sessionTotals: [pid_t: (inB: UInt64, outB: UInt64)] = [:]
    @ObservationIgnored private var hasBaseline = false
    @ObservationIgnored private var lastSampleInstant: ContinuousClock.Instant?
    @ObservationIgnored private var torTxTotal: UInt64 = 0; @ObservationIgnored private var torRxTotal: UInt64 = 0; @ObservationIgnored private var directTxTotal: UInt64 = 0; @ObservationIgnored private var directRxTotal: UInt64 = 0
    @ObservationIgnored private var txHistory = Array(repeating: UInt64(0), count: Snapshot.historyLength)
    @ObservationIgnored private var rxHistory = Array(repeating: UInt64(0), count: Snapshot.historyLength)
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "net-telemetry")

    @ObservationIgnored private var customProvisioningCount: Int = 0
    public func beginProvisioning() { customProvisioningCount += 1 }
    public func endProvisioning() { customProvisioningCount = max(0, customProvisioningCount - 1) }

    public init() {}

    public func start(
        isVisible: (@MainActor () -> Bool)? = nil,
        policyProvider: @escaping @MainActor () -> PolicyInput
    ) {
        self.policyProvider = policyProvider
        self.visibilityProvider = isVisible
        guard !running else { return }
        running = true
        let watcher = InProcessNStatWatcher()
        if watcher.start() { nstatWatcher = watcher }
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                let uiVisible = self?.visibilityProvider?() ?? true
                let interval: Duration = !uiVisible ? .seconds(5) : ((self?.quietStreak ?? 0) >= 3 ? .seconds(2) : .seconds(1))
                try? await Task.sleep(for: interval, tolerance: .milliseconds(250))
                guard !Task.isCancelled, let self, self.running else { break }
                await self.sampleOnce()
            }
        }
    }

    public func stop() {
        running = false; pollTask?.cancel(); pollTask = nil
        nstatWatcher?.stop(); nstatWatcher = nil
        hasBaseline = false
        prevTotals.removeAll()
        lastSampleInstant = nil
    }

    /// Converts a raw byte delta observed over `elapsedSeconds` into bytes per second.
    /// Non-zero deltas round to at least 1 B/s so low-volume policy-leak checks never miss traffic.
    public nonisolated static func rateBytesPerSecond(_ deltaBytes: UInt64, elapsedSeconds: Double) -> UInt64 {
        guard deltaBytes > 0 else { return 0 }
        guard elapsedSeconds.isFinite, elapsedSeconds > 0 else { return deltaBytes }
        let raw = Double(deltaBytes) / elapsedSeconds
        guard raw.isFinite, raw < Double(UInt64.max) else { return UInt64.max }
        return max(1, UInt64(raw.rounded()))
    }

    private func sampleOnce() async {
        let policy = policyProvider?() ?? PolicyInput(profileRaw: "privateCloud", cloudTorRunning: false, cloudTorStarting: false, walletTorRunning: false, walletTorStarting: false, knownTorPIDs: [])
        let rootPID = getpid(), watcher = nstatWatcher
        let scanVM = pollTick % 5 == 0; pollTick &+= 1; let prevVMs = cachedVMPIDs
        let (tree, sockets, nextVMs, frame, nstatActive, polledAt) = await Task.detached(priority: .utility) {
            let (pids, vms) = Self.collectProcessTree(root: rootPID, scanVM: scanVM, cachedVMs: prevVMs)
            let watchedSet = Set(pids.keys)
            let polled = watcher?.poll(watchedPIDs: watchedSet) ?? (rows: [:], active: false)
            let polledAt = ContinuousClock.now
            return (pids, Self.inspectExternalSockets(for: pids, knownTorPIDs: policy.knownTorPIDs), vms, polled.rows, polled.active, polledAt)
        }.value
        guard running else { return }
        cachedVMPIDs = nextVMs
        recordSample(tree: tree, sockets: sockets, frame: frame, nstatActive: nstatActive, policy: policy, sampledAt: polledAt)
    }

    /// Processes one collected telemetry frame, normalizing rate fields by actual monotonic elapsed time
    /// while preserving raw byte deltas in all accumulated session totals.
    public func recordSample(
        tree: [pid_t: String],
        sockets: [ExternalSocket],
        frame: [pid_t: NettopRow],
        nstatActive: Bool,
        policy: PolicyInput,
        sampledAt: ContinuousClock.Instant = .now
    ) {
        let elapsedSeconds: Double
        if hasBaseline, let prev = lastSampleInstant {
            let duration = prev.duration(to: sampledAt)
            elapsedSeconds = Double(duration.components.seconds) + Double(duration.components.attoseconds) / 1e18
        } else {
            elapsedSeconds = 1.0
        }

        var txStep: UInt64 = 0, rxStep: UInt64 = 0, torTxStep: UInt64 = 0, torRxStep: UInt64 = 0, dirTxStep: UInt64 = 0, dirRxStep: UInt64 = 0
        var procSamples: [ProcessSample] = []
        let sockCounts = Dictionary(grouping: sockets, by: \.pid).mapValues(\.count)
        for (pid, name) in tree {
            let isTor = Self.isTorProcess(pid: pid, name: name, knownTorPIDs: policy.knownTorPIDs)
            var dIn: UInt64 = 0, dOut: UInt64 = 0
            if let row = frame[pid] {
                if hasBaseline {
                    if let prev = prevTotals[pid] {
                        dIn = row.bytesIn >= prev.inB ? row.bytesIn - prev.inB : row.bytesIn
                        dOut = row.bytesOut >= prev.outB ? row.bytesOut - prev.outB : row.bytesOut
                    } else { dIn = row.bytesIn; dOut = row.bytesOut }
                }
                prevTotals[pid] = (inB: row.bytesIn, outB: row.bytesOut)
            }
            let prevSess = sessionTotals[pid] ?? (inB: 0, outB: 0)
            let nextSess = (inB: prevSess.inB &+ dIn, outB: prevSess.outB &+ dOut)
            sessionTotals[pid] = nextSess
            txStep &+= dOut; rxStep &+= dIn
            if isTor { torTxStep &+= dOut; torRxStep &+= dIn } else { dirTxStep &+= dOut; dirRxStep &+= dIn }
            let sc = sockCounts[pid] ?? 0
            if dIn > 0 || dOut > 0 || sc > 0 || nextSess.inB > 0 || nextSess.outB > 0 || isTor {
                let procUpBps = Self.rateBytesPerSecond(dOut, elapsedSeconds: elapsedSeconds)
                let procDownBps = Self.rateBytesPerSecond(dIn, elapsedSeconds: elapsedSeconds)
                procSamples.append(ProcessSample(
                    pid: pid, name: name, isTor: isTor,
                    uploadBps: procUpBps, downloadBps: procDownBps,
                    totalUpload: nextSess.outB, totalDownload: nextSess.inB,
                    externalSocketCount: sc
                ))
            }
        }
        if nstatActive {
            hasBaseline = true
            lastSampleInstant = sampledAt
        }
        let liveSet = Set(tree.keys); prevTotals = prevTotals.filter { liveSet.contains($0.key) }; sessionTotals = sessionTotals.filter { liveSet.contains($0.key) }
        torTxTotal &+= torTxStep; torRxTotal &+= torRxStep; directTxTotal &+= dirTxStep; directRxTotal &+= dirRxStep

        let uploadBps = Self.rateBytesPerSecond(txStep, elapsedSeconds: elapsedSeconds)
        let downloadBps = Self.rateBytesPerSecond(rxStep, elapsedSeconds: elapsedSeconds)
        let torUploadBps = Self.rateBytesPerSecond(torTxStep, elapsedSeconds: elapsedSeconds)
        let torDownloadBps = Self.rateBytesPerSecond(torRxStep, elapsedSeconds: elapsedSeconds)
        let directUploadBps = Self.rateBytesPerSecond(dirTxStep, elapsedSeconds: elapsedSeconds)
        let directDownloadBps = Self.rateBytesPerSecond(dirRxStep, elapsedSeconds: elapsedSeconds)

        txHistory.removeFirst(); txHistory.append(uploadBps); rxHistory.removeFirst(); rxHistory.append(downloadBps)

        let torState: TorState = (policy.cloudTorRunning || policy.walletTorRunning) ? .on : ((policy.cloudTorStarting || policy.walletTorStarting) ? .starting : .off)
        let effProvisioning = policy.provisioningActive || customProvisioningCount > 0
        let (verdict, anomaly) = Self.evaluatePolicy(
            profileRaw: policy.profileRaw, torState: torState, torBps: torUploadBps &+ torDownloadBps, directBps: directUploadBps &+ directDownloadBps,
            externalSockets: sockets, provisioningActive: effProvisioning, offlineSessionEnforced: policy.offlineSessionEnforced,
            p2pDownloadGrantActive: policy.p2pDownloadGrantActive, p2pSharingGrantActive: policy.p2pSharingGrantActive
        )
        if verdict.isAnomaly, let anomaly, snapshot.verdict != verdict {
            logger.warning("network policy alert [\(policy.profileRaw, privacy: .public)]: \(anomaly, privacy: .public)")
        }
        procSamples.sort { ($0.uploadBps + $0.downloadBps, $0.externalSocketCount, $0.totalUpload + $0.totalDownload) > ($1.uploadBps + $1.downloadBps, $1.externalSocketCount, $1.totalUpload + $1.totalDownload) }
        let backendLabel = nstatActive ? "NetworkStatistics (in-process) + Darwin proc_pidfdinfo" : "Darwin proc_pidfdinfo (sockets)"
        let nextSnapshot = Snapshot(
            timestamp: .now, uploadBps: uploadBps, downloadBps: downloadBps, torUploadBps: torUploadBps, torDownloadBps: torDownloadBps, directUploadBps: directUploadBps, directDownloadBps: directDownloadBps,
            totalUploadBytes: torTxTotal &+ directTxTotal, totalDownloadBytes: torRxTotal &+ directRxTotal,
            torTotalUploadBytes: torTxTotal, torTotalDownloadBytes: torRxTotal, directTotalUploadBytes: directTxTotal, directTotalDownloadBytes: directRxTotal,
            txHistory: txHistory, rxHistory: rxHistory, torState: torState, cloudTorRunning: policy.cloudTorRunning, walletTorRunning: policy.walletTorRunning,
            policyRaw: policy.profileRaw, verdict: verdict, anomalyMessage: anomaly, processes: procSamples, externalSockets: sockets,
            watcherActive: true, backend: backendLabel,
            provisioningActive: effProvisioning, offlineSessionEnforced: policy.offlineSessionEnforced
        )
        let isQuiet = txStep == 0 && rxStep == 0 && sockets.isEmpty && !verdict.isAnomaly && txHistory.allSatisfy { $0 == 0 } && rxHistory.allSatisfy { $0 == 0 }
        quietStreak = isQuiet ? min(quietStreak + 1, 10) : 0
        if !snapshot.semanticallyEquals(nextSnapshot) {
            snapshot = nextSnapshot
            onSnapshot?(nextSnapshot)
        }
    }

    public nonisolated static func parseNettopLine(_ raw: String) -> NettopRow? {
        let cols = raw.split(separator: ",", omittingEmptySubsequences: false); guard cols.count >= 3 else { return nil }
        let procField = cols[0].trimmingCharacters(in: .whitespaces)
        guard let dot = procField.lastIndex(of: "."), let pid = pid_t(procField[procField.index(after: dot)...]), pid > 0,
              let bytesIn = UInt64(cols[1].trimmingCharacters(in: .whitespaces)), let bytesOut = UInt64(cols[2].trimmingCharacters(in: .whitespaces)) else { return nil }
        let name = String(procField[..<dot]); return name.isEmpty ? nil : NettopRow(name: name, pid: pid, bytesIn: bytesIn, bytesOut: bytesOut)
    }

    public nonisolated static func isTorProcess(pid: pid_t, name: String, knownTorPIDs: Set<pid_t>) -> Bool {
        if knownTorPIDs.contains(pid) { return true }
        let l = name.lowercased(); return l == "tor" || l == "tor.real"
    }

    public nonisolated static func evaluatePolicy(
        profileRaw: String, torState: TorState, torBps: UInt64, directBps: UInt64, externalSockets: [ExternalSocket],
        provisioningActive: Bool = false, offlineSessionEnforced: Bool = false,
        p2pDownloadGrantActive: Bool = false, p2pSharingGrantActive: Bool = false
    ) -> (PolicyVerdict, String?) {
        let directSockets = externalSockets.filter { !$0.isTor }
        let anyExternal = torBps > 0 || directBps > 0 || !externalSockets.isEmpty
        if offlineSessionEnforced {
            if anyExternal {
                let t = externalSockets.first.map { "\($0.processName) → \($0.remoteAddress):\($0.remotePort)" } ?? "Cloak process tree"
                return (.offlineSessionLeak, "External network activity observed while Offline Session is enabled (\(t)).")
            }
            return (.quiet, nil)
        }
        if profileRaw == "localOnly" {
            if anyExternal {
                let t = externalSockets.first.map { "\($0.processName) → \($0.remoteAddress):\($0.remotePort)" } ?? "Cloak process tree"
                return (.localOnlyLeak, "Unexpected external network activity observed while Local Only is enabled (\(t)).")
            }
            return (.quiet, nil)
        }
        if profileRaw == "anonCloud" {
            if directBps > 0 || !directSockets.isEmpty {
                let t = directSockets.first.map { "\($0.processName) → \($0.remoteAddress):\($0.remotePort)" } ?? "non-Tor Cloak process"
                return (.torOnlyDirectLeak, "Non-Tor external traffic observed while Anon only is active (\(t)).")
            }
            return (torState == .on || torBps > 0 || !externalSockets.isEmpty) ? (.torActive, nil) : (.quiet, nil)
        }
        if directBps > 0 || !directSockets.isEmpty {
            if p2pSharingGrantActive { return (.authorizedModelSharing, nil) }
            if p2pDownloadGrantActive { return (.authorizedP2pTransfer, nil) }
            if provisioningActive { return (.authorizedProvisioning, nil) }
            return (.directActive, nil)
        }
        return (torState == .on || torBps > 0 || !externalSockets.isEmpty) ? (.torActive, nil) : (.quiet, nil)
    }

    private nonisolated static func collectProcessTree(root: pid_t, scanVM: Bool, cachedVMs: Set<pid_t>) -> ([pid_t: String], Set<pid_t>) {
        var res: [pid_t: String] = [root: procName(root)], q = [root], vms: Set<pid_t> = []
        while let cur = q.popLast() {
            for c in pidList({ proc_listchildpids(cur, $0, $1) }) where res[c] == nil && c > 0 { res[c] = procName(c); q.append(c) }
        }
        if scanVM {
            let owner = responsiblePID(root)
            if owner > 0 {
                for pid in pidList({ proc_listallpids($0, $1) }) where res[pid] == nil && responsiblePID(pid) == owner {
                    if procPath(pid)?.hasSuffix("/" + Memory.virtualMachine) == true { res[pid] = "VirtualMachine"; vms.insert(pid) }
                }
            }
        } else {
            for pid in cachedVMs where res[pid] == nil && kill(pid, 0) == 0 { res[pid] = "VirtualMachine"; vms.insert(pid) }
        }
        return (res, vms)
    }

    private nonisolated static func inspectExternalSockets(for tree: [pid_t: String], knownTorPIDs: Set<pid_t>) -> [ExternalSocket] {
        var out: [ExternalSocket] = [], seen: Set<String> = []
        for (pid, name) in tree {
            let isTor = isTorProcess(pid: pid, name: name, knownTorPIDs: knownTorPIDs)
            let needed = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, nil, 0); guard needed > 0 else { continue }
            var fds = [proc_fdinfo](repeating: proc_fdinfo(), count: Int(needed) / MemoryLayout<proc_fdinfo>.stride + 16)
            let actual = fds.withUnsafeMutableBytes { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, $0.baseAddress, Int32($0.count)) }; guard actual > 0 else { continue }
            for i in 0..<(Int(actual) / MemoryLayout<proc_fdinfo>.stride) where fds[i].proc_fdtype == UInt32(PROX_FDTYPE_SOCKET) {
                var si = socket_fdinfo()
                let sz = withUnsafeMutablePointer(to: &si) { proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO, $0, Int32(MemoryLayout<socket_fdinfo>.size)) }
                guard sz == Int32(MemoryLayout<socket_fdinfo>.size) else { continue }
                let ini: in_sockinfo = si.psi.soi_kind == SOCKINFO_TCP ? si.psi.soi_proto.pri_tcp.tcpsi_ini : (si.psi.soi_kind == SOCKINFO_IN ? si.psi.soi_proto.pri_in : in_sockinfo())
                guard si.psi.soi_kind == SOCKINFO_TCP || si.psi.soi_kind == SOCKINFO_IN else { continue }
                let port = UInt16(bigEndian: UInt16(truncatingIfNeeded: ini.insi_fport)); guard port > 0, let ip = externalIP(ini) else { continue }
                if seen.insert("\(pid):\(ip):\(port)").inserted { out.append(ExternalSocket(pid: pid, processName: name, remoteAddress: ip, remotePort: port, isTor: isTor)) }
            }
        }
        return out
    }

    private nonisolated static func externalIP(_ ini: in_sockinfo) -> String? {
        if (ini.insi_vflag & UInt8(INI_IPV4)) != 0 {
            var a = ini.insi_faddr.ina_46.i46a_addr4; let h = UInt32(bigEndian: a.s_addr); if h == 0 || (h >> 24) == 127 { return nil }
            var buf = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN)); guard inet_ntop(AF_INET, &a, &buf, socklen_t(INET_ADDRSTRLEN)) != nil else { return nil }
            return String(decoding: buf.prefix(while: { $0 != 0 }).map(UInt8.init), as: UTF8.self)
        }
        if (ini.insi_vflag & UInt8(INI_IPV6)) != 0 {
            var a = ini.insi_faddr.ina_6; var buf = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
            guard inet_ntop(AF_INET6, &a, &buf, socklen_t(INET6_ADDRSTRLEN)) != nil else { return nil }
            let s = String(decoding: buf.prefix(while: { $0 != 0 }).map(UInt8.init), as: UTF8.self)
            return (s == "::" || s == "::1" || s.hasPrefix("::ffff:127.")) ? nil : s
        }
        return nil
    }

    private nonisolated static func pidList(_ call: (UnsafeMutableRawPointer?, Int32) -> Int32) -> [pid_t] {
        let exp = call(nil, 0); guard exp > 0 else { return [] }
        var pids = [pid_t](repeating: 0, count: Int(exp) + 32)
        let n = pids.withUnsafeMutableBytes { call($0.baseAddress, Int32($0.count)) }
        return n > 0 ? Array(pids.prefix(Int(n))) : []
    }
    private nonisolated static func procPath(_ pid: pid_t) -> String? {
        var buf = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN)); let len = proc_pidpath(pid, &buf, UInt32(buf.count))
        return len > 0 ? String(decoding: buf.prefix(Int(len)), as: UTF8.self) : nil
    }
    private nonisolated static func procName(_ pid: pid_t) -> String { procPath(pid).map { URL(filePath: $0).lastPathComponent } ?? "pid \(pid)" }
}

@_silgen_name("responsibility_get_pid_responsible_for_pid")
private func responsiblePID(_ pid: pid_t) -> pid_t

/// In-process replacement for `/usr/bin/nettop` using Apple's `NetworkStatistics.framework`.
/// Eliminates the macOS `nettop` stdin-EOF ~147% CPU spin loop, orphan PID-1 zombie leaks on crash/quit,
/// PTY allocation, and whole-system CSV serialization — querying counts strictly for Cloak's PID tree (~0.1–0.2% CPU).
private final class InProcessNStatWatcher: @unchecked Sendable {
    typealias SourceRef = UnsafeMutableRawPointer
    typealias ManagerRef = UnsafeMutableRawPointer
    typealias AddedBlock = @convention(block) (SourceRef, UnsafeMutableRawPointer?) -> Void
    typealias EventBlock = @convention(block) () -> Void
    typealias DictBlock = @convention(block) (CFDictionary) -> Void

    private struct API: @unchecked Sendable {
        let create: @convention(c) (CFAllocator?, DispatchQueue, @escaping AddedBlock) -> ManagerRef?
        let addTCP: @convention(c) (ManagerRef, UInt64, UInt64) -> Int32
        let addUDP: @convention(c) (ManagerRef, UInt64, UInt64) -> Int32
        let destroy: @convention(c) (ManagerRef) -> Void
        let setRemoved: @convention(c) (SourceRef, @escaping EventBlock) -> Void
        let setDesc: @convention(c) (SourceRef, @escaping DictBlock) -> Void
        let setCounts: @convention(c) (SourceRef, @escaping DictBlock) -> Void
        let queryDesc: @convention(c) (SourceRef) -> Void
        let queryCounts: @convention(c) (SourceRef) -> Void
        let copyCounts: (@convention(c) (SourceRef) -> Unmanaged<CFDictionary>?)?

        static let shared: API? = {
            guard let h = dlopen("/System/Library/PrivateFrameworks/NetworkStatistics.framework/NetworkStatistics", RTLD_LAZY) else { return nil }
            func sym<T>(_ name: String) -> T? { dlsym(h, name).map { unsafeBitCast($0, to: T.self) } }
            guard let create: @convention(c) (CFAllocator?, DispatchQueue, @escaping AddedBlock) -> ManagerRef? = sym("NStatManagerCreate"),
                  let addTCP: @convention(c) (ManagerRef, UInt64, UInt64) -> Int32 = sym("NStatManagerAddAllTCPWithFilter"),
                  let addUDP: @convention(c) (ManagerRef, UInt64, UInt64) -> Int32 = sym("NStatManagerAddAllUDPWithFilter"),
                  let destroy: @convention(c) (ManagerRef) -> Void = sym("NStatManagerDestroy"),
                  let setRemoved: @convention(c) (SourceRef, @escaping EventBlock) -> Void = sym("NStatSourceSetRemovedBlock"),
                  let setDesc: @convention(c) (SourceRef, @escaping DictBlock) -> Void = sym("NStatSourceSetDescriptionBlock"),
                  let setCounts: @convention(c) (SourceRef, @escaping DictBlock) -> Void = sym("NStatSourceSetCountsBlock"),
                  let queryDesc: @convention(c) (SourceRef) -> Void = sym("NStatSourceQueryDescription"),
                  let queryCounts: @convention(c) (SourceRef) -> Void = sym("NStatSourceQueryCounts") else { return nil }
            let copyCounts: (@convention(c) (SourceRef) -> Unmanaged<CFDictionary>?)? = sym("NStatSourceCopyCounts")
            return API(create: create, addTCP: addTCP, addUDP: addUDP, destroy: destroy, setRemoved: setRemoved,
                       setDesc: setDesc, setCounts: setCounts, queryDesc: queryDesc, queryCounts: queryCounts, copyCounts: copyCounts)
        }()
    }

    private final class SourceRecord {
        var pid: pid_t = 0; var name = ""; var isLoopback = false; var rx: UInt64 = 0; var tx: UInt64 = 0
    }

    private let queue = DispatchQueue(label: "sh.regents.cloak.nstat", qos: .utility)
    private var manager: ManagerRef?
    private var stopped = false
    private var live: [UInt: SourceRecord] = [:]
    private var completedTotals: [pid_t: (name: String, rx: UInt64, tx: UInt64)] = [:]

    deinit { if let mgr = manager { manager = nil; API.shared?.destroy(mgr) } }

    func start() -> Bool {
        guard let api = API.shared else { return false }
        return queue.sync {
            if manager != nil { return true }
            stopped = false
            let added: AddedBlock = { [weak self] src, _ in
                guard let self, !self.stopped else { return }
                let key = UInt(bitPattern: src)
                let rec = SourceRecord()
                self.live[key] = rec
                api.setDesc(src) { [weak self, weak rec] cfDict in
                    guard let self, !self.stopped, let rec, let d = cfDict as? [String: Any] else { return }
                    if let p = (d["processID"] as? NSNumber)?.int32Value, p > 0 { rec.pid = p }
                    if let n = d["processName"] as? String, !n.isEmpty { rec.name = n }
                    rec.isLoopback = ((d["ifLoopback"] as? NSNumber)?.intValue ?? 0) != 0 || Self.isLoopbackSockaddr(d["remoteAddress"] as? Data)
                    if let rx = (d["rxBytes"] as? NSNumber)?.uint64Value { rec.rx = max(rec.rx, rx) }
                    if let tx = (d["txBytes"] as? NSNumber)?.uint64Value { rec.tx = max(rec.tx, tx) }
                }
                api.setCounts(src) { [weak self, weak rec] cfDict in
                    guard let self, !self.stopped, let rec, let d = cfDict as? [String: Any] else { return }
                    if let rx = (d["rxBytes"] as? NSNumber)?.uint64Value { rec.rx = max(rec.rx, rx) }
                    if let tx = (d["txBytes"] as? NSNumber)?.uint64Value { rec.tx = max(rec.tx, tx) }
                }
                api.setRemoved(src) { [weak self] in
                    guard let self, !self.stopped, let old = self.live.removeValue(forKey: key) else { return }
                    if let d = api.copyCounts?(src)?.takeRetainedValue() as? [String: Any] {
                        if let rx = (d["rxBytes"] as? NSNumber)?.uint64Value { old.rx = max(old.rx, rx) }
                        if let tx = (d["txBytes"] as? NSNumber)?.uint64Value { old.tx = max(old.tx, tx) }
                    }
                    if !old.isLoopback && old.pid > 0 && (old.rx > 0 || old.tx > 0) {
                        let cur = self.completedTotals[old.pid] ?? (old.name, 0, 0)
                        self.completedTotals[old.pid] = (old.name.isEmpty ? cur.name : old.name, cur.rx &+ old.rx, cur.tx &+ old.tx)
                    }
                }
                api.queryDesc(src)
            }
            guard let mgr = api.create(kCFAllocatorDefault, queue, added) else { return false }
            guard api.addTCP(mgr, 0, 0) != 0, api.addUDP(mgr, 0, 0) != 0 else { api.destroy(mgr); return false }
            manager = mgr
            return true
        }
    }

    func poll(watchedPIDs: Set<pid_t>) -> (rows: [pid_t: NetworkTrafficMonitor.NettopRow], active: Bool) {
        guard let api = API.shared else { return ([:], false) }
        return queue.sync {
            guard !stopped, manager != nil else { return ([:], false) }
            completedTotals = completedTotals.filter { watchedPIDs.contains($0.key) }
            var agg = completedTotals
            for (key, rec) in live where !rec.isLoopback && watchedPIDs.contains(rec.pid) {
                let cur = agg[rec.pid] ?? (rec.name, 0, 0)
                agg[rec.pid] = (rec.name.isEmpty ? cur.name : rec.name, cur.rx &+ rec.rx, cur.tx &+ rec.tx)
                if let ptr = UnsafeMutableRawPointer(bitPattern: key) { api.queryCounts(ptr) }
            }
            var rows: [pid_t: NetworkTrafficMonitor.NettopRow] = [:]
            rows.reserveCapacity(agg.count)
            for (pid, v) in agg {
                rows[pid] = NetworkTrafficMonitor.NettopRow(name: v.name.isEmpty ? "pid \(pid)" : v.name, pid: pid, bytesIn: v.rx, bytesOut: v.tx)
            }
            return (rows, true)
        }
    }

    func stop() {
        queue.sync {
            stopped = true
            if let mgr = manager { manager = nil; API.shared?.destroy(mgr) }
            live.removeAll(); completedTotals.removeAll()
        }
    }

    private static func isLoopbackSockaddr(_ data: Data?) -> Bool {
        guard let data, data.count >= 8 else { return false }
        let b = [UInt8](data)
        let fam = b[1]
        if fam == UInt8(AF_INET) { return b[4] == 127 }
        if fam == UInt8(AF_INET6), b.count >= 24 {
            let isV6Loopback = b[8..<23].allSatisfy { $0 == 0 } && b[23] == 1
            let isV4MappedLoopback = b[8..<18].allSatisfy { $0 == 0 } && b[18] == 0xFF && b[19] == 0xFF && b[20] == 127
            return isV6Loopback || isV4MappedLoopback
        }
        return false
    }
}
