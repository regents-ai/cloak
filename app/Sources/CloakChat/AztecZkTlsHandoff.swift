import CloakControl
import CryptoKit
import Foundation

public enum AztecZkTlsAction: String, Codable, CaseIterable, Sendable {
    case fund, claim, status
}

public enum AztecZkTlsStatus: String, Codable, CaseIterable, Sendable {
    case intentReady = "intent_ready"
    case paymentInitiated = "payment_initiated"
    case proofVerifiedLocally = "proof_verified_locally"
    case awaitingDesktopApproval = "awaiting_desktop_approval"
    case provingAztecNote = "proving_aztec_note"
    case approvedPreviewStub = "approved_preview_stub"
    case settledShielded = "settled_shielded"
    case rejected
    case expired

    public var isTerminal: Bool {
        self == .settledShielded || self == .approvedPreviewStub || self == .rejected || self == .expired
    }

    public var displayLabel: String {
        switch self {
        case .intentReady: "Intent Ready"
        case .paymentInitiated: "Payment Initiated"
        case .proofVerifiedLocally: "Proof Verified"
        case .awaitingDesktopApproval: "Awaiting Approval"
        case .provingAztecNote: "Proving Note"
        case .approvedPreviewStub: "Approved (Preview Stub)"
        case .settledShielded: "Shielded"
        case .rejected: "Rejected"
        case .expired: "Expired"
        }
    }
}

public enum AztecZkTlsScheme: String, Codable, CaseIterable, Identifiable, Sendable {
    case peerTeeNitroV3 = "peer_tee_nitro_v3"
    case zkTlsNotaryV1 = "zktls_tlsnotary_v1"
    case zkTlsPrimusV1 = "zktls_primus_v1"
    case zkEmailDkimV1 = "zkemail_dkim_v1"

    public var id: Self { self }

    public var displayLabel: String {
        switch self {
        case .peerTeeNitroV3: "Peer Nitro TEE v3"
        case .zkTlsNotaryV1: "TLSNotary zkTLS"
        case .zkTlsPrimusV1: "Primus zkTLS"
        case .zkEmailDkimV1: "zkEmail DKIM"
        }
    }

    public var defaultNotaryLabel: String {
        switch self {
        case .peerTeeNitroV3: "Peer AWS Nitro Enclave Attester"
        case .zkTlsNotaryV1: "TLSNotary MPC Verifier"
        case .zkTlsPrimusV1: "Primus zkTLS Attester"
        case .zkEmailDkimV1: "Revolut DKIM Verifier"
        }
    }
}

public enum AztecFiatCurrency: String, Codable, CaseIterable, Identifiable, Sendable {
    case eur = "EUR"
    case gbp = "GBP"
    case usd = "USD"
    public var id: Self { self }
}

public enum AztecTargetAsset: String, Codable, CaseIterable, Identifiable, Sendable {
    case oxdai = "OXDAI"
    case dai = "DAI"
    case usdc = "USDC"
    public var id: Self { self }
}

public struct AztecCompanionSummary: Codable, Equatable, Sendable {
    public let status: String
    public let network: String
    public let isPreviewNetwork: Bool
    public let pxeReady: Bool
    public let torPosture: String
    public let noteCount: Int
    public let shieldedBalanceText: String?
    public let assetSymbol: String?
    public let aztecAddressShort: String?
    public let revolutRailEnabled: Bool
    public let pendingHandoffCount: Int

    public init(
        status: String,
        network: String,
        isPreviewNetwork: Bool = true,
        pxeReady: Bool,
        torPosture: String,
        noteCount: Int = 0,
        shieldedBalanceText: String? = nil,
        assetSymbol: String? = "OXDAI",
        aztecAddressShort: String? = nil,
        revolutRailEnabled: Bool = true,
        pendingHandoffCount: Int = 0
    ) {
        self.status = status
        self.network = network
        self.isPreviewNetwork = isPreviewNetwork
        self.pxeReady = pxeReady
        self.torPosture = torPosture
        self.noteCount = noteCount
        self.shieldedBalanceText = shieldedBalanceText
        self.assetSymbol = assetSymbol
        self.aztecAddressShort = aztecAddressShort
        self.revolutRailEnabled = revolutRailEnabled
        self.pendingHandoffCount = pendingHandoffCount
    }
}

public struct AztecZkTlsApprovalMetadata: Codable, Equatable, Sendable {
    public let protocolBadge: String
    public let network: String
    public let isPreviewNetwork: Bool
    public let fiatRail: String
    public let fiatAmountDisplay: String
    public let zkTlsScheme: String
    public let notaryLabel: String
    public let proofCommitment: String
    public let nullifierHash: String
    public let aztecRecipientShort: String?
    public let torRouted: Bool
    public let localProofVerified: Bool
    public let warnings: [String]

    public init(
        protocolBadge: String,
        network: String,
        isPreviewNetwork: Bool,
        fiatRail: String = "revolut",
        fiatAmountDisplay: String,
        zkTlsScheme: String,
        notaryLabel: String,
        proofCommitment: String,
        nullifierHash: String,
        aztecRecipientShort: String?,
        torRouted: Bool,
        localProofVerified: Bool,
        warnings: [String]
    ) {
        self.protocolBadge = protocolBadge
        self.network = network
        self.isPreviewNetwork = isPreviewNetwork
        self.fiatRail = fiatRail
        self.fiatAmountDisplay = fiatAmountDisplay
        self.zkTlsScheme = zkTlsScheme
        self.notaryLabel = notaryLabel
        self.proofCommitment = proofCommitment
        self.nullifierHash = nullifierHash
        self.aztecRecipientShort = aztecRecipientShort
        self.torRouted = torRouted
        self.localProofVerified = localProofVerified
        self.warnings = warnings
    }
}

public struct AztecZkTlsPublicSignals: Codable, Equatable, Sendable {
    public let fiatCurrency: String
    public let fiatAmountMinor: Int
    public let timestampBucket: Int64
    public let recipientCommitment: String

    public init(fiatCurrency: String, fiatAmountMinor: Int, timestampBucket: Int64, recipientCommitment: String) {
        self.fiatCurrency = fiatCurrency
        self.fiatAmountMinor = fiatAmountMinor
        self.timestampBucket = timestampBucket
        self.recipientCommitment = recipientCommitment
    }
}

