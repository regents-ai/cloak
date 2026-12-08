import AppKit
import CloakDarkbloom
import Foundation
import IOKit.ps

/// Event-driven macOS host condition monitor for idle compute QoS guardrails (zero polling).
@MainActor
final class DarkbloomQoSMonitor {
    private final class PowerCallbackBox: @unchecked Sendable {
        let onEvent: @Sendable () -> Void
        init(onEvent: @escaping @Sendable () -> Void) { self.onEvent = onEvent }
    }

    private var darkbloomCont: AsyncStream<Void>.Continuation?
    private var sglCont: AsyncStream<Void>.Continuation?
    private var powerRunLoopSource: CFRunLoopSource?
    private var powerCallbackBox: Unmanaged<PowerCallbackBox>?
    private var defaultCenterObservers: [NSObjectProtocol] = []
    private var workspaceObservers: [NSObjectProtocol] = []
    private var settingsTask: Task<Void, Never>?
    private var started = false

    func attachSGL(_ mode: SGLNodeMode, settings: AppSettings = .standard) {
        let (stream, cont) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        sglCont?.finish(); sglCont = cont
        mode.startBackgroundQoSMonitoring(signals: stream)
        ensureStarted(settings: settings)
    }

    #if DARKBLOOM
    func start(mode: DarkbloomMode, settings: AppSettings = .standard) {
        guard Darkbloom.systemFits else { return }
        let (stream, cont) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        darkbloomCont?.finish(); darkbloomCont = cont
        mode.startBackgroundQoSMonitoring(signals: stream)
        ensureStarted(settings: settings)
    }
    #endif

    private func ensureStarted(settings: AppSettings) {
        guard !started else { return }
        started = true
        let emit: @Sendable () -> Void = { [weak self] in
            Task { @MainActor in self?.darkbloomCont?.yield(()); self?.sglCont?.yield(()) }
        }
        let retained = Unmanaged.passRetained(PowerCallbackBox(onEvent: emit))
        if let unmanagedSource = IOPSNotificationCreateRunLoopSource({ ctx in
            guard let ctx else { return }
            Unmanaged<PowerCallbackBox>.fromOpaque(ctx).takeUnretainedValue().onEvent()
        }, retained.toOpaque()) {
            let source = unmanagedSource.takeRetainedValue()
            CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
            powerRunLoopSource = source; powerCallbackBox = retained
        } else { retained.release() }

        for name in [ProcessInfo.thermalStateDidChangeNotification, .NSProcessInfoPowerStateDidChange, .NSSystemClockDidChange, .NSCalendarDayChanged] {
            defaultCenterObservers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { _ in emit() })
        }
        for name in [NSWorkspace.didWakeNotification, NSWorkspace.screensDidSleepNotification, NSWorkspace.screensDidWakeNotification] {
            workspaceObservers.append(NSWorkspace.shared.notificationCenter.addObserver(forName: name, object: nil, queue: .main) { _ in emit() })
        }
        settingsTask = Task { @MainActor [settings] in
            var first = true
            for await _ in Observations({
                (settings.servingPauseOnBattery, settings.servingPauseOnHighThermal, settings.servingQuietHoursEnabled,
                 settings.servingQuietStartHour, settings.servingQuietEndHour, settings.servingInUseComputePercent,
                 settings.servingInUseMaxRAMGB, settings.servingIdleAfterMinutes)
            }) {
                if first { first = false; continue }
                emit()
            }
        }
    }

    func stop(darkbloom: DarkbloomMode? = nil, sgl: SGLNodeMode? = nil) {
        guard started else { return }
        started = false
        if let source = powerRunLoopSource { CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .commonModes); CFRunLoopSourceInvalidate(source); powerRunLoopSource = nil }
        powerCallbackBox?.release(); powerCallbackBox = nil
        defaultCenterObservers.forEach(NotificationCenter.default.removeObserver); defaultCenterObservers.removeAll()
        workspaceObservers.forEach(NSWorkspace.shared.notificationCenter.removeObserver); workspaceObservers.removeAll()
        settingsTask?.cancel(); settingsTask = nil
        darkbloomCont?.finish(); darkbloomCont = nil
        sglCont?.finish(); sglCont = nil
        #if DARKBLOOM
        darkbloom?.stopBackgroundQoSMonitoring()
        #endif
        sgl?.stopBackgroundQoSMonitoring()
    }
}
