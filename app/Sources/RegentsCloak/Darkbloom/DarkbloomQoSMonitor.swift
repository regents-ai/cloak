#if DARKBLOOM
import AppKit
import CloakDarkbloom
import Foundation
import IOKit.ps

/// Event-driven macOS host condition monitor for Darkbloom QoS guardrails (zero polling).
@MainActor
final class DarkbloomQoSMonitor {
    private final class PowerCallbackBox: @unchecked Sendable {
        let continuation: AsyncStream<Void>.Continuation
        init(continuation: AsyncStream<Void>.Continuation) { self.continuation = continuation }
    }

    private var continuation: AsyncStream<Void>.Continuation?
    private var powerRunLoopSource: CFRunLoopSource?
    private var powerCallbackBox: Unmanaged<PowerCallbackBox>?
    private var defaultCenterObservers: [NSObjectProtocol] = []
    private var workspaceObservers: [NSObjectProtocol] = []
    private var settingsTask: Task<Void, Never>?
    private var started = false

    func start(mode: DarkbloomMode, settings: AppSettings = .standard) {
        guard !started, Darkbloom.systemFits else { return }
        started = true
        let (stream, continuation) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        self.continuation = continuation

        let retained = Unmanaged.passRetained(PowerCallbackBox(continuation: continuation))
        if let unmanagedSource = IOPSNotificationCreateRunLoopSource({ ctx in
            guard let ctx else { return }
            Unmanaged<PowerCallbackBox>.fromOpaque(ctx).takeUnretainedValue().continuation.yield(())
        }, retained.toOpaque()) {
            let source = unmanagedSource.takeRetainedValue()
            CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
            powerRunLoopSource = source; powerCallbackBox = retained
        } else { retained.release() }

        for name in [ProcessInfo.thermalStateDidChangeNotification, .NSProcessInfoPowerStateDidChange, .NSSystemClockDidChange, .NSCalendarDayChanged] {
            defaultCenterObservers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [continuation] _ in continuation.yield(()) })
        }
        for name in [NSWorkspace.didWakeNotification, NSWorkspace.screensDidSleepNotification, NSWorkspace.screensDidWakeNotification] {
            workspaceObservers.append(NSWorkspace.shared.notificationCenter.addObserver(forName: name, object: nil, queue: .main) { [continuation] _ in continuation.yield(()) })
        }
        settingsTask = Task { @MainActor [settings, continuation] in
            var first = true
            for await _ in Observations({
                (settings.servingPauseOnBattery, settings.servingPauseOnHighThermal, settings.servingQuietHoursEnabled,
                 settings.servingQuietStartHour, settings.servingQuietEndHour, settings.servingInUseComputePercent,
                 settings.servingInUseMaxRAMGB, settings.servingIdleComputePercent, settings.servingIdleAfterMinutes)
            }) {
                if first { first = false; continue }
                continuation.yield(())
            }
        }
        mode.startBackgroundQoSMonitoring(signals: stream)
    }

    func stop(mode: DarkbloomMode? = nil) {
        guard started else { return }
        started = false
        if let source = powerRunLoopSource { CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .commonModes); CFRunLoopSourceInvalidate(source); powerRunLoopSource = nil }
        powerCallbackBox?.release(); powerCallbackBox = nil
        defaultCenterObservers.forEach(NotificationCenter.default.removeObserver); defaultCenterObservers.removeAll()
        workspaceObservers.forEach(NSWorkspace.shared.notificationCenter.removeObserver); workspaceObservers.removeAll()
        settingsTask?.cancel(); settingsTask = nil; continuation?.finish(); continuation = nil
        mode?.stopBackgroundQoSMonitoring()
    }

    isolated deinit { stop() }
}
#endif