public struct AztecZkTlsCreateRequest: Codable, Equatable, Sendable {
    public let action: AztecZkTlsAction
    public let fiatCurrency: AztecFiatCurrency
    public let fiatAmountMinor: Int
    public let targetAsset: AztecTargetAsset
    public let network: String
    public let zkTlsScheme: AztecZkTlsScheme?
    public let revolutRevtag: String?
    public let memoTag: String?

    public init(
        action: AztecZkTlsAction = .fund,
        fiatCurrency: AztecFiatCurrency = .eur,
        fiatAmountMinor: Int,
        targetAsset: AztecTargetAsset = .oxdai,
        network: String,
        zkTlsScheme: AztecZkTlsScheme? = .peerTeeNitroV3,
        revolutRevtag: String? = nil,
        memoTag: String? = nil
    ) {
        self.action = action
        self.fiatCurrency = fiatCurrency
        self.fiatAmountMinor = fiatAmountMinor
        self.targetAsset = targetAsset
        self.network = network
        self.zkTlsScheme = zkTlsScheme
        self.revolutRevtag = revolutRevtag
        self.memoTag = memoTag
    }
}

public struct AztecZkTlsProofSubmission: Codable, Equatable, Sendable {
    public let sessionId: String
    public let proofScheme: AztecZkTlsScheme
    public let notaryLabel: String
    public let proofCommitment: String
    public let nullifierHash: String
    public let publicSignals: AztecZkTlsPublicSignals
    public let proofPayloadBase64: String
    public let localProofVerified: Bool
    public let networkMode: String

    public init(
        sessionId: String,
        proofScheme: AztecZkTlsScheme,
        notaryLabel: String,
        proofCommitment: String,
        nullifierHash: String,
        publicSignals: AztecZkTlsPublicSignals,
        proofPayloadBase64: String,
        localProofVerified: Bool,
        networkMode: String
    ) {
        self.sessionId = sessionId
        self.proofScheme = proofScheme
        self.notaryLabel = notaryLabel
        self.proofCommitment = proofCommitment
        self.nullifierHash = nullifierHash
        self.publicSignals = publicSignals
        self.proofPayloadBase64 = proofPayloadBase64
        self.localProofVerified = localProofVerified
        self.networkMode = networkMode
    }
}

public struct AztecZkTlsHandoffSession: Codable, Equatable, Identifiable, Sendable {
    public let sessionId: String
    public var status: AztecZkTlsStatus
    public let action: AztecZkTlsAction
    public let network: String
    public let isPreviewNetwork: Bool
    public let fiatRail: String
    public let revolutRevtag: String?
    public let revolutPayUrl: String?
    public let expectedAmountDisplay: String
    public let fiatCurrency: AztecFiatCurrency
    public let fiatAmountMinor: Int
    public let targetAsset: AztecTargetAsset
    public let zkTlsScheme: AztecZkTlsScheme
    public var notaryLabel: String
    public let intentHash: String
    public let recipientCommitment: String
    public let aztecRecipientShort: String?
    public let qrUrl: String?
    public var torRouted: Bool
    public var localProofVerified: Bool
    public var verifiedTrustAnchor: String?
    public var proofCommitment: String?
    public var nullifierHash: String?
    public var approvalId: String?
    public var noteCommitment: String?
    public var txHash: String?
    public let memoTag: String?
    public var revision: UInt64
    public let createdAt: String
    public let expiresAt: String
    public var updatedAt: String
    public var errorMessage: String?

    public var id: String { sessionId }

    public init(
        sessionId: String,
        status: AztecZkTlsStatus,
        action: AztecZkTlsAction,
        network: String,
        isPreviewNetwork: Bool,
        fiatRail: String,
        revolutRevtag: String?,
        revolutPayUrl: String?,
        expectedAmountDisplay: String,
        fiatCurrency: AztecFiatCurrency,
        fiatAmountMinor: Int,
        targetAsset: AztecTargetAsset,
        zkTlsScheme: AztecZkTlsScheme,
        notaryLabel: String,
        intentHash: String,
        recipientCommitment: String,
        aztecRecipientShort: String?,
        qrUrl: String?,
        torRouted: Bool,
        localProofVerified: Bool,
        verifiedTrustAnchor: String? = nil,
        proofCommitment: String?,
        nullifierHash: String?,
        approvalId: String?,
        noteCommitment: String?,
        txHash: String?,
        memoTag: String?,
        revision: UInt64,
        createdAt: String,
        expiresAt: String,
        updatedAt: String,
        errorMessage: String?
    ) {
        self.sessionId = sessionId
        self.status = status
        self.action = action
        self.network = network
        self.isPreviewNetwork = isPreviewNetwork
        self.fiatRail = fiatRail
        self.revolutRevtag = revolutRevtag
        self.revolutPayUrl = revolutPayUrl
        self.expectedAmountDisplay = expectedAmountDisplay
        self.fiatCurrency = fiatCurrency
        self.fiatAmountMinor = fiatAmountMinor
        self.targetAsset = targetAsset
        self.zkTlsScheme = zkTlsScheme
        self.notaryLabel = notaryLabel
        self.intentHash = intentHash
        self.recipientCommitment = recipientCommitment
        self.aztecRecipientShort = aztecRecipientShort
        self.qrUrl = qrUrl
        self.torRouted = torRouted
        self.localProofVerified = localProofVerified
        self.verifiedTrustAnchor = verifiedTrustAnchor
        self.proofCommitment = proofCommitment
        self.nullifierHash = nullifierHash
        self.approvalId = approvalId
        self.noteCommitment = noteCommitment
        self.txHash = txHash
        self.memoTag = memoTag
        self.revision = revision
        self.createdAt = createdAt
        self.expiresAt = expiresAt
        self.updatedAt = updatedAt
        self.errorMessage = errorMessage
    }
}

public struct AztecZkTlsHandoffListResponse: Codable, Equatable, Sendable {
    public let handoffs: [AztecZkTlsHandoffSession]
    public let network: String
    public let isPreviewNetwork: Bool
    public let pxeReady: Bool
    public let torPosture: String
    public let revolutRailEnabled: Bool

    public init(
        handoffs: [AztecZkTlsHandoffSession],
        network: String,
        isPreviewNetwork: Bool,
        pxeReady: Bool,
        torPosture: String,
        revolutRailEnabled: Bool
    ) {
        self.handoffs = handoffs
        self.network = network
        self.isPreviewNetwork = isPreviewNetwork
        self.pxeReady = pxeReady
        self.torPosture = torPosture
        self.revolutRailEnabled = revolutRailEnabled
    }
}

