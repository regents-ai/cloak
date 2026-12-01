#if DARKBLOOM
import AppKit
import CloakDarkbloom
import Foundation
import IOKit.ps

/// Event-driven macOS host condition monitor for Darkbloom QoS guardrails.
/// Subscribes purely to OS notifications (IOKit power-source changes, Low Power
/// Mode, thermal pressure, display/system wake, clock changes, and Cloak QoS
/// settings) — zero polling loops and zero timer wakeups under default settings.
@MainActor
final class DarkbloomQoSMonitor {
    private final class PowerCallbackBox: @unchecked Sendable {
        let continuation: AsyncStream<Void>.Continuation

        init(continuation: AsyncStream<Void>.Continuation) {
            self.continuation = continuation
        }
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

        let (stream, continuation) = AsyncStream.makeStream(
            of: Void.self,
            bufferingPolicy: .bufferingNewest(1)
        )
        self.continuation = continuation

        // 1. IOKit AC/battery power-source change callback on the main run loop.
        let box = PowerCallbackBox(continuation: continuation)
        let retained = Unmanaged.passRetained(box)
        if let unmanagedSource = IOPSNotificationCreateRunLoopSource(
            { context in
                guard let context else { return }
                let callbackBox = Unmanaged<PowerCallbackBox>.fromOpaque(context).takeUnretainedValue()
                callbackBox.continuation.yield(())
            },
            retained.toOpaque()
        ) {
            let source = unmanagedSource.takeRetainedValue()
            CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
            self.powerRunLoopSource = source
            self.powerCallbackBox = retained
        } else {
            retained.release()
        }

        // 2. ProcessInfo thermal pressure, Low Power Mode, and clock/day changes.
        let defaultNames: [Notification.Name] = [
            ProcessInfo.thermalStateDidChangeNotification,
            .NSProcessInfoPowerStateDidChange,
            .NSSystemClockDidChange,
            .NSCalendarDayChanged,
        ]
        for name in defaultNames {
            let token = NotificationCenter.default.addObserver(
                forName: name,
                object: nil,
                queue: .main
            ) { [continuation] _ in
                continuation.yield(())
            }
            defaultCenterObservers.append(token)
        }

        // 3. System wake & display sleep/wake transitions.
        let workspaceNames: [Notification.Name] = [
            NSWorkspace.didWakeNotification,
            NSWorkspace.screensDidSleepNotification,
            NSWorkspace.screensDidWakeNotification,
        ]
        for name in workspaceNames {
            let token = NSWorkspace.shared.notificationCenter.addObserver(
                forName: name,
                object: nil,
                queue: .main
            ) { [continuation] _ in
                continuation.yield(())
            }
            workspaceObservers.append(token)
        }

        // 4. Live QoS policy mutations in AppSettings (toggling guardrails or quiet hours).
        settingsTask = Task { @MainActor [settings, continuation] in
            var first = true
            for await _ in Observations({
                (
                    settings.servingPauseOnBattery,
                    settings.servingPauseOnHighThermal,
                    settings.servingQuietHoursEnabled,
                    settings.servingQuietStartHour,
                    settings.servingQuietEndHour,
                    settings.servingInUseComputePercent,
                    settings.servingInUseMaxRAMGB,
                    settings.servingIdleAfterMinutes
                )
            }) {
                if first {
                    first = false
                    continue
                }
                continuation.yield(())
            }
        }

        mode.startBackgroundQoSMonitoring(signals: stream)
    }

    func stop(mode: DarkbloomMode? = nil) {
        guard started else { return }
        started = false

        if let source = powerRunLoopSource {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .commonModes)
            CFRunLoopSourceInvalidate(source)
            powerRunLoopSource = nil
        }
        powerCallbackBox?.release()
        powerCallbackBox = nil

        for token in defaultCenterObservers {
            NotificationCenter.default.removeObserver(token)
        }
        defaultCenterObservers.removeAll()

        for token in workspaceObservers {
            NSWorkspace.shared.notificationCenter.removeObserver(token)
        }
        workspaceObservers.removeAll()

        settingsTask?.cancel()
        settingsTask = nil

        continuation?.finish()
        continuation = nil

        mode?.stopBackgroundQoSMonitoring()
    }
}
#endif
