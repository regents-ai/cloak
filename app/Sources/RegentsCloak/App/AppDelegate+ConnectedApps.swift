import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor

extension AppDelegate {
    /// Opens the Connected Apps door while Cloak is Running or any no-VM route is available, closing it otherwise.
    func turnDoor() {
        let settings = AppSettings.standard, profile = settings.securityProfile
        let isNoVMRoute: (Door.MacRoute) -> Bool = { route in
            guard AppSettings.doorRouteRefusal(for: route, in: .standard) == nil else { return false }
            return switch route {
            case .local: true
            case .near: !settings.nearTor
            case .venice, .surplus, .orbioIncognito, .orbioGateway: !settings.tokenTor
            case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .openGradientPrivate, .openGradientVerified: true
            case .tempo, .zkapi: false
            }
        }
        let appNoVMReady = door.apps.contains {
            !$0.policy.isPaused && (isNoVMRoute(door.effectiveRoute(for: $0)) || $0.policy.allowedAlternatives.contains(where: isNoVMRoute))
        }
        let shouldOpen = supervisor.phase.state != .stopping
            && (!Places.isWalletPreview || !settings.doorPaused)
            && (supervisor.phase == .running || isNoVMRoute(settings.doorPayment.macRoute) || appNoVMReady || !door.apps.isEmpty || !profile.allowsAnyCloud)
        doorTurn = Task { [door, last = doorTurn] in
            await last?.value
            if shouldOpen { await door.open() } else { await door.close() }
        }
    }
}