public struct AztecHandoffQRPointer: Equatable, Sendable {
    public let version: Int
    public let sessionId: String
    public let action: AztecZkTlsAction
    public let network: String
    public let fingerprint: String
    public let expiresAt: String

    public init(
        version: Int,
        sessionId: String,
        action: AztecZkTlsAction,
        network: String,
        fingerprint: String,
        expiresAt: String
    ) {
        self.version = version
        self.sessionId = sessionId
        self.action = action
        self.network = network
        self.fingerprint = fingerprint
        self.expiresAt = expiresAt
    }
}

public enum AztecHandoffQRCodec {
    public static func encodeURL(
        sessionId: String,
        action: AztecZkTlsAction,
        network: String,
        fingerprint: String,
        expiresAt: String
    ) -> String? {
        guard UUID(uuidString: sessionId) != nil,
              AztecZkTlsPrivacyGuard.isPreviewNetworkWire(network),
              AztecZkTlsPrivacyGuard.isValidNonZeroFingerprint(fingerprint),
              CloakCompanionUX.parseRFC3339(expiresAt) != nil else { return nil }
        var comps = URLComponents()
        comps.scheme = "regentsmobile"
        comps.host = "aztec-handoff"
        comps.queryItems = [
            URLQueryItem(name: "v", value: "1"),
            URLQueryItem(name: "sessionId", value: sessionId.lowercased()),
            URLQueryItem(name: "action", value: action.rawValue),
            URLQueryItem(name: "network", value: network),
            URLQueryItem(name: "fp", value: fingerprint.lowercased()),
            URLQueryItem(name: "expiresAt", value: expiresAt),
        ]
        return comps.url?.absoluteString
    }

    public static func encodeJSON(pointer: AztecHandoffQRPointer) -> String? {
        guard UUID(uuidString: pointer.sessionId) != nil,
              AztecZkTlsPrivacyGuard.isPreviewNetworkWire(pointer.network),
              AztecZkTlsPrivacyGuard.isValidNonZeroFingerprint(pointer.fingerprint),
              CloakCompanionUX.parseRFC3339(pointer.expiresAt) != nil else { return nil }
        let obj: [String: Any] = [
            "v": pointer.version,
            "type": "aztec_handoff",
            "sessionId": pointer.sessionId.lowercased(),
            "action": pointer.action.rawValue,
            "network": pointer.network,
            "fp": pointer.fingerprint.lowercased(),
            "expiresAt": pointer.expiresAt,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys, .withoutEscapingSlashes]) else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }

    public static func parse(_ raw: String) -> AztecHandoffQRPointer? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.utf8.count <= 1024 else { return nil }
        if trimmed.hasPrefix("{") {
            guard let data = trimmed.data(using: .utf8),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let type = obj["type"] as? String,
                  type == "aztec_handoff" || type == "aztec-handoff",
                  let v = obj["v"] as? Int, v == 1,
                  let sid = obj["sessionId"] as? String,
                  let act = obj["action"] as? String,
                  let net = obj["network"] as? String,
                  let fp = obj["fp"] as? String,
                  let exp = obj["expiresAt"] as? String else { return nil }
            return validatedPointer(v: v, sid: sid, act: act, net: net, fp: fp, exp: exp)
        }
        guard let comps = URLComponents(string: trimmed),
              comps.user == nil,
              comps.password == nil,
              comps.port == nil,
              comps.fragment == nil,
              let scheme = comps.scheme?.lowercased(),
              let host = comps.host?.lowercased() else { return nil }
        let isCustom = (scheme == "regentsmobile" || scheme == "cloak") && host == "aztec-handoff"
        let isUniversal = scheme == "https" && host == "regents.sh" && comps.path == "/mobile/aztec-handoff"
        guard isCustom || isUniversal else { return nil }
        let q = Dictionary((comps.queryItems ?? []).compactMap { i in i.value.map { (i.name, $0) } }, uniquingKeysWith: { _, n in n })
        guard q["v"] == "1",
              let sid = q["sessionId"], let act = q["action"],
              let net = q["network"], let fp = q["fp"], let exp = q["expiresAt"] else { return nil }
        return validatedPointer(v: 1, sid: sid, act: act, net: net, fp: fp, exp: exp)
    }

    private static func validatedPointer(
        v: Int, sid: String, act: String, net: String, fp: String, exp: String
    ) -> AztecHandoffQRPointer? {
        let lowerSid = sid.lowercased()
        guard v == 1, UUID(uuidString: lowerSid) != nil,
              let action = AztecZkTlsAction(rawValue: act),
              AztecZkTlsPrivacyGuard.isPreviewNetworkWire(net),
              AztecZkTlsPrivacyGuard.isValidNonZeroFingerprint(fp),
              CloakCompanionUX.parseRFC3339(exp) != nil else { return nil }
        return AztecHandoffQRPointer(version: 1, sessionId: lowerSid, action: action, network: net, fingerprint: fp, expiresAt: exp)
    }
}

public enum AztecZkTlsPrivacyGuard {
    /// Gated to DEBUG / dev-preview builds until audited production Nitro PCR0 / notary / DKIM
    /// trust anchors and live onchain L1/L2 Revolut zkTLS settlement contracts are pinned.
    #if DEBUG || CLOAK_DEV_PRIVATE_FUNDS
    public static let isPreviewStubEnabled = true
    #else
    public static let isPreviewStubEnabled = false
    #endif
    public static let isCryptographicVerifierEnabled = true
    /// 256 KiB ceiling matching the HTTP JSON envelope cap (~192 KiB raw decoded bytes).
    public static let maxProofPayloadBytes = 256 * 1024
    public static let minFiatAmountMinor = 100
    public static let earlyLaunchCapMinor = 250_000
    public static let maxFiatAmountMinor = 500_000
    public static let maxTimestampPastDriftSecs: Int64 = 86_400
    public static let maxTimestampFutureDriftSecs: Int64 = 300
    public static let zeroFingerprint = "0000000000000000"

    public static func isValidNonZeroFingerprint(_ raw: String) -> Bool {
        CloakPairingPayload.isValidFingerprint(raw) && raw.lowercased() != zeroFingerprint
    }
    private static let bankSensitiveSubstrings = [
        "cookie:", "set-cookie:", "authorization:", "bearer ", "<!doctype", "<html", "<script",
        "revolut_session", "x-device-id", "iban", "cvv", "sort_code",
    ]

