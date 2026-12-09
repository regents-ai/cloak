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
            case .venice, .surplus: !settings.tokenTor
            case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes: true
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
    static func hermesModelProfile(for settings: AppSettings = .standard) -> AgentAutoWirer.HermesModelProfile {
        let forced = settings.doorModel.trimmingCharacters(in: .whitespacesAndNewlines)
        let route = settings.doorPayment.macRoute
        let model: String = if !forced.isEmpty { forced } else {
            switch route {
            case .local: settings.externalLocalSelection?.modelID ?? settings.answerModel ?? "cloak"
            case .near: settings.nearModel
            case .venice: settings.veniceModel?.id ?? "cloak"
            case .surplus: settings.surplusModel?.id ?? "cloak"
            case .tempo, .zkapi: settings.vModel ?? "cloak"
            default: "cloak"
            }
        }
        let low = model.lowercased()
        let ctx = route == .local ? 32_768 : (["claude", "gemini", "deepseek-v4"].contains(where: low.contains) ? 200_000 : 128_000)
        let vision = ["vl", "vision", "4o", "sonnet", "opus", "gemini", "gemma-4", "qwen3.5", "pixtral"].contains(where: low.contains)
        let reasoning = ["r1", "o1", "o3", "o4", "reason", "think", "qwen3", "deepseek", "opus", "sonnet"].contains(where: low.contains)
        return AgentAutoWirer.HermesModelProfile(defaultModel: model, contextLength: ctx, maxTokens: 8_192, supportsVision: vision, supportsTools: true, supportsReasoning: reasoning, includeCloakMcp: true)
    }
    func syncWiredHermesIfNeeded() {
        let baseURL = door.baseURL, openAIBaseURL = door.address, profile = Self.hermesModelProfile()
        Task.detached(priority: .utility) { _ = try? AgentAutoWirer.syncHermesProfile(baseURL: baseURL, openAIBaseURL: openAIBaseURL, profile: profile) }
    }
}
