import Darwin
import Foundation

public struct Memory: Sendable, Equatable {
    public struct Part: Sendable, Equatable {
        public var name: String
        public var footprint: UInt64?
    }

    public var parts: [Part]

    public var total: UInt64? {
        parts.reduce(0) { total, part in total.flatMap { t in part.footprint.map { t + $0 } } }
    }

    var detail: String {
        let each = parts.map { "\($0.name) \($0.footprint.map(Self.text) ?? "cannot be read")" }
        return "memory: \(each.joined(separator: ", ")); \(total.map { "\(Self.text($0)) in all" } ?? "no total, as a part cannot be read")"
    }

    public static func text(_ bytes: UInt64) -> String { Int64(bytes).formatted(.byteCount(style: .memory)) }
    static let virtualMachine = "com.apple.Virtualization.VirtualMachine"

    @concurrent public static func readAsync(guest: Bool) async -> Memory { read(guest: guest) }

    static func read(guest: Bool) -> Memory {
        let app = getpid()
        var parts = [part("app", app)!]
        if let started = list({ proc_listchildpids(app, $0, $1) }) { parts += started.compactMap { part(name(of: $0), $0) } }
        else { parts.append(Part(name: "processes it started", footprint: nil)) }
        let machines = virtualMachines(for: app)?.compactMap { part("virtual machine", $0) }
        if let machines, !machines.isEmpty || !guest { parts += machines }
        else { parts.append(Part(name: "virtual machine", footprint: nil)) }
        return Memory(parts: parts)
    }

    private static func part(_ name: String, _ pid: pid_t) -> Part? {
        var usage = rusage_info_v4()
        let (read, err) = withUnsafeMutablePointer(to: &usage) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { (proc_pid_rusage(pid, RUSAGE_INFO_V4, $0), errno) }
        }
        return read == 0 ? Part(name: name, footprint: usage.ri_phys_footprint) : (err == ESRCH ? nil : Part(name: name, footprint: nil))
    }

    private static func virtualMachines(for pid: pid_t) -> [pid_t]? {
        let owner = responsibleProcess(pid)
        guard owner > 0 else { return nil }
        return list { proc_listallpids($0, $1) }?.filter { responsibleProcess($0) == owner && path(of: $0)?.hasSuffix("/" + virtualMachine) == true }
    }

    private static func list(_ call: (UnsafeMutableRawPointer?, Int32) -> Int32) -> [pid_t]? {
        let expected = call(nil, 0); guard expected >= 0 else { return nil }
        var pids = [pid_t](repeating: 0, count: Int(expected) + 32)
        let count = pids.withUnsafeMutableBytes { call($0.baseAddress, Int32($0.count)) }
        return count >= 0 ? Array(pids.prefix(Int(count))) : nil
    }

    private static func path(of pid: pid_t) -> String? {
        var buf = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN))
        let len = proc_pidpath(pid, &buf, UInt32(buf.count))
        return len > 0 ? String(decoding: buf.prefix(Int(len)), as: UTF8.self) : nil
    }

    private static func name(of pid: pid_t) -> String { path(of: pid).map { URL(filePath: $0).lastPathComponent } ?? "process \(pid)" }
}

@_silgen_name("responsibility_get_pid_responsible_for_pid")
private func responsibleProcess(_ pid: pid_t) -> pid_t