    public static func wireNetwork(for network: AztecNetwork) -> String {
        switch network {
        case .sandbox: "aztec-sandbox"
        case .testnet: "aztec-testnet"
        case .mainnet: "aztec-mainnet"
        }
    }

    public static func isPreviewNetworkWire(_ raw: String) -> Bool {
        raw == "aztec-sandbox" || raw == "aztec-testnet"
    }

    public static func isValidSha256Digest(_ raw: String) -> Bool {
        guard raw.hasPrefix("sha256:"), raw.count == 71 else { return false }
        return raw.dropFirst(7).unicodeScalars.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) }
    }

    public static func isValidOnchainTxHash(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("0x"), trimmed.count == 66 else { return false }
        let body = trimmed.dropFirst(2)
        return body.allSatisfy { $0.isASCII && $0.isHexDigit } && body.contains(where: { $0 != "0" })
    }

    public static func sha256Digest(_ data: Data) -> String {
        "sha256:" + SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    public static func normalizeRevtag(_ raw: String?) -> String? {
        guard var t = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !t.isEmpty else { return nil }
        if t.hasPrefix("@") { t.removeFirst() }
        guard (3...32).contains(t.count),
              !t.hasPrefix("."),
              !t.hasSuffix("."),
              !t.contains("..") else { return nil }
        let ok = t.unicodeScalars.allSatisfy {
            ("a"..."z").contains($0) || ("0"..."9").contains($0) || $0 == "_" || $0 == "." || $0 == "-"
        }
        return ok ? t : nil
    }

    public static func shortAztecAddress(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), trimmed.count >= 12 else { return nil }
        return "\(trimmed.prefix(6))..\(trimmed.suffix(4))"
    }

    public static func formatFiatAmount(currency: AztecFiatCurrency, minorUnits: Int) -> String {
        let major = minorUnits / 100
        let minor = abs(minorUnits % 100)
        let raw = "\(major).\(String(format: "%02d", minor))"
        return "\(currency.rawValue) \(AztecDisplayFormatter.formatGroupedDecimal(raw))"
    }

    public static func containsSensitiveBankOrSecretLeak(_ text: String) -> Bool {
        if CloakCompanionRedactor.containsForbiddenLeak(text) { return true }
        let lower = text.lowercased()
        if bankSensitiveSubstrings.contains(where: lower.contains) { return true }
        if text.contains(/\b[A-Z]{2}\d{2}[A-Z0-9]{11,30}\b/) { return true }
        if text.contains(/\b(?:\d[ -]?){16}\b/) { return true }
        return false
    }
}

public struct AztecZkTlsStoreError: LocalizedError, Equatable, Sendable {
    public let statusCode: Int
    public let code: String
    public let message: String
    public var errorDescription: String? { message }

    public init(statusCode: Int, code: String, message: String) {
        self.statusCode = statusCode
        self.code = code
        self.message = message
    }
}

public struct PreparedAztecProof: Sendable {
    public let sessionId: String
    public let network: String
    public let expectedRevision: UInt64
    public let updatedSession: AztecZkTlsHandoffSession
    public let nullifierHash: String
    public let approval: CloakRemoteApprovalCreateInput
}

/// Durable owner-only (`0o600`) store for Revolut/zkTLS -> Aztec/zk.money dev preview handoffs.
/// Reads are strictly side-effect-free; corrupt files refuse writes to preserve anti-replay history.
public final class AztecZkTlsHandoffStore {
    private struct DiskEnvelope: Codable {
        var version: Int = 2
        var sessions: [AztecZkTlsHandoffSession] = []
        /// Legacy un-scoped nullifiers preserved read-only so upgrades never weaken anti-replay.
        var spentNullifiers: [String] = []
        var spentNullifiersByNetwork: [String: [String]] = [:]

        init() {}

        init(from decoder: any Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            version = try c.decodeIfPresent(Int.self, forKey: .version) ?? 1
            sessions = try c.decodeIfPresent([AztecZkTlsHandoffSession].self, forKey: .sessions) ?? []
            spentNullifiers = try c.decodeIfPresent([String].self, forKey: .spentNullifiers) ?? []
            spentNullifiersByNetwork =
                try c.decodeIfPresent([String: [String]].self, forKey: .spentNullifiersByNetwork) ?? [:]
        }
    }

    private let fileURL: URL
    private let maxSessions = 64
    private let maxNullifiersPerNetwork: Int

    public init(fileURL: URL, maxNullifiersPerNetwork: Int = 4096) {
        self.fileURL = fileURL
        self.maxNullifiersPerNetwork = max(1, maxNullifiersPerNetwork)
    }

    public func listSessions(now: Date = .now) -> [AztecZkTlsHandoffSession] {
        loadEnvelope().sessions.map { effectiveSession($0, now: now) }
    }

    public func session(id: String, now: Date = .now) -> AztecZkTlsHandoffSession? {
        let target = id.lowercased()
        return loadEnvelope().sessions.first(where: { $0.sessionId.lowercased() == target }).map { effectiveSession($0, now: now) }
    }

    public func pendingCount(now: Date = .now) -> Int {
        listSessions(now: now).filter { !$0.status.isTerminal }.count
    }

