import CloakChat
import CloakFFI
import Foundation

extension HTTPRequest {
    var boundlessNetwork: String { headers["x-cloak-boundless-network"] ?? "eip155:8453" }
}

extension Door {
    /// Owner's review decision for a built-in Boundless agent (`Nanocode` or `Cloud Agent`) on
    /// non-Base rails (Tempo / API key). Session grants stay in memory for up to 1 hour and
    /// auto-revoke on task completion, pause, or Spend/Privacy policy changes.
    package enum BoundlessAgentDecision: Sendable, Equatable {
        case reject
        case once
        case session(tempoBudgetMicroUSD: UInt64?)
    }

    /// Short-lived pass for one of Cloak's two built-in workers. Only the
    /// host sees wallet keys and provider credentials.
    struct BoundlessAgent {
        var app: AgentApp
        let project: Bool
        let current: @MainActor () -> Bool
        let review: @MainActor (Data, UInt64) async -> BoundlessAgentDecision
        var sessionUntil: ContinuousClock.Instant? = nil
        var sessionPolicy: SpendPolicy? = nil
        var sessionPrivacy: PrivacyShieldPolicy? = nil
    }

    package struct AgentPass: Sendable {
        package let id: UUID
        package let token: String
    }

    /// Validate the original bytes before the general OpenAI filter can drop fields.
    static func validateBoundlessRequest(_ request: HTTPRequest, asked: Asked) throws(Failure) {
        if request.headers["x-cloak-task-id"] != nil {
            throw Failure(
                422, "boundless_task_unsupported",
                "Task budgets can’t reserve Boundless payments on Base. Choose a different route for this task.")
        }
        let conflict = request.headers.keys.contains { name in
            (name.hasPrefix("x-cloak-") && !["x-cloak-route", "x-cloak-session-id", "x-cloak-boundless-network"].contains(name))
                || name.hasPrefix("x-si-") || name.hasPrefix("payment-") || name == "x-payment"
        }
        if conflict || isVirtualModelAlias(asked.model) {
            throw Failure(
                422, "boundless_unsupported_policy",
                "Use an exact model and remove unsupported routing, privacy or payment options.")
        }
        let params = ["body": String(decoding: asked.bytes, as: UTF8.self), "model": asked.model]
        guard (try? CloakFFI.invoke("boundless.validate_body", params: params) as Bool) == true else {
            throw Failure(
                422, "boundless_unsupported_request",
                "Use text messages and one output limit (max_tokens or max_completion_tokens). Tools and attachments aren’t supported."
            )
        }
    }

    /// An app opts into a single job with a fresh session UUID and a distinct retry key per request.
    package struct BoundlessScope: Equatable, Sendable {
        package let appID, job: UUID
        package let model, network, transport: String
        package let rules: AgentAppPolicy
        package let spending: SpendPolicy
        let privacy: PrivacyShieldPolicy
        package let grants: Set<UUID>
    }

    package func boundlessGrantIDs(_ app: UUID) -> Set<UUID> {
        Set(permissionCenter.activeGrants(for: app).map(\.id))
    }

    /// One explicit Connected App request. The shared coordinator owns disclosure,
    /// the ledger reservation, payment approval and recovery for both reply formats.
    public struct BoundlessRequest: Sendable {
        public let appID: UUID, appName: String, attemptID: UUID
        public let body: Data, identity: String, streaming: Bool, model: String, network: String
        public let maxMicroUSD: UInt64
        public let appDailyLimitMicroUSD, appMonthlyLimitMicroUSD, appPerCallLimitMicroUSD: UInt64?
        public let idempotencyKey, taskID: String?
        package let scope: BoundlessScope?
        package let agent: Bool
        public let prepared: PreparedCloudRequest
        public let isCurrent: @MainActor @Sendable () -> Bool
        public let onDisclosed: @MainActor @Sendable () -> Void
        public let onSubmitting: @MainActor @Sendable (_ amountMicroUSD: UInt64) throws -> Void
    }

    public struct BoundlessResult: Sendable {
        public let data: Data
        public let usage: CloudUsageReceipt?

        public init(data: Data, usage: CloudUsageReceipt?) {
            self.data = data
            self.usage = usage
        }
    }
}
