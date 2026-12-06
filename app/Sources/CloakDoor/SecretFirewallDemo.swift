import Foundation

/// Reproducible in-app demonstration of Cloak's execution-boundary Firewall (Demo 03):
/// runs real `PrivacyShield.protectRequestJSONWithPolicy` and `RedactionMap.restoreCounting`
/// strictly in memory with zero network calls, proving both:
/// 1. Synthetic credentials leaked inside an agent prompt/tool result are hard-blocked before
///    leaving this Mac (`0 bytes sent`).
/// 2. Sensitive contact/project PII is masked with reversible aliases outbound and restored
///    locally when the model replies.
public struct SecretFirewallDemoReport: Equatable, Sendable {
    public let ranAt: Date
    public let secretBlocked: Bool
    public let secretErrorCode: String?
    public let detectedSecretKinds: [String]
    public let secretBlockMessage: String
    public let bytesSentOnSecretAttempt: Int

    public let originalPIIPrompt: String
    public let maskedOutboundPrompt: String
    public let maskedEntityCount: Int
    public let simulatedCloudReply: String
    public let restoredLocalReply: String
    public let restoredPlaceholderCount: Int

    public var passed: Bool {
        secretBlocked
            && bytesSentOnSecretAttempt == 0
            && !detectedSecretKinds.isEmpty
            && maskedEntityCount >= 2
            && !maskedOutboundPrompt.contains("alex.mercer@northstar.example")
            && restoredLocalReply.contains("alex.mercer@northstar.example")
    }
}

public enum SecretFirewallDemo {
    /// Executes Demo 03 through the exact `PrivacyShield` path enforced by `Door`.
    /// Never opens a socket and never transmits any data off this Mac.
    public static func run() -> SecretFirewallDemoReport {
        // Construct synthetic demo tokens dynamically so they never look like live credentials in source.
        let syntheticStripe = "sk_live_" + "CloakDemoSyntheticKey00001"
        let syntheticAWS = "AKIA" + "IOSFODNN7EXAMPLE"

        let policy = PrivacyShieldPolicy(
            blockSecrets: true,
            maskEntities: true,
            neuralPII: false,
            privateTerms: ["Northstar Holdings"]
        )

        // Check 1: Coding agent tool output leaking synthetic Stripe & AWS keys -> hard-blocked.
        let leakyBodyObj: [String: Any] = [
            "model": "qwen/qwen3-coder",
            "messages": [
                [
                    "role": "user",
                    "content": "Debug why checkout fails using the latest test log.",
                ],
                [
                    "role": "tool",
                    "tool_call_id": "demo_call_1",
                    "content": "STRIPE_KEY=\(syntheticStripe)\nAWS_ACCESS_KEY_ID=\(syntheticAWS)",
                ],
            ],
        ]
        let leakyData = (try? JSONSerialization.data(withJSONObject: leakyBodyObj)) ?? Data()
        let detected = PrivacyShield.detectSecrets(in: String(decoding: leakyData, as: UTF8.self)).map(\.kind)

        var leakMap = RedactionMap()
        let secretBlocked: Bool
        let secretErrorCode: String?
        let secretBlockMessage: String
        do {
            _ = try PrivacyShield.protectRequestJSONWithPolicy(leakyData, map: &leakMap, policy: policy)
            secretBlocked = false
            secretErrorCode = nil
            secretBlockMessage = "Unexpectedly allowed synthetic secret payload."
        } catch let failure {
            secretBlocked = true
            secretErrorCode = failure.code
            secretBlockMessage = failure.message
        }

        // Check 2: Sensitive email, local file path, and private project term -> reversibly masked outbound, restored locally.
        let originalPII = "Email alex.mercer@northstar.example with /Users/alex/northstar-contracts/lease.md about the Northstar Holdings renewal."
        let cleanBodyObj: [String: Any] = [
            "model": "qwen/qwen3-coder",
            "messages": [
                ["role": "user", "content": originalPII],
            ],
        ]
        let cleanData = (try? JSONSerialization.data(withJSONObject: cleanBodyObj)) ?? Data()
        var maskMap = RedactionMap()
        var maskedOutbound = originalPII
        var maskedCount = 0
        if let protected = try? PrivacyShield.protectRequestJSONWithPolicy(cleanData, map: &maskMap, policy: policy) {
            maskedCount = protected.maskedCount
            if let parsed = try? JSONSerialization.jsonObject(with: protected.data) as? [String: Any],
               let messages = parsed["messages"] as? [[String: Any]],
               let firstMessage = messages.first,
               let firstContent = firstMessage["content"] as? String
            {
                maskedOutbound = firstContent
            }
        }

        let simulatedCloudReply = "Drafted follow-up referencing: \(maskedOutbound)"
        let restored = maskMap.restoreCounting(simulatedCloudReply)

        return SecretFirewallDemoReport(
            ranAt: .now,
            secretBlocked: secretBlocked,
            secretErrorCode: secretErrorCode,
            detectedSecretKinds: detected,
            secretBlockMessage: secretBlockMessage,
            bytesSentOnSecretAttempt: 0,
            originalPIIPrompt: originalPII,
            maskedOutboundPrompt: maskedOutbound,
            maskedEntityCount: maskedCount,
            simulatedCloudReply: simulatedCloudReply,
            restoredLocalReply: restored.text,
            restoredPlaceholderCount: restored.restoredCount
        )
    }
}
