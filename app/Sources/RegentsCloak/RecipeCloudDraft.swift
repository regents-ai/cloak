import CloakChat
import CloakDoor
import Foundation
import Observation
import Synchronization

struct RecipeCloudPolicy: Equatable {
    let profile: SecurityProfile
    let project: ProjectProfile?
    let folders: [String]
    let selectedMode: Chat.Kind
    let model: String
    let route: NearRoute?
    let proofAge: ProofFreshness
    let requireSignature: Bool
    let shield: PrivacyShieldPolicy
    let cover: Bool
    let hasKey: Bool?
}

struct RecipeCloudReview: Identifiable {
    let brief: String
    let policy: RecipeCloudPolicy
    let conversation: Conversation
    let prepared: PreparedCloudRequest
    var id: UUID { prepared.turnID }
}

private final class RecipeSendLifetime: Sendable {
    let helper: Near
    private let invalid = Mutex(false)
    init(helper: Near) { self.helper = helper }
    func invalidate() {
        invalid.withLock { $0 = true }
        helper.stop()
    }
    func check() throws {
        guard !invalid.withLock({ $0 }), !Task.isCancelled else { throw CancellationError() }
    }
}

extension Chat {
    var recipeCloudPolicy: RecipeCloudPolicy {
        RecipeCloudPolicy(profile: settings.securityProfile, project: settings.activeProjectProfile,
                          folders: settings.localContextOptions.approvedFolders, selectedMode: selected.map(kind(of:)) ?? kind, model: settings.nearModel,
                          route: nearMode.route, proofAge: settings.proofFreshness,
                          requireSignature: settings.nearRequireSignature, shield: settings.doorPrivacyPolicy,
                          cover: settings.cover, hasKey: nearMode.hasKey)
    }

    var recipeCloudRefusal: String? {
        guard settings.securityProfile.allowsNear else {
            return "Recipe drafting uses NEAR. Your \(settings.securityProfile.title) profile blocks that route."
        }
        let projectRoute = settings.activeProjectProfile?.route
        if projectRoute == nil || projectRoute == .keepCurrent {
            guard (selected.map(kind(of:)) ?? kind) == .near else {
                return "Select NEAR in Chat or as the project's route to draft this recipe."
            }
        }
        if let route = projectRoute, route != .keepCurrent && route != .near {
            return "This project's selected route is \(route.shortTitle). Recipe drafting requires NEAR."
        }
        return nearMode.sendBlock
    }

    func reviewRecipeBrief(_ brief: String) throws -> RecipeCloudReview {
        if let refusal = recipeCloudRefusal { throw RecipeError(refusal) }
        let clean = brief.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, clean.count <= 2_000 else { throw RecipeError("Describe the recipe in 1–2,000 characters.") }
        let conversation = RenewalRecipe.draftConversation(brief: clean, model: settings.nearModel)
        guard let turn = conversation.turns.first else { throw RecipeError("The brief is empty.") }
        let result = try prepareCloudSend(turn.id, in: conversation, commitMap: false).get()
        return RecipeCloudReview(brief: clean, policy: recipeCloudPolicy, conversation: conversation, prepared: result.prepared)
    }

    /// Each approved draft owns one helper so cancellation cannot affect ordinary chats.
    func sendReviewedRecipe(
        _ review: RecipeCloudReview, currentBrief: String,
        makeHelper: () -> Near = {
            let part = Launch.layout.near(Launch.manifest)
            return Near(helper: part.helper, sha256: part.sha256)
        },
        readKey: @escaping Near.Key = { try NearKeychain.key() }
    ) async throws -> RenewalRecipe {
        guard review.policy == recipeCloudPolicy, let route = review.policy.route,
              review.brief == currentBrief.trimmingCharacters(in: .whitespacesAndNewlines),
              recipeCloudRefusal == nil else { throw RecipeError("The brief or route changed. Review the request again.") }
        let wire = try prepareCloudSend(review.id, in: review.conversation, commitMap: false).get()
        guard wire.prepared.fingerprint == review.prepared.fingerprint,
              wire.prepared.wireMessages.count == 1 else { throw RecipeError("The outgoing message changed. Review it again.") }
        let lifetime = RecipeSendLifetime(helper: makeHelper())
        let current = withObservationTracking { recipeCloudPolicy } onChange: { lifetime.invalidate() }
        guard current == review.policy else { throw RecipeError("The route changed. Review the request again.") }
        defer { lifetime.invalidate() }
        let answer = try await withTaskCancellationHandler {
            try lifetime.check()
            let response = try await lifetime.helper.ask(
                model: review.policy.model, route: route, proofAge: review.policy.proofAge,
                key: {
                    try lifetime.check()
                    let key = try readKey()
                    try lifetime.check()
                    return key
                }, turn: review.id, in: wire.wire, requireSignature: review.policy.requireSignature)
            try lifetime.check()
            return response
        } onCancel: { lifetime.invalidate() }
        guard recipeCloudPolicy == review.policy else { throw RecipeError("The route changed. Review the request again.") }
        recordSentReceipt(for: review.id, prepared: wire.prepared)
        return try RenewalRecipe.parseDraft(wire.map.restore(answer.text))
    }
}
