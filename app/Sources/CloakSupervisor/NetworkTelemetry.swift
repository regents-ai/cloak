import Darwin
import Foundation
import Observation
import os

/// Independent OS-level network traffic watcher for Cloak's process tree (always active in all security profiles).
@MainActor @Observable
public final class NetworkTrafficMonitor {
    public enum TorState: String, Sendable, Equatable { case on, starting, off }
    public enum PolicyVerdict: String, Sendable, Equatable {
        case quiet, torActive, directActive, authorizedProvisioning, torOnlyDirectLeak, localOnlyLeak, offlineSessionLeak
        public var isAnomaly: Bool { self == .localOnlyLeak || self == .torOnlyDirectLeak || self == .offlineSessionLeak }
    }
    public struct ExternalSocket: Sendable, Equatable, Identifiable {
        public let pid: pid_t; public let processName, remoteAddress: String; public let remotePort: UInt16; public let isTor: Bool
        public var id: String { "\(pid):\(remoteAddress):\(remotePort)" }
        public init(pid: pid_t, processName: String, remoteAddress: String, remotePort: UInt16, isTor: Bool) {
            self.pid = pid; self.processName = processName; self.remoteAddress = remoteAddress; self.remotePort = remotePort; self.isTor = isTor
        }
    }
    public struct ProcessSample: Sendable, Equatable, Identifiable {
        public let pid: pid_t; public let name: String; public let isTor: Bool
        public let uploadBps, downloadBps, totalUpload, totalDownload: UInt64; public let externalSocketCount: Int
        public var id: pid_t { pid }
    }
    public struct PolicyInput: Sendable, Equatable {
        public let profileRaw: String; public let cloudTorRunning, cloudTorStarting, walletTorRunning, walletTorStarting: Bool
        public let knownTorPIDs: Set<pid_t>; public let provisioningActive, offlineSessionEnforced: Bool
        public init(
            profileRaw: String, cloudTorRunning: Bool, cloudTorStarting: Bool, walletTorRunning: Bool,
            walletTorStarting: Bool, knownTorPIDs: Set<pid_t>, provisioningActive: Bool = false, offlineSessionEnforced: Bool = false
        ) {
            self.profileRaw = profileRaw; self.cloudTorRunning = cloudTorRunning; self.cloudTorStarting = cloudTorStarting
            self.walletTorRunning = walletTorRunning; self.walletTorStarting = walletTorStarting; self.knownTorPIDs = knownTorPIDs
            self.provisioningActive = provisioningActive; self.offlineSessionEnforced = offlineSessionEnforced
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
        public static let idle = Snapshot(
            timestamp: .distantPast, uploadBps: 0, downloadBps: 0, torUploadBps: 0, torDownloadBps: 0, directUploadBps: 0, directDownloadBps: 0,
            totalUploadBytes: 0, totalDownloadBytes: 0, torTotalUploadBytes: 0, torTotalDownloadBytes: 0, directTotalUploadBytes: 0, directTotalDownloadBytes: 0,
            txHistory: Array(repeating: 0, count: historyLength), rxHistory: Array(repeating: 0, count: historyLength),
            torState: .off, cloudTorRunning: false, walletTorRunning: false, policyRaw: "privateCloud",
            verdict: .quiet, anomalyMessage: nil, processes: [], externalSockets: [], watcherActive: false, backend: "nettop -t external + Darwin sockets",
            provisioningActive: false, offlineSessionEnforced: false
        )
    }
    public struct NettopRow: Sendable, Equatable { public let name: String; public let pid: pid_t; public let bytesIn, bytesOut: UInt64 }

    public private(set) var snapshot: Snapshot = .idle
    @ObservationIgnored private var running = false
    @ObservationIgnored private var policyProvider: (@MainActor () -> PolicyInput)?
    @ObservationIgnored private var nettopProcess: Process?
    @ObservationIgnored private var stdinPipe: Pipe?
    @ObservationIgnored private var nextRespawnAt: Date = .distantPast
    @ObservationIgnored private var respawnBackoff: TimeInterval = 5
    @ObservationIgnored private var pollTick: Int = 0
    @ObservationIgnored private var cachedVMPIDs: Set<pid_t> = []
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private let latestFrame = OSAllocatedUnfairLock<[pid_t: NettopRow]>(initialState: [:])
    @ObservationIgnored private let frameReceived = OSAllocatedUnfairLock<Bool>(initialState: false)
    @ObservationIgnored private var prevTotals: [pid_t: (inB: UInt64, outB: UInt64)] = [:]
    @ObservationIgnored private var sessionTotals: [pid_t: (inB: UInt64, outB: UInt64)] = [:]
    @ObservationIgnored private var hasBaseline = false
    @ObservationIgnored private var torTxTotal: UInt64 = 0; @ObservationIgnored private var torRxTotal: UInt64 = 0; @ObservationIgnored private var directTxTotal: UInt64 = 0; @ObservationIgnored private var directRxTotal: UInt64 = 0
    @ObservationIgnored private var txHistory = Array(repeating: UInt64(0), count: Snapshot.historyLength)
    @ObservationIgnored private var rxHistory = Array(repeating: UInt64(0), count: Snapshot.historyLength)
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "net-telemetry")