    public func createSession(
        _ req: AztecZkTlsCreateRequest,
        recipientAddress: String?,
        desktopFingerprint: String,
        torRouted: Bool,
        now: Date = .now
    ) throws(AztecZkTlsStoreError) -> AztecZkTlsHandoffSession {
        guard AztecZkTlsPrivacyGuard.isPreviewNetworkWire(req.network) else {
            throw .init(
                statusCode: 403,
                code: "mainnet_locked",
                message: "Aztec Mainnet remains locked until security audit completes; use aztec-sandbox or aztec-testnet."
            )
        }
        guard req.action == .fund || req.action == .claim else {
            throw .init(statusCode: 422, code: "invalid_action", message: "Handoff action must be fund or claim.")
        }
        guard AztecZkTlsPrivacyGuard.isValidNonZeroFingerprint(desktopFingerprint) else {
            throw .init(
                statusCode: 400,
                code: "pairing_required",
                message: "Pair Regents Mobile in Settings before creating a handoff QR."
            )
        }
        guard (AztecZkTlsPrivacyGuard.minFiatAmountMinor...AztecZkTlsPrivacyGuard.maxFiatAmountMinor).contains(req.fiatAmountMinor) else {
            throw .init(statusCode: 422, code: "amount_out_of_bounds", message: "Amount must be between 1.00 and 5,000.00.")
        }
        if req.network == "aztec-testnet" && !torRouted {
            throw .init(statusCode: 403, code: "tor_required", message: "Aztec Testnet handoffs require Tor routing.")
        }
        let cleanMemo = ZkMoneyLinkCodec.sanitizeNote(req.memoTag).map { String($0.prefix(64)) }
        if let cleanMemo, AztecZkTlsPrivacyGuard.containsSensitiveBankOrSecretLeak(cleanMemo) {
            throw .init(statusCode: 422, code: "privacy_leak_blocked", message: "Memo contains restricted banking or secret data.")
        }
        let cleanRevtag: String?
        if let rawTag = req.revolutRevtag?.trimmingCharacters(in: .whitespacesAndNewlines), !rawTag.isEmpty {
            guard let normalized = AztecZkTlsPrivacyGuard.normalizeRevtag(rawTag) else {
                throw .init(statusCode: 422, code: "invalid_revtag", message: "Revtag must be 3–32 characters (a-z, 0-9, ., _, -).")
            }
            cleanRevtag = normalized
        } else {
            cleanRevtag = nil
        }

        let sid = UUID().uuidString.lowercased()
        let scheme = req.zkTlsScheme ?? .peerTeeNitroV3
        let createdAt = Self.rfc3339(now)
        let expiresAt = Self.rfc3339(now.addingTimeInterval(900))
        let trimmedRecipient = recipientAddress?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let recipientSeed = trimmedRecipient.isEmpty ? "preview:\(sid)" : trimmedRecipient.lowercased()
        let recipientCommitment = AztecZkTlsPrivacyGuard.sha256Digest(Data("aztec-recipient-v1:\(recipientSeed)".utf8))
        let intentCanonical = Self.canonicalJSON([
            "action": req.action.rawValue,
            "expiresAt": expiresAt,
            "fiatAmountMinor": req.fiatAmountMinor,
            "fiatCurrency": req.fiatCurrency.rawValue,
            "network": req.network,
            "recipientCommitment": recipientCommitment,
            "sessionId": sid,
            "targetAsset": req.targetAsset.rawValue,
        ])
        let intentHash = AztecZkTlsPrivacyGuard.sha256Digest(intentCanonical)
        let qrUrl = AztecHandoffQRCodec.encodeURL(
            sessionId: sid,
            action: req.action,
            network: req.network,
            fingerprint: desktopFingerprint,
            expiresAt: expiresAt
        )
        let session = AztecZkTlsHandoffSession(
            sessionId: sid,
            status: .intentReady,
            action: req.action,
            network: req.network,
            isPreviewNetwork: true,
            fiatRail: "revolut",
            revolutRevtag: cleanRevtag,
            revolutPayUrl: cleanRevtag.map { "https://revolut.me/\($0)" },
            expectedAmountDisplay: AztecZkTlsPrivacyGuard.formatFiatAmount(currency: req.fiatCurrency, minorUnits: req.fiatAmountMinor),
            fiatCurrency: req.fiatCurrency,
            fiatAmountMinor: req.fiatAmountMinor,
            targetAsset: req.targetAsset,
            zkTlsScheme: scheme,
            notaryLabel: scheme.defaultNotaryLabel,
            intentHash: intentHash,
            recipientCommitment: recipientCommitment,
            aztecRecipientShort: AztecZkTlsPrivacyGuard.shortAztecAddress(recipientAddress),
            qrUrl: qrUrl,
            torRouted: torRouted,
            localProofVerified: false,
            proofCommitment: nil,
            nullifierHash: nil,
            approvalId: nil,
            noteCommitment: nil,
            txHash: nil,
            memoTag: cleanMemo,
            revision: 1,
            createdAt: createdAt,
            expiresAt: expiresAt,
            updatedAt: createdAt,
            errorMessage: nil
        )
        var disk = try loadEnvelopeStrict()
        sweepExpiredOnWrite(&disk, now: now)
        try enforceSessionCap(&disk)
        disk.sessions.insert(session, at: 0)
        try saveEnvelope(disk)
        return session
    }

    private func enforceSessionCap(_ disk: inout DiskEnvelope) throws(AztecZkTlsStoreError) {
        while disk.sessions.count >= maxSessions {
            if let terminalIdx = disk.sessions.lastIndex(where: { $0.status.isTerminal }) {
                disk.sessions.remove(at: terminalIdx)
            } else {
                throw .init(
                    statusCode: 429,
                    code: "too_many_sessions",
                    message: "Maximum active handoff sessions (\(maxSessions)) reached; cancel or wait for expiry."
                )
            }
        }
    }

