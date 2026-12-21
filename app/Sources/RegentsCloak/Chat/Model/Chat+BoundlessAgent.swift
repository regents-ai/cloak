import CloakChat
import CloakDoor
import Foundation

extension Chat {
    struct BoundlessTarget: Equatable {
        let rail: BoundlessRail
        let model: String
    }

    func boundlessTarget(in conversation: Conversation? = nil) -> BoundlessTarget? {
        let rail = settings.boundlessRail
        if let conversation {
            guard activePayProvider(for: conversation) == rail.provider, boundlessRail(for: conversation) == rail else { return nil }
        }
        guard let id = resolvedTokenModel(for: rail.provider, conversation: conversation, preferSettingsFallback: true).id,
              !id.isEmpty else { return nil }
        return BoundlessTarget(rail: rail, model: id)
    }

    func boundlessAgentBlock(_ target: BoundlessTarget) -> String? {
        if let refusal = modeRefusal(.token) { return refusal }
        if settings.doorPaused { return "Resume Connected Apps to run an agent." }
        if settings.boundlessRail != target.rail { return "Choose \(target.rail.label) in Cloud → Boundless." }
        switch target.rail {
        case .key:
            if !compatIsReady(.boundlessKey) { return "Add a Boundless API key in Cloud." }
            if compatModels[.boundlessKey]?.contains(where: { $0.id == target.model }) != true {
                return "Choose an available Boundless model."
            }
        case .tempo:
            if !settings.walletTermsAccepted || wallet.presence.address == nil { return "Set up Tempo in Cloud → Boundless." }
            if wallet.lacksFunds { return "Add USDC.e on Tempo." }
        case .base:
            guard let payments = basePayments else { return "Open Boundless in Cloud." }
            if let hint = payments.setupHint { return hint }
            if !payments.models.contains(where: { $0.id == target.model }) { return "Choose an available Boundless model." }
        case .sepolia: return "Base Sepolia is available in Chat."
        }
        return nil
    }

    func beginBoundlessAgent(_ target: BoundlessTarget, project: Bool, door: Door) -> Door.AgentPass? {
        guard let payments = basePayments, boundlessAgentBlock(target) == nil else { return nil }
        let verification = payments.verificationID, profile = settings.effectiveSecurityProfile
        let keyID = boundlessKeyID
        let tor = settings.tokenTor, payer = target.rail.isBase ? payments.payer : wallet.presence.address
        return door.beginBoundlessAgent(project: project, model: target.model, route: target.rail.route) {
            [weak self, weak payments] in
            guard let self, let payments, profile.allowsTokenInference, settings.effectiveSecurityProfile == profile,
                  !settings.offlineSessionEnforced, !settings.doorPaused, settings.tokenTor == tor,
                  settings.boundlessRail == target.rail, payments.verificationID == verification else { return false }
            switch target.rail {
            case .key: return keyID == boundlessKeyID && compatIsReady(.boundlessKey)
            case .tempo: return settings.walletTermsAccepted && wallet.presence.address == payer
            case .base, .sepolia: return settings.walletTermsAccepted && payments.payer == payer
            }
        } review: { [weak payments] body, estimatedMaxMicroUSD in
            guard let payments else { return .reject }
            let name = project ? "Nanocode" : "Cloud Agent"
            return await payments.reviewAgentRun(
                name: name,
                model: target.model,
                rail: target.rail,
                body: body,
                estimatedMaxMicroUSD: estimatedMaxMicroUSD
            )
        }
    }
}
