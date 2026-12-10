import CloakFFI
import SwiftUI

/// Honest 6-axis Privacy Fact Matrix backed by Rust `providers.privacy_matrix` via `CloakFFI`.
/// Never collapses independent security/retention/verification axes into one misleading green badge.
struct PrivacyFactMatrixView: View {
    struct Payload: Decodable {
        struct Retention: Decodable { let kind: AnyCodableValue; let policySource: String; let checkedAt: String }
        struct Matrix: Decodable {
            let executionLocation, accountLinkage, plaintextAccess, verificationStatus: String
            let retentionPolicy: Retention
        }
        let providerId, displayName, cancellationSemantics, torSupport: String
        let privacyMatrix: Matrix
        let localSpendCapDisclaimer: String?
    }
    enum AnyCodableValue: Decodable {
        case string(String), errorLog(Int), other
        init(from decoder: Decoder) throws {
            let c = try decoder.singleValueContainer()
            if let s = try? c.decode(String.self) { self = .string(s); return }
            if let d = try? c.decode([String: [String: Int]].self), let days = d["transientWithErrorLogException"]?["days"] {
                self = .errorLog(days); return
            }
            self = .other
        }
        var label: String {
            switch self {
            case .string("localOnly"): "Local only (leaves nothing)"
            case .string("zeroRetentionVerified"): "Zero retention (verified)"
            case .string("zeroRetentionContract"): "Zero retention (by contract)"
            case .string("safetyRetentionPossible"): "ZDR requested · Safety Retention possible"
            case .errorLog(let d): "Transient (\(d)-day error-log exception)"
            default: "Provider standard / unverified"
            }
        }
    }

    let providerID: String
    private var info: Payload? {
        struct Req: Encodable { let providerId: String }
        return try? CloakFFI.invoke("providers.privacy_matrix", params: Req(providerId: providerID))
    }

    var body: some View {
        if let info {
            let m = info.privacyMatrix
            VStack(alignment: .leading, spacing: 6) {
                Text("Privacy Fact Matrix · \(info.displayName)").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                fact("Execution", formatCamel(m.executionLocation))
                fact("Account linkage", formatCamel(m.accountLinkage))
                fact("Retention", m.retentionPolicy.kind.label)
                fact("Plaintext access", formatCamel(m.plaintextAccess))
                fact("Verification", formatCamel(m.verificationStatus))
                fact("Cancellation", formatCamel(info.cancellationSemantics))
                Text("Policy source: \(m.retentionPolicy.policySource) (checked \(m.retentionPolicy.checkedAt))")
                    .font(.caption2).foregroundStyle(.tertiary).fixedSize(horizontal: false, vertical: true)
                if let disclaimer = info.localSpendCapDisclaimer {
                    Text(disclaimer).font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
            }.padding(.vertical, 2)
        }
    }

    private func fact(_ title: String, _ value: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Spacer(minLength: 8)
            Text(value).font(.caption.weight(.medium)).multilineTextAlignment(.trailing)
        }
    }

    private func formatCamel(_ raw: String) -> String {
        let acronyms: [String: String] = ["api": "API", "e2ee": "E2EE", "tee": "TEE", "zdr": "ZDR", "ohttp": "OHTTP", "zk": "ZK", "https": "HTTPS", "ip": "IP", "tls": "TLS"]
        var spaced = ""
        for (i, ch) in raw.enumerated() {
            let prev = i > 0 ? raw[raw.index(raw.startIndex, offsetBy: i - 1)] : nil
            if ch.isUppercase, let prev, prev.isLowercase { spaced.append(" ") }
            spaced.append(ch)
        }
        return spaced.split(separator: " ").map { acronyms[$0.lowercased()] ?? $0.capitalized }.joined(separator: " ")
    }
}