    /// Validates a proof submission and constructs an `ApprovalBindingV3` payload without mutating disk.
    /// Production builds require a non-empty `cryptographicTrustAnchor` returned by `aztec.verify_zktls_proof`.
    public func prepareProof(
        sessionId: String,
        _ sub: AztecZkTlsProofSubmission,
        policyEpoch: UInt64,
        postureHash: String,
        desktopTorRouted: Bool,
        approvingPrincipalId: String? = nil,
        cryptographicTrustAnchor: String? = nil,
        now: Date = .now
    ) throws(AztecZkTlsStoreError) -> PreparedAztecProof {
        let sid = sessionId.lowercased()
        let cleanAnchor = cryptographicTrustAnchor?.trimmingCharacters(in: .whitespacesAndNewlines)
        let cryptoVerified = cleanAnchor?.isEmpty == false
        #if !DEBUG && !CLOAK_DEV_PRIVATE_FUNDS
        guard cryptoVerified else {
            throw .init(
                statusCode: 422,
                code: "cryptographic_verification_required",
                message: "Desktop cryptographic zkTLS verification is required before enqueuing approval."
            )
        }
        #endif
        guard sub.sessionId.lowercased() == sid else {
            throw .init(statusCode: 422, code: "session_mismatch", message: "Proof sessionId does not match route.")
        }
        guard sub.localProofVerified else {
            throw .init(statusCode: 422, code: "proof_unverified", message: "Mobile client must mark proof locally verified.")
        }
        guard policyEpoch > 0,
              let authHash = try? AuthoritativePolicyHash(fromRustWire: postureHash),
              AztecZkTlsPrivacyGuard.isValidSha256Digest(authHash.rawValue) else {
            throw .init(
                statusCode: 409,
                code: "invalid_policy_snapshot",
                message: "Live policy snapshot with policyEpoch > 0 and authoritative postureHash is required."
            )
        }
        guard AztecZkTlsPrivacyGuard.isValidSha256Digest(sub.proofCommitment),
              AztecZkTlsPrivacyGuard.isValidSha256Digest(sub.nullifierHash),
              AztecZkTlsPrivacyGuard.isValidSha256Digest(sub.publicSignals.recipientCommitment) else {
            throw .init(statusCode: 422, code: "invalid_digest", message: "Commitments and nullifiers must use sha256:<64-lower-hex>.")
        }
        guard sub.proofPayloadBase64.utf8.count <= AztecZkTlsPrivacyGuard.maxProofPayloadBytes,
              let decodedProof = Data(base64Encoded: sub.proofPayloadBase64),
              !decodedProof.isEmpty,
              decodedProof.count <= AztecZkTlsPrivacyGuard.maxProofPayloadBytes else {
            throw .init(statusCode: 422, code: "invalid_proof_payload", message: "Proof payload must be valid base64 (<= 256 KiB).")
        }
        if let utf8Text = String(data: decodedProof, encoding: .utf8),
           AztecZkTlsPrivacyGuard.containsSensitiveBankOrSecretLeak(utf8Text) {
            throw .init(
                statusCode: 422,
                code: "privacy_leak_blocked",
                message: "Proof payload contains forbidden banking credentials or PII."
            )
        }
        let cleanNotary = ZkMoneyLinkCodec.sanitizeNote(sub.notaryLabel).map { String($0.prefix(128)) } ?? ""
        guard !cleanNotary.isEmpty, !AztecZkTlsPrivacyGuard.containsSensitiveBankOrSecretLeak(cleanNotary) else {
            throw .init(statusCode: 422, code: "invalid_notary", message: "Notary label is missing or contains restricted data.")
        }
        guard AztecZkTlsPrivacyGuard.sha256Digest(decodedProof) == sub.proofCommitment else {
            throw .init(
                statusCode: 422,
                code: "proof_commitment_mismatch",
                message: "Proof payload SHA-256 does not match proofCommitment."
            )
        }
        guard sub.networkMode == "tor_only" || sub.networkMode == "sandbox_loopback" else {
            throw .init(statusCode: 422, code: "invalid_network_mode", message: "networkMode must be tor_only or sandbox_loopback.")
        }
        let nowEpoch = Int64(now.timeIntervalSince1970)
        let minTs = nowEpoch - AztecZkTlsPrivacyGuard.maxTimestampPastDriftSecs
        let maxTs = nowEpoch + AztecZkTlsPrivacyGuard.maxTimestampFutureDriftSecs
        guard (minTs...maxTs).contains(sub.publicSignals.timestampBucket) else {
            throw .init(
                statusCode: 422,
                code: "timestamp_out_of_window",
                message: "Proof timestampBucket is outside the allowed clock window."
            )
        }

        var disk = try loadEnvelopeStrict()
        sweepExpiredOnWrite(&disk, now: now)
        guard let idx = disk.sessions.firstIndex(where: { $0.sessionId.lowercased() == sid }) else {
            throw .init(statusCode: 404, code: "session_not_found", message: "Aztec handoff session not found.")
        }
        var current = disk.sessions[idx]
        guard current.isPreviewNetwork && AztecZkTlsPrivacyGuard.isPreviewNetworkWire(current.network) else {
            throw .init(statusCode: 403, code: "mainnet_locked", message: "Mainnet remains locked.")
        }
        guard current.action == .fund || current.action == .claim else {
            throw .init(statusCode: 422, code: "invalid_action", message: "Handoff action must be fund or claim.")
        }
        guard sub.proofScheme == current.zkTlsScheme else {
            throw .init(
                statusCode: 422,
                code: "scheme_mismatch",
                message: "Proof scheme \(sub.proofScheme.rawValue) does not match \(current.zkTlsScheme.rawValue)."
            )
        }
        guard !current.status.isTerminal, current.status != .awaitingDesktopApproval, current.status != .provingAztecNote else {
            throw .init(statusCode: 409, code: "invalid_state", message: "Handoff session is already \(current.status.rawValue).")
        }
        if current.network == "aztec-testnet" && (!desktopTorRouted || sub.networkMode != "tor_only") {
            throw .init(statusCode: 403, code: "tor_required", message: "Aztec Testnet proofs require active desktop Tor routing.")
        }
        try checkNullifierAvailable(disk: disk, network: current.network, nullifier: sub.nullifierHash)
        guard (AztecZkTlsPrivacyGuard.minFiatAmountMinor...AztecZkTlsPrivacyGuard.maxFiatAmountMinor)
            .contains(current.fiatAmountMinor) else {
            throw .init(statusCode: 422, code: "amount_out_of_bounds", message: "Amount must be between 1.00 and 5,000.00.")
        }
        let (amountMicroUSD, overflow) = UInt64(current.fiatAmountMinor).multipliedReportingOverflow(by: 10_000)
        guard !overflow else {
            throw .init(statusCode: 422, code: "amount_out_of_bounds", message: "Amount overflows micro-USD bounds.")
        }
        guard sub.publicSignals.fiatCurrency.uppercased() == current.fiatCurrency.rawValue,
              sub.publicSignals.fiatAmountMinor == current.fiatAmountMinor,
              sub.publicSignals.recipientCommitment == current.recipientCommitment else {
            throw .init(statusCode: 422, code: "signal_mismatch", message: "Proof public signals do not match this handoff intent.")
        }

        let expectedRevision = current.revision
        let approvalUUID = UUID()
        let artifactBytes = Self.canonicalJSON([
            "action": current.action.rawValue,
            "intentHash": current.intentHash,
            "network": current.network,
            "nullifierHash": sub.nullifierHash,
            "proofCommitment": sub.proofCommitment,
            "sessionId": current.sessionId,
            "targetAsset": current.targetAsset.rawValue,
        ])
        let artifactSha = AztecZkTlsPrivacyGuard.sha256Digest(artifactBytes)
        let isClaim = current.action == .claim
        var warnings: [String] = []
        if let anchor = cleanAnchor, cryptoVerified {
            warnings.append("Cryptographically verified locally via \(sub.proofScheme.displayLabel) (anchor: \(anchor)).")
        } else {
            warnings.append("Unverified preview handoff stub: desktop checked SHA-256 commitment only.")
        }
        warnings.append("Preview network (\(current.network)). Aztec Mainnet remains locked until audit completes.")
        if current.fiatCurrency != .usd {
            warnings.append("Nominal 1:1 USD micro-amount used for approval review (no live FX conversion).")
        }
        if current.fiatAmountMinor >= AztecZkTlsPrivacyGuard.earlyLaunchCapMinor {
            warnings.append("Exceeds zk.money early-launch < $2,500 guidance.")
        }
        let protocolBadge = cryptoVerified
            ? "Aztec + zk.money · Revolut zkTLS (Verified)"
            : "Aztec + zk.money · Revolut zkTLS (Preview Stub)"
        let aztecMeta = AztecZkTlsApprovalMetadata(
            protocolBadge: protocolBadge,
            network: current.network,
            isPreviewNetwork: true,
            fiatRail: "revolut",
            fiatAmountDisplay: current.expectedAmountDisplay,
            zkTlsScheme: sub.proofScheme.rawValue,
            notaryLabel: cleanNotary,
            proofCommitment: sub.proofCommitment,
            nullifierHash: sub.nullifierHash,
            aztecRecipientShort: current.aztecRecipientShort,
            torRouted: desktopTorRouted,
            localProofVerified: cryptoVerified,
            warnings: warnings
        )
        let title = if cryptoVerified {
            isClaim ? "Claim Revolut zkTLS -> Private Aztec" : "Fund Private Aztec via Revolut zkTLS"
        } else {
            isClaim ? "Claim Revolut zkTLS (Preview Stub)" : "Fund Aztec via Revolut zkTLS (Preview Stub)"
        }
        let reason = if let anchor = cleanAnchor, cryptoVerified {
            "Verified \(sub.proofScheme.displayLabel) attestation locally (\(anchor)). Approve to settle in Aztec PXE."
        } else {
            "Review unverified zkTLS commitment stub (no live PXE settlement yet)."
        }
        let approval = CloakRemoteApprovalCreateInput(
            id: approvalUUID,
            kind: isClaim ? .aztecZkTlsClaim : .aztecZkTlsFund,
            title: title,
            summary: "\(current.expectedAmountDisplay) -> \(current.targetAsset.rawValue) "
                + "on \(current.network) via \(sub.proofScheme.displayLabel)",
            amountMicroUSD: amountMicroUSD,
            formattedAmount: current.expectedAmountDisplay,
            sourceRail: "revolut_zktls",
            destinationRail: "aztec_zkmoney",
            destinationAddress: nil,
            reason: reason,
            ttlSeconds: 300,
            privacyMetadata: CloakApprovalPrivacyMetadata(
                protocolBadge: aztecMeta.protocolBadge,
                aspStatus: "not_applicable",
                aspRoot: nil,
                proofCommitment: sub.proofCommitment,
                relayerFeeFormatted: nil,
                pqScheme: nil,
                frameNonce: nil,
                torRouted: desktopTorRouted,
                spendGuardrailCap: "< $2,500 guidance",
                formalModelRef: "PhoneCompanionBrokerAndLock"
            ),
            aztecZkTlsMetadata: aztecMeta,
            schemaVersion: 3,
            stage: isClaim ? "execute" : "claimOrFund",
            artifactOrArgsSha256: artifactSha,
            currency: current.fiatCurrency.rawValue,
            policyEpoch: policyEpoch,
            postureHash: authHash.rawValue,
            approvingPrincipalId: approvingPrincipalId
        )

        current.status = .awaitingDesktopApproval
        current.notaryLabel = cleanNotary
        current.torRouted = desktopTorRouted
        current.localProofVerified = cryptoVerified
        current.verifiedTrustAnchor = cryptoVerified ? cleanAnchor : nil
        current.proofCommitment = sub.proofCommitment
        current.nullifierHash = sub.nullifierHash
        current.approvalId = approvalUUID.uuidString.lowercased()
        current.revision += 1
        current.updatedAt = Self.rfc3339(now)
        current.errorMessage = nil

        return PreparedAztecProof(
            sessionId: current.sessionId,
            network: current.network,
            expectedRevision: expectedRevision,
            updatedSession: current,
            nullifierHash: sub.nullifierHash,
            approval: approval
        )
    }

