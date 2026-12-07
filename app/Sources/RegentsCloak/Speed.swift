import AppKit
import os

/// Launch and window-draw timing logger and Instruments signposts.
@MainActor
enum Speed {
    private static let log = Logger(subsystem: "sh.regents.cloak.app", category: "speed")
    private static let signposts = OSSignposter(subsystem: "sh.regents.cloak.app", category: "speed")

    private static let processStart: Date = {
        var info = kinfo_proc(), size = MemoryLayout<kinfo_proc>.stride, name = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        guard sysctl(&name, UInt32(name.count), &info, &size, nil, 0) == 0 else { return Date() }
        let start = info.kp_proc.p_starttime
        return Date(timeIntervalSince1970: TimeInterval(start.tv_sec) + TimeInterval(start.tv_usec) / 1_000_000)
    }()

    static func millisecondsSinceLaunch() -> Double { Date().timeIntervalSince(processStart) * 1000 }

    static func sinceLaunch(_ event: String) {
        log.notice("\(event, privacy: .public): \(Int(millisecondsSinceLaunch().rounded()), privacy: .public) ms after launch")
    }

    static func untilDrawn(_ event: @escaping @autoclosure () -> String) {
        let clock = ContinuousClock(), began = clock.now, interval = signposts.beginInterval("drawn")
        DispatchQueue.main.async {
            DispatchQueue.main.async {
                let elapsed = clock.now - began, event = event()
                signposts.endInterval("drawn", interval, "\(event, privacy: .public)")
                let ms = Int((Double(elapsed.components.seconds) * 1000 + Double(elapsed.components.attoseconds) / 1e15).rounded())
                log.notice("\(event, privacy: .public): \(ms, privacy: .public) ms")
            }
        }
    }
}
