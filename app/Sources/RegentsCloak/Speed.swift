import AppKit
import os

/// How long launch and each window take, in the Mac's log
/// (`log show --predicate 'subsystem == "sh.regents.cloak.app" AND category == "speed"'`)
/// and as signpost intervals in Instruments. Nothing here changes what the
/// app does: it reads the clock and writes one line.
@MainActor
enum Speed {
    private static let log = Logger(subsystem: "sh.regents.cloak.app", category: "speed")
    private static let signposts = OSSignposter(subsystem: "sh.regents.cloak.app", category: "speed")

    /// When the kernel started this process, so launch is timed from the
    /// click and not from the first line of the app's own code.
    private static let processStart: Date = {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var name = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        guard sysctl(&name, UInt32(name.count), &info, &size, nil, 0) == 0 else { return Date() }
        let start = info.kp_proc.p_starttime
        return Date(timeIntervalSince1970: TimeInterval(start.tv_sec) + TimeInterval(start.tv_usec) / 1_000_000)
    }()

    /// Milliseconds elapsed since kernel process start (`kinfo_proc.p_starttime`).
    static func millisecondsSinceLaunch() -> Double {
        Date().timeIntervalSince(processStart) * 1000
    }

    /// One line saying how long after the process started `event` happened.
    static func sinceLaunch(_ event: String) {
        let milliseconds = Int(millisecondsSinceLaunch().rounded())
        log.notice("\(event, privacy: .public): \(milliseconds, privacy: .public) ms after launch")
    }

    /// Times from this call until the main thread is free again after the
    /// screen has drawn what the call asked for: two turns of the run loop,
    /// since layout and drawing happen at the end of the first.
    static func untilDrawn(_ event: @escaping @autoclosure () -> String) {
        let clock = ContinuousClock()
        let began = clock.now
        let interval = signposts.beginInterval("drawn")
        DispatchQueue.main.async {
            DispatchQueue.main.async {
                let elapsed = clock.now - began
                let event = event()
                signposts.endInterval("drawn", interval, "\(event, privacy: .public)")
                let milliseconds = Int((Double(elapsed.components.seconds) * 1000 + Double(elapsed.components.attoseconds) / 1e15).rounded())
                log.notice("\(event, privacy: .public): \(milliseconds, privacy: .public) ms")
            }
        }
    }
}