    /// Atomically commits a previously prepared proof after approval IPC has succeeded.
    public func commitPreparedProof(
        _ prepared: PreparedAztecProof,
        now: Date = .now
    ) throws(AztecZkTlsStoreError) -> AztecZkTlsHandoffSession {
        var disk = try loadEnvelopeStrict()
        sweepExpiredOnWrite(&disk, now: now)
        guard let idx = disk.sessions.firstIndex(where: { $0.sessionId.lowercased() == prepared.sessionId.lowercased() }) else {
            throw .init(statusCode: 404, code: "session_not_found", message: "Aztec handoff session not found.")
        }
        let current = disk.sessions[idx]
        guard current.revision == prepared.expectedRevision,
              !current.status.isTerminal,
              current.status != .awaitingDesktopApproval,
              current.status != .provingAztecNote else {
            throw .init(statusCode: 409, code: "session_conflict", message: "Handoff session changed while enqueuing approval.")
        }
        try checkNullifierAvailable(disk: disk, network: prepared.network, nullifier: prepared.nullifierHash)
        disk.sessions[idx] = prepared.updatedSession
        var netSpent = disk.spentNullifiersByNetwork[prepared.network] ?? []
        netSpent.append(prepared.nullifierHash)
        disk.spentNullifiersByNetwork[prepared.network] = netSpent
        try saveEnvelope(disk)
        return prepared.updatedSession
    }

    public func submitProof(
        sessionId: String,
        _ sub: AztecZkTlsProofSubmission,
        policyEpoch: UInt64,
        postureHash: String,
        desktopTorRouted: Bool,
        approvingPrincipalId: String? = nil,
        cryptographicTrustAnchor: String? = nil,
        now: Date = .now
    ) throws(AztecZkTlsStoreError) -> (session: AztecZkTlsHandoffSession, approval: CloakRemoteApprovalCreateInput) {
        let prepared = try prepareProof(
            sessionId: sessionId,
            sub,
            policyEpoch: policyEpoch,
            postureHash: postureHash,
            desktopTorRouted: desktopTorRouted,
            approvingPrincipalId: approvingPrincipalId,
            cryptographicTrustAnchor: cryptographicTrustAnchor,
            now: now
        )
        let committed = try commitPreparedProof(prepared, now: now)
        return (committed, prepared.approval)
    }

