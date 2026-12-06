import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor

/// The door Connected Apps send through.
extension AppDelegate {
    /// Opens the door while Cloak is Running (or while the default rail OR any
    /// connected app's configured route is an allowed no-VM rail), or moves it
    /// to a new port, and closes it otherwise.
    func turnDoor() {
        let settings = AppSettings.standard
        let profile = settings.securityProfile
        let isNoVMRoute: (Door.MacRoute) -> Bool = { route in
            guard AppSettings.doorRouteRefusal(for: route, in: .standard) == nil else { return false }
            switch route {
            case .local: return true
            case .near: return !settings.nearTor
            case .venice, .surplus: return !settings.tokenTor
            case .tempo, .zkapi: return false
            }
        }
        let defaultNoVMReady = isNoVMRoute(settings.doorPayment.macRoute)
        let appNoVMReady = door.apps.contains { app in
            guard !app.policy.isPaused else { return false }
            let primary = door.effectiveRoute(for: app)
            return isNoVMRoute(primary) || app.policy.allowedAlternatives.contains(where: isNoVMRoute)
        }
        let shouldOpen = supervisor.phase.state != .stopping
            && (!Places.isWalletPreview || !settings.doorPaused)
            && (supervisor.phase == .running || defaultNoVMReady || appNoVMReady || !door.apps.isEmpty || !profile.allowsAnyCloud)
        doorTurn = Task { [door, last = doorTurn] in
            await last?.value
            if shouldOpen { await door.open() } else { await door.close() }
        }
    }
}
