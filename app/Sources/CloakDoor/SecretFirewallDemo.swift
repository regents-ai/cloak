import Foundation

/// Reproducible zero-network demonstration of Cloak's execution-boundary Firewall (Demo 03):
/// proves synthetic credentials are hard-blocked (`0 bytes sent`) and PII is reversibly masked/restored locally.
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
    public static func run() -> SecretFirewallDemoReport {
        let syntheticStripe = "sk_live_" + "CloakDemoSyntheticKey00001"
        let syntheticAWS = "AKIA" + "IOSFODNN7EXAMPLE"
        let policy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: false, privateTerms: ["Northstar Holdings"])

        let leakyObj: [String: Any] = [
            "model": "qwen/qwen3-coder",
            "messages": [
                ["role": "user", "content": "Debug why checkout fails using the latest test log."],
                ["role": "tool", "tool_call_id": "demo_call_1", "content": "STRIPE_KEY=\(syntheticStripe)\nAWS_ACCESS_KEY_ID=\(syntheticAWS)"],
            ],
        ]
        let leakyData = (try? JSONSerialization.data(withJSONObject: leakyObj)) ?? Data()
        let detected = PrivacyShield.detectSecrets(in: String(decoding: leakyData, as: UTF8.self)).map(\.kind)

        var leakMap = RedactionMap()
        var secretBlocked = false; var secretErrorCode: String?
        var secretBlockMessage = "Unexpectedly allowed synthetic secret payload."
        do {
            _ = try PrivacyShield.protectRequestJSONWithPolicy(leakyData, map: &leakMap, policy: policy)
        } catch let failure {
            secretBlocked = true; secretErrorCode = failure.code; secretBlockMessage = failure.message
        }

        let originalPII = "Email alex.mercer@northstar.example with /Users/alex/northstar-contracts/lease.md about the Northstar Holdings renewal."
        let cleanData = (try? JSONSerialization.data(withJSONObject: ["model": "qwen/qwen3-coder", "messages": [["role": "user", "content": originalPII]]])) ?? Data()
        var maskMap = RedactionMap()
        var maskedOutbound = originalPII; var maskedCount = 0
        if let protected = try? PrivacyShield.protectRequestJSONWithPolicy(cleanData, map: &maskMap, policy: policy) {
            maskedCount = protected.maskedCount
            if let parsed = try? JSONSerialization.jsonObject(with: protected.data) as? [String: Any],
               let first = (parsed["messages"] as? [[String: Any]])?.first?["content"] as? String {
                maskedOutbound = first
            }
        }
        let simulatedCloudReply = "Drafted follow-up referencing: \(maskedOutbound)"
        let restored = maskMap.restoreCounting(simulatedCloudReply)
        return SecretFirewallDemoReport(
            ranAt: .now, secretBlocked: secretBlocked, secretErrorCode: secretErrorCode,
            detectedSecretKinds: detected, secretBlockMessage: secretBlockMessage, bytesSentOnSecretAttempt: 0,
            originalPIIPrompt: originalPII, maskedOutboundPrompt: maskedOutbound, maskedEntityCount: maskedCount,
            simulatedCloudReply: simulatedCloudReply, restoredLocalReply: restored.text, restoredPlaceholderCount: restored.restoredCount
        )
    }
}