    private func checkNullifierAvailable(
        disk: DiskEnvelope,
        network: String,
        nullifier: String
    ) throws(AztecZkTlsStoreError) {
        let netSpent = disk.spentNullifiersByNetwork[network] ?? []
        guard !netSpent.contains(nullifier), !disk.spentNullifiers.contains(nullifier) else {
            throw .init(statusCode: 409, code: "nullifier_replayed", message: "This Revolut payment nullifier has already been used.")
        }
        guard netSpent.count < maxNullifiersPerNetwork else {
            throw .init(
                statusCode: 507,
                code: "nullifier_store_full",
                message: "Anti-replay nullifier log is full for \(network); refusing new proofs without eviction."
            )
        }
    }

    @discardableResult
    public func reconcileApproval(
        approvalId: String,
        approved: Bool,
        note: String? = nil,
        noteCommitment: String? = nil,
        txHash: String? = nil,
        now: Date = .now
    ) throws(AztecZkTlsStoreError) -> AztecZkTlsHandoffSession? {
        let target = approvalId.lowercased()
        var disk = try loadEnvelopeStrict()
        sweepExpiredOnWrite(&disk, now: now)
        guard let idx = disk.sessions.firstIndex(where: { $0.approvalId?.lowercased() == target }) else { return nil }
        var current = disk.sessions[idx]
        guard current.status == .awaitingDesktopApproval || current.status == .provingAztecNote else { return current }
        if approved {
            if current.localProofVerified,
               let noteCommitment,
               AztecZkTlsPrivacyGuard.isValidSha256Digest(noteCommitment),
               let txHash,
               AztecZkTlsPrivacyGuard.isValidOnchainTxHash(txHash)
            {
                current.status = .settledShielded
                current.noteCommitment = noteCommitment
                current.txHash = txHash
                current.errorMessage = nil
            } else if current.localProofVerified {
                current.status = .provingAztecNote
                if let noteCommitment, AztecZkTlsPrivacyGuard.isValidSha256Digest(noteCommitment) {
                    current.noteCommitment = noteCommitment
                }
                current.txHash = nil
                current.errorMessage = note
                    ?? "Verified proof approved; awaiting confirmed onchain L1/L2 settlement tx."
            } else {
                current.status = .approvedPreviewStub
                current.noteCommitment = nil
                current.txHash = nil
                current.errorMessage = "Approved locally (preview stub); awaiting real zkTLS verifier and PXE settlement."
            }
        } else {
            current.status = .rejected
            current.errorMessage = note ?? "Approval rejected or expired."
        }
        current.revision += 1
        current.updatedAt = Self.rfc3339(now)
        disk.sessions[idx] = current
        try saveEnvelope(disk)
        return current
    }

    @discardableResult
    public func cancelSession(sessionId: String, now: Date = .now) throws(AztecZkTlsStoreError) -> AztecZkTlsHandoffSession? {
        let target = sessionId.lowercased()
        var disk = try loadEnvelopeStrict()
        guard let idx = disk.sessions.firstIndex(where: { $0.sessionId.lowercased() == target }) else { return nil }
        var current = disk.sessions[idx]
        guard !current.status.isTerminal else { return current }
        current.status = .rejected
        current.errorMessage = "Cancelled by user."
        current.revision += 1
        current.updatedAt = Self.rfc3339(now)
        disk.sessions[idx] = current
        try saveEnvelope(disk)
        return current
    }

    private func effectiveSession(_ s: AztecZkTlsHandoffSession, now: Date) -> AztecZkTlsHandoffSession {
        guard !s.status.isTerminal,
              let exp = CloakCompanionUX.parseRFC3339(s.expiresAt),
              exp <= now else { return s }
        var copy = s
        copy.status = .expired
        return copy
    }

    private func sweepExpiredOnWrite(_ disk: inout DiskEnvelope, now: Date) {
        let ts = Self.rfc3339(now)
        for i in disk.sessions.indices {
            if !disk.sessions[i].status.isTerminal,
               let exp = CloakCompanionUX.parseRFC3339(disk.sessions[i].expiresAt),
               exp <= now {
                disk.sessions[i].status = .expired
                disk.sessions[i].revision += 1
                disk.sessions[i].updatedAt = ts
            }
        }
    }

    private func loadEnvelope() -> DiskEnvelope {
        (try? loadEnvelopeStrict()) ?? DiskEnvelope()
    }

    private func loadEnvelopeStrict() throws(AztecZkTlsStoreError) -> DiskEnvelope {
        let data: Data
        do {
            data = try Data(contentsOf: fileURL)
        } catch let err as NSError where
            (err.domain == NSCocoaErrorDomain && err.code == NSFileReadNoSuchFileError)
            || (err.domain == NSPOSIXErrorDomain && err.code == Int(ENOENT))
        {
            return DiskEnvelope()
        } catch {
            throw .init(
                statusCode: 500,
                code: "corrupt_handoff_store",
                message: "Could not read handoff store; refusing write to preserve anti-replay history."
            )
        }
        do {
            return try JSONDecoder().decode(DiskEnvelope.self, from: data)
        } catch {
            throw .init(
                statusCode: 500,
                code: "corrupt_handoff_store",
                message: "Handoff store is corrupt; refusing write to preserve anti-replay history."
            )
        }
    }

    private func saveEnvelope(_ env: DiskEnvelope) throws(AztecZkTlsStoreError) {
        let enc = JSONEncoder()
        enc.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? enc.encode(env) else {
            throw .init(statusCode: 500, code: "persist_failed", message: "Could not encode handoff state.")
        }
        do {
            try Places.writeOwnerOnlyAtomically(data, to: fileURL, excludeFromBackup: true)
        } catch {
            throw .init(statusCode: 500, code: "persist_failed", message: "Could not save handoff state.")
        }
    }

    private static func canonicalJSON(_ obj: [String: Any]) -> Data {
        (try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data()
    }

    private static func rfc3339(_ date: Date) -> String {
        let fmt = ISO8601DateFormatter()
        fmt.formatOptions = [.withInternetDateTime]
        return fmt.string(from: date)
    }
}
