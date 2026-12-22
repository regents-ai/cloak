import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor

extension Door.MacRoute {
    @MainActor
    func runsWithoutVM(in settings: AppSettings) -> Bool {
        guard AppSettings.doorRouteRefusal(for: self, in: .standard) == nil else { return false }
        return switch self {
        case .local: true
        case .near: !settings.nearTor
        case .orbioIncognito, .orbioGateway: !settings.orbioTor
        case .pearl: !settings.pearlTor
        case .gray: !settings.grayViaTor
        case .venice, .surplus, .boundlessX402, .boundlessKey,
             .phala, .openGradientPrivate, .openGradientVerified:
            !settings.tokenTor
        case .primeInference: !settings.primeTor
        case .openRouter, .engy, .deepInfra, .akashMl,
             .malibu, .antseed, .chutes, .blackthorn:
            true
        case .tempo, .zkapi: false
        }
    }
}

extension AppDelegate {
    /// Opens the Connected Apps door while Cloak is Running or any no-VM route is available, closing it otherwise.
    func turnDoor() {
        let settings = AppSettings.standard, profile = settings.securityProfile
        let isNoVMRoute: (Door.MacRoute) -> Bool = { $0.runsWithoutVM(in: settings) }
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

    func currentPrimeModelProfile() -> AgentAutoWirer.PrimeModelProfile {
        let s = AppSettings.standard, app = door.apps.first { $0.name == "Prime Agent" }
        let cand: Door.MacRoute = (app?.policy.localOnly == true) ? .local : (app?.policy.route ?? s.doorPayment.macRoute)
        let allowed = cand == .boundlessX402
            || cand == .boundlessKey
            || AppSettings.doorRouteRefusal(for: cand, in: .standard) == nil
        let route: Door.MacRoute = allowed ? cand : .local
        let ov = (app?.policy.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
        let dm = { let v = s.doorModel.trimmingCharacters(in: .whitespacesAndNewlines); return v.isEmpty ? nil : v }()
        switch route {
        case .local:
            if let ext = s.externalLocalSelection {
                let mid = ov ?? ext.modelID, kind = DiscoveredLocalModel.ServerKind(rawValue: ext.serverName) ?? .ollama
                return .resolve(
                    routeTitle: route.providerName, isLocal: true, isNear: false, modelID: mid,
                    externalCaps: LocalModelCatalog.externalCapabilities(
                        server: kind, modelID: mid, discoveredSupportsVideo: ext.supportsVideo
                    )
                )
            }
            let mid = ov ?? s.answerModel ?? dm
            return .resolve(routeTitle: route.providerName, isLocal: true, isNear: false, modelID: mid, localRecord: LocalModelCatalog.builtInRecord(for: mid))
        case .near:
            let mid = ov ?? dm ?? s.nearModel
            let m = (madeChat?.nearMode.models ?? NearModel.defaultCatalog).first { $0.id == mid }
            return .resolve(routeTitle: route.providerName, isLocal: false, isNear: true, modelID: mid, nearModel: m)
        case .venice: return .resolve(routeTitle: route.providerName, isLocal: false, isNear: false, modelID: ov ?? dm ?? s.veniceModel?.id)
        case .surplus: return .resolve(routeTitle: route.providerName, isLocal: false, isNear: false, modelID: ov ?? dm ?? s.surplusModel?.id)
        case .boundlessX402: return .resolve(routeTitle: route.providerName, isLocal: false, isNear: false, modelID: ov)
        case .pearl, .blackthorn, .gray, .phala, .boundlessKey, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .malibu, .chutes,
             .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified:
            let compatID = PayProvider.allCases.first(where: { $0.macRoute == route }).map { s.compatModel(for: $0) }
            let resolved = (compatID?.isEmpty == false) ? compatID : nil
            return .resolve(routeTitle: route.providerName, isLocal: false, isNear: false, modelID: ov ?? dm ?? resolved)
        default: return .resolve(routeTitle: route.providerName, isLocal: false, isNear: false, modelID: ov ?? dm ?? s.vModel)
        }
    }

    func syncPrimeAgentProfileIfWired() {
        let url = door.address, prof = currentPrimeModelProfile()
        Task.detached(priority: .utility) { _ = try? AgentAutoWirer.syncPrimeAgentProfile(openAIBaseURL: url, profile: prof) }
    }
}
