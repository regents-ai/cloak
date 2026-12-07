import Foundation

/// Reproducible zero-network demonstration of Cloak's execution-boundary Firewall:
/// checks synthetic or user-entered text against either the strict baseline or the user's live Firewall policy.
public struct SecretFirewallDemoReport: Equatable, Sendable {
    public let ranAt: Date
    public let durationMs: Int
    public let inputText: String
    public let usedActivePolicy: Bool
    public let policyBlockSecrets: Bool
    public let policyMaskEntities: Bool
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
    public enum SamplePreset: String, CaseIterable, Identifiable, Sendable {
        case stripeAndAWS = "Stripe + AWS"
        case privateKey = "Private Key"
        case piiOnly = "PII & Paths"

        public var id: Self { self }
        public var text: String {
            switch self {
            case .stripeAndAWS:
                "STRIPE_KEY=sk_live_" + "CloakDemoSyntheticKey00001\nAWS_ACCESS_KEY_ID=AKIA" + "IOSFODNN7EXAMPLE"
            case .privateKey:
                "PRIVATE_KEY=0x" + "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\nEmail alex.mercer@northstar.example"
            case .piiOnly:
                defaultPIIPrompt
            }
        }
    }

    public static let defaultPIIPrompt =
        "Email alex.mercer@northstar.example with /Users/alex/northstar-contracts/lease.md about the Northstar Holdings renewal."

    public static func run() -> SecretFirewallDemoReport {
        run(input: nil, policy: nil)
    }

    public static func run(input: String?, policy customPolicy: PrivacyShieldPolicy?) -> SecretFirewallDemoReport {
        let started = ContinuousClock.now
        let usedActivePolicy = customPolicy != nil
        var policy = customPolicy ?? PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: false, privateTerms: ["Northstar Holdings"])
        if customPolicy == nil && !policy.privateTerms.contains("Northstar Holdings") {
            policy.privateTerms.append("Northstar Holdings")
        }

        let trimmedInput = input?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let secretPayloadText = trimmedInput.isEmpty ? SamplePreset.stripeAndAWS.text : trimmedInput
        let leakyObj: [String: Any] = [
            "model": "qwen/qwen3-coder",
            "messages": [
                ["role": "user", "content": "Debug why checkout fails using the latest test log."],
                ["role": "tool", "tool_call_id": "demo_call_1", "content": secretPayloadText],
            ],
        ]
        let leakyData = (try? JSONSerialization.data(withJSONObject: leakyObj)) ?? Data()
        let detected = PrivacyShield.detectSecrets(in: secretPayloadText).map(\.kind)

        var leakMap = RedactionMap()
        var secretBlocked = false; var secretErrorCode: String?
        var secretBlockMessage: String
        do {
            _ = try PrivacyShield.protectRequestJSONWithPolicy(leakyData, map: &leakMap, policy: policy)
            if detected.isEmpty {
                secretBlockMessage = "No secrets detected in the test text (allowed to proceed to masking)."
            } else if !policy.blockSecrets {
                secretBlockMessage = "Secret blocking is currently OFF in your Firewall Rules — this request would NOT be blocked."
            } else {
                secretBlockMessage = "Unexpectedly allowed secret payload."
            }
        } catch let failure {
            secretBlocked = true; secretErrorCode = failure.code; secretBlockMessage = failure.message
        }

        let originalPII = (!trimmedInput.isEmpty && detected.isEmpty) ? trimmedInput : defaultPIIPrompt
        let maskPolicy = customPolicy ?? policy
        let cleanData = (try? JSONSerialization.data(withJSONObject: ["model": "qwen/qwen3-coder", "messages": [["role": "user", "content": originalPII]]])) ?? Data()
        var maskMap = RedactionMap()
        var maskedOutbound = originalPII; var maskedCount = 0
        if let protected = try? PrivacyShield.protectRequestJSONWithPolicy(cleanData, map: &maskMap, policy: maskPolicy) {
            maskedCount = protected.maskedCount
            if let parsed = try? JSONSerialization.jsonObject(with: protected.data) as? [String: Any],
               let first = (parsed["messages"] as? [[String: Any]])?.first?["content"] as? String {
                maskedOutbound = first
            }
        }
        let simulatedCloudReply = "Drafted follow-up referencing: \(maskedOutbound)"
        let restored = maskMap.restoreCounting(simulatedCloudReply)
        let elapsed = started.duration(to: .now)
        let durationMs = max(1, Int(elapsed.components.seconds * 1_000 + elapsed.components.attoseconds / 1_000_000_000_000_000))
        return SecretFirewallDemoReport(
            ranAt: .now, durationMs: durationMs, inputText: secretPayloadText, usedActivePolicy: usedActivePolicy,
            policyBlockSecrets: policy.blockSecrets, policyMaskEntities: maskPolicy.maskEntities,
            secretBlocked: secretBlocked, secretErrorCode: secretErrorCode,
            detectedSecretKinds: detected, secretBlockMessage: secretBlockMessage, bytesSentOnSecretAttempt: 0,
            originalPIIPrompt: originalPII, maskedOutboundPrompt: maskedOutbound, maskedEntityCount: maskedCount,
            simulatedCloudReply: simulatedCloudReply, restoredLocalReply: restored.text, restoredPlaceholderCount: restored.restoredCount
        )
    }
}