    @ObservationIgnored private var customProvisioningCount: Int = 0
    public func beginProvisioning() { customProvisioningCount += 1 }
    public func endProvisioning() { customProvisioningCount = max(0, customProvisioningCount - 1) }

    public init() {}

    public func start(policyProvider: @escaping @MainActor () -> PolicyInput) {
        self.policyProvider = policyProvider
        guard !running else { return }
        running = true; spawnNettopWatcher()
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled, let self, self.running else { break }
                await self.sampleOnce()
            }
        }
    }

    public func stop() { running = false; pollTask?.cancel(); pollTask = nil; teardownNettop() }

    private func teardownNettop() {
        frameReceived.withLock { $0 = false }
        if let pipe = stdinPipe { stdinPipe = nil; try? pipe.fileHandleForWriting.close() }
        if let p = nettopProcess { nettopProcess = nil; if p.isRunning { p.terminate() } }
    }

    private func spawnNettopWatcher() {
        teardownNettop()
        nextRespawnAt = Date.now.addingTimeInterval(respawnBackoff)
        respawnBackoff = min(60, respawnBackoff * 2)
        guard FileManager.default.isExecutableFile(atPath: "/usr/bin/nettop") else { return }
        var master: Int32 = -1, slave: Int32 = -1
        guard openpty(&master, &slave, nil, nil, nil) == 0 else { return }
        _ = fcntl(master, F_SETFD, FD_CLOEXEC)
        // Hold an open stdin pipe (never /dev/null): macOS nettop registers a DISPATCH_SOURCE_TYPE_READ on
        // STDIN_FILENO and spins at ~145% CPU on immediate /dev/null EOF in GUI sessions.
        let inPipe = Pipe(), slaveHandle = FileHandle(fileDescriptor: slave, closeOnDealloc: true), p = Process()
        p.executableURL = URL(filePath: "/usr/bin/nettop")
        p.arguments = ["-P", "-x", "-t", "external", "-L", "0", "-s", "1", "-J", "bytes_in,bytes_out"]
        p.standardInput = inPipe; p.standardOutput = slaveHandle; p.standardError = FileHandle.nullDevice
        do { try p.run(); try? slaveHandle.close(); try? inPipe.fileHandleForReading.close() } catch {
            try? slaveHandle.close(); try? inPipe.fileHandleForReading.close(); try? inPipe.fileHandleForWriting.close(); Darwin.close(master); return
        }
        nettopProcess = p; stdinPipe = inPipe
        let frameStore = latestFrame, receivedFlag = frameReceived, readFD = master
        Thread {
            defer { Darwin.close(readFD) }
            var buf = Data(), pending: [pid_t: NettopRow] = [:], chunk = [UInt8](repeating: 0, count: 16_384)
            while true {
                let n = Darwin.read(readFD, &chunk, chunk.count); if n <= 0 { break }
                buf.append(contentsOf: chunk[0..<n])
                while let nl = buf.firstIndex(of: 0x0A) {
                    let line = String(decoding: buf[..<nl], as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                    buf.removeSubrange(...nl)
                    if line.hasPrefix(",bytes_in,bytes_out") {
                        if !pending.isEmpty { let snap = pending; frameStore.withLock { $0 = snap }; receivedFlag.withLock { $0 = true }; pending.removeAll(keepingCapacity: true) }
                    } else if let row = Self.parseNettopLine(line) { pending[row.pid] = row }
                }
            }
        }.start()
    }

    private func sampleOnce() async {
        if nettopProcess?.isRunning != true {
            frameReceived.withLock { $0 = false }
            if Date.now >= nextRespawnAt { spawnNettopWatcher() }
        }
        let policy = policyProvider?() ?? PolicyInput(profileRaw: "privateCloud", cloudTorRunning: false, cloudTorStarting: false, walletTorRunning: false, walletTorStarting: false, knownTorPIDs: [])
        let frame = latestFrame.withLock { $0 }, gotFrame = frameReceived.withLock { $0 }, rootPID = getpid()
        if gotFrame && nettopProcess?.isRunning == true { respawnBackoff = 5 }
        let scanVM = pollTick % 5 == 0; pollTick &+= 1; let prevVMs = cachedVMPIDs
        let (tree, sockets, nextVMs) = await Task.detached(priority: .utility) {
            let (pids, vms) = Self.collectProcessTree(root: rootPID, scanVM: scanVM, cachedVMs: prevVMs)
            return (pids, Self.inspectExternalSockets(for: pids, knownTorPIDs: policy.knownTorPIDs), vms)
        }.value
        cachedVMPIDs = nextVMs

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
                procSamples.append(ProcessSample(pid: pid, name: name, isTor: isTor, uploadBps: dOut, downloadBps: dIn, totalUpload: nextSess.outB, totalDownload: nextSess.inB, externalSocketCount: sc))
            }
        }
        if gotFrame && !hasBaseline { hasBaseline = true }
        let liveSet = Set(tree.keys); prevTotals = prevTotals.filter { liveSet.contains($0.key) }; sessionTotals = sessionTotals.filter { liveSet.contains($0.key) }
        torTxTotal &+= torTxStep; torRxTotal &+= torRxStep; directTxTotal &+= dirTxStep; directRxTotal &+= dirRxStep
        txHistory.removeFirst(); txHistory.append(txStep); rxHistory.removeFirst(); rxHistory.append(rxStep)

        let torState: TorState = (policy.cloudTorRunning || policy.walletTorRunning) ? .on : ((policy.cloudTorStarting || policy.walletTorStarting) ? .starting : .off)
        let effProvisioning = policy.provisioningActive || customProvisioningCount > 0
        let (verdict, anomaly) = Self.evaluatePolicy(
            profileRaw: policy.profileRaw, torState: torState, torBps: torTxStep &+ torRxStep, directBps: dirTxStep &+ dirRxStep,
            externalSockets: sockets, provisioningActive: effProvisioning, offlineSessionEnforced: policy.offlineSessionEnforced
        )
        if verdict.isAnomaly, let anomaly, snapshot.verdict != verdict {
            logger.warning("network policy alert [\(policy.profileRaw, privacy: .public)]: \(anomaly, privacy: .public)")
        }
        procSamples.sort { ($0.uploadBps + $0.downloadBps, $0.externalSocketCount, $0.totalUpload + $0.totalDownload) > ($1.uploadBps + $1.downloadBps, $1.externalSocketCount, $1.totalUpload + $1.totalDownload) }
        snapshot = Snapshot(
            timestamp: .now, uploadBps: txStep, downloadBps: rxStep, torUploadBps: torTxStep, torDownloadBps: torRxStep, directUploadBps: dirTxStep, directDownloadBps: dirRxStep,
            totalUploadBytes: torTxTotal &+ directTxTotal, totalDownloadBytes: torRxTotal &+ directRxTotal,
            torTotalUploadBytes: torTxTotal, torTotalDownloadBytes: torRxTotal, directTotalUploadBytes: directTxTotal, directTotalDownloadBytes: directRxTotal,
            txHistory: txHistory, rxHistory: rxHistory, torState: torState, cloudTorRunning: policy.cloudTorRunning, walletTorRunning: policy.walletTorRunning,
            policyRaw: policy.profileRaw, verdict: verdict, anomalyMessage: anomaly, processes: procSamples, externalSockets: sockets,
            watcherActive: nettopProcess?.isRunning == true || gotFrame, backend: "nettop -t external + Darwin proc_pidfdinfo",
            provisioningActive: effProvisioning, offlineSessionEnforced: policy.offlineSessionEnforced
        )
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
        provisioningActive: Bool = false, offlineSessionEnforced: Bool = false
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
                if provisioningActive { return (.authorizedProvisioning, nil) }
                let t = externalSockets.first.map { "\($0.processName) → \($0.remoteAddress):\($0.remotePort)" } ?? "Cloak process tree"
                return (.localOnlyLeak, "Unexpected external network activity observed while Local Only is enabled (\(t)).")
            }
            return (.quiet, nil)
        }
        if profileRaw == "anonCloud" {
            if directBps > 0 || !directSockets.isEmpty {
                let t = directSockets.first.map { "\($0.processName) → \($0.remoteAddress):\($0.remotePort)" } ?? "non-Tor Cloak process"
                return (.torOnlyDirectLeak, "Non-Tor external traffic observed while Tor Only (zkAPI) is active (\(t)).")
            }
            return (torState == .on || torBps > 0 || !externalSockets.isEmpty) ? (.torActive, nil) : (.quiet, nil)
        }
        if directBps > 0 || !directSockets.isEmpty { return (.directActive, nil) }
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
