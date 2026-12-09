import CloakControl
import CloakFFI
import CryptoKit
import Foundation
import Security

public enum RegentsAccountConstants {
    public static let defaultAPIBase = URL(string: "https://regents.sh")!, signDomain = "cloak-regents-link-v1"
    public static let defaultV1Scopes = ["identity:read", "devices:pair", "wallets:read"], defaultTTLSeconds: Int64 = 300
}

public enum RegentsAccountError: Error, LocalizedError, Equatable, Sendable {
    case profileBlocked(String), invalidEndpoint(String), httpsRequired, challengeExpired
    case challengeRejected(String), network(String), protocolError(String), storage(String)

    public var errorDescription: String? {
        switch self {
        case .profileBlocked(let msg), .challengeRejected(let msg), .network(let msg): msg
        case .invalidEndpoint(let msg): "Invalid Regents account endpoint: \(msg)"
        case .httpsRequired: "HTTPS is required for Regents account links (no HTTP or redirects)."
        case .challengeExpired: "This QR code expired. Generate a fresh code to continue."
        case .protocolError(let msg): "Unexpected Regents server response: \(msg)"
        case .storage(let msg): "Could not access local Keychain storage: \(msg)"
        }
    }
}

public struct LinkedPrivyWallet: Codable, Equatable, Hashable, Identifiable, Sendable {
    public var id: String { "\(chainType):\(address.lowercased())" }
    public let chainType: String, address: String, walletClientType: String, readOnly: Bool

    public init(chainType: String, address: String, walletClientType: String, readOnly: Bool = true) {
        self.chainType = chainType; self.address = address; self.walletClientType = walletClientType; self.readOnly = true
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        chainType = try c.decode(String.self, forKey: .chainType); address = try c.decode(String.self, forKey: .address)
        walletClientType = try c.decode(String.self, forKey: .walletClientType); _ = try c.decodeIfPresent(Bool.self, forKey: .readOnly); readOnly = true
    }
}

public struct LinkedRegentsDevice: Codable, Equatable, Hashable, Identifiable, Sendable {
    public var id: String { deviceId }
    public let deviceId: String, platform: String, label: String, boxPubKeyB64Url: String, lastSeenAtUnix: Int64
    public init(deviceId: String, platform: String, label: String, boxPubKeyB64Url: String = "", lastSeenAtUnix: Int64) {
        self.deviceId = deviceId; self.platform = platform; self.label = label; self.boxPubKeyB64Url = boxPubKeyB64Url; self.lastSeenAtUnix = lastSeenAtUnix
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        deviceId = try c.decode(String.self, forKey: .deviceId); platform = try c.decode(String.self, forKey: .platform)
        label = try c.decode(String.self, forKey: .label); boxPubKeyB64Url = (try? c.decodeIfPresent(String.self, forKey: .boxPubKeyB64Url)) ?? ""
        lastSeenAtUnix = try c.decode(Int64.self, forKey: .lastSeenAtUnix)
    }
}

public struct RegentsAccountSummary: Codable, Equatable, Sendable {
    public let privyUserId: String, handle: String?, displayName: String?, linkedWallets: [LinkedPrivyWallet], linkedDevices: [LinkedRegentsDevice]

    public init(privyUserId: String, handle: String? = nil, displayName: String? = nil, linkedWallets: [LinkedPrivyWallet] = [], linkedDevices: [LinkedRegentsDevice] = []) {
        self.privyUserId = privyUserId; self.handle = handle; self.displayName = displayName
        self.linkedWallets = linkedWallets.map { LinkedPrivyWallet(chainType: $0.chainType, address: $0.address, walletClientType: $0.walletClientType, readOnly: true) }
        self.linkedDevices = linkedDevices
    }

    public var primaryLabel: String {
        [handle, displayName].compactMap { $0 }.first { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } ?? privyUserId
    }
}

public struct PendingRegentsDeviceLink: Sendable {
    public let linkId: String, shortCode: String, qrUrl: URL, pollIntervalSeconds: Int, expiresAtUnix: Int64
    public let requestedScopes: [String], deviceSigningPubKeyB64Url: String, deviceBoxPubKeyB64Url: String
    let pkceVerifier: String, signingPrivateKeyRaw: Data

    public init(
        linkId: String, shortCode: String, qrUrl: URL, pollIntervalSeconds: Int, expiresAtUnix: Int64, requestedScopes: [String],
        deviceSigningPubKeyB64Url: String, deviceBoxPubKeyB64Url: String, pkceVerifier: String, signingPrivateKeyRaw: Data
    ) {
        self.linkId = linkId; self.shortCode = shortCode; self.qrUrl = qrUrl; self.pollIntervalSeconds = pollIntervalSeconds
        self.expiresAtUnix = expiresAtUnix; self.requestedScopes = requestedScopes; self.deviceSigningPubKeyB64Url = deviceSigningPubKeyB64Url
        self.deviceBoxPubKeyB64Url = deviceBoxPubKeyB64Url; self.pkceVerifier = pkceVerifier; self.signingPrivateKeyRaw = signingPrivateKeyRaw
    }
}

public enum RegentsDeviceLinkPollStatus: Equatable, Sendable {
    case pending(expiresAtUnix: Int64), approved(deviceId: String, account: RegentsAccountSummary), denied, expired, consumed
}

public struct RegentsAccountStatus: Equatable, Sendable {
    public let connected: Bool, suspendedByProfile: Bool, allowedInCurrentProfile: Bool
    public let profileNotice: String?, deviceId: String?, account: RegentsAccountSummary?, sessionExpiresAtUnix: Int64?

    public init(connected: Bool, suspendedByProfile: Bool, allowedInCurrentProfile: Bool, profileNotice: String?, deviceId: String?, account: RegentsAccountSummary?, sessionExpiresAtUnix: Int64?) {
        self.connected = connected; self.suspendedByProfile = suspendedByProfile; self.allowedInCurrentProfile = allowedInCurrentProfile
        self.profileNotice = profileNotice; self.deviceId = deviceId; self.account = account; self.sessionExpiresAtUnix = sessionExpiresAtUnix
    }
}

public struct SealedRegentsAccountSession: Codable, Equatable, Sendable {
    public let version: Int, deviceId: String, deviceSessionToken: String, sessionExpiresAtUnix: Int64
    public let deviceSigningPubKeyB64Url: String, deviceBoxPubKeyB64Url: String
    public var account: RegentsAccountSummary
}
private func decodeFlexibleID<K: CodingKey>(_ c: KeyedDecodingContainer<K>, forKey key: K) -> String {
    if let s = try? c.decode(String.self, forKey: key) { return s }
    if let i = try? c.decode(Int64.self, forKey: key) { return String(i) }
    return ""
}
public struct RegentsDirectoryEntry: Codable, Equatable, Identifiable, Sendable {
    public var id: String { deviceId }
    public let deviceId, platform, label: String
    public let boxPubKeyB64Url, tailscaleOrigin, fingerprint: String?
    public let activeAtKeyboard: Bool?, lastSeenAtUnix: Int64?
    public init(deviceId: String, platform: String, label: String, boxPubKeyB64Url: String? = nil, tailscaleOrigin: String? = nil, fingerprint: String? = nil, activeAtKeyboard: Bool? = nil, lastSeenAtUnix: Int64? = nil) {
        self.deviceId = deviceId; self.platform = platform; self.label = label; self.boxPubKeyB64Url = boxPubKeyB64Url
        self.tailscaleOrigin = tailscaleOrigin; self.fingerprint = fingerprint; self.activeAtKeyboard = activeAtKeyboard; self.lastSeenAtUnix = lastSeenAtUnix
    }
}
public struct RegentsDirectorySprite: Codable, Equatable, Identifiable, Sendable {
    public let id, spriteName, status: String; public let url, observedAt: String?; public let wakeOnOpenOnly: Bool
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = decodeFlexibleID(c, forKey: .id); spriteName = (try? c.decode(String.self, forKey: .spriteName)) ?? ""
        url = try? c.decodeIfPresent(String.self, forKey: .url); status = (try? c.decode(String.self, forKey: .status)) ?? "stopped"
        observedAt = try? c.decodeIfPresent(String.self, forKey: .observedAt); wakeOnOpenOnly = (try? c.decode(Bool.self, forKey: .wakeOnOpenOnly)) ?? true
    }
}
public struct RegentsDirectoryAgent: Codable, Equatable, Identifiable, Sendable {
    public let id, name, harness, wallet: String; public let lastContactAt: String?
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = decodeFlexibleID(c, forKey: .id); name = (try? c.decode(String.self, forKey: .name)) ?? ""
        harness = (try? c.decode(String.self, forKey: .harness)) ?? ""; wallet = (try? c.decode(String.self, forKey: .wallet)) ?? ""
        lastContactAt = try? c.decodeIfPresent(String.self, forKey: .lastContactAt)
    }
}
public struct RegentsDirectoryResponse: Codable, Equatable, Sendable {
    public let privyUserId: String; public let desktopActiveAtKeyboard: Bool
    public let cloakDesktops: [RegentsDirectoryEntry]; public let cloudSprites: [RegentsDirectorySprite]; public let siwaAgents: [RegentsDirectoryAgent]
    public init(privyUserId: String = "", desktopActiveAtKeyboard: Bool = false, cloakDesktops: [RegentsDirectoryEntry] = [], cloudSprites: [RegentsDirectorySprite] = [], siwaAgents: [RegentsDirectoryAgent] = []) {
        self.privyUserId = privyUserId; self.desktopActiveAtKeyboard = desktopActiveAtKeyboard
        self.cloakDesktops = cloakDesktops; self.cloudSprites = cloudSprites; self.siwaAgents = siwaAgents
    }
}
public struct RegentsInboxItem: Codable, Equatable, Identifiable, Sendable {
    public let id, kind, title, summary, status: String
    public let approvalKind, externalId, machineId, machineName, pushSuppressedReason, createdAt, expiresAt, updatedAt: String?
    public init(id: String, kind: String, approvalKind: String? = nil, externalId: String? = nil, machineId: String? = nil, machineName: String? = nil, title: String, summary: String, status: String, pushSuppressedReason: String? = nil, createdAt: String? = nil, expiresAt: String? = nil, updatedAt: String? = nil) {
        self.id = id; self.kind = kind; self.approvalKind = approvalKind; self.externalId = externalId; self.machineId = machineId
        self.machineName = machineName; self.title = title; self.summary = summary; self.status = status
        self.pushSuppressedReason = pushSuppressedReason; self.createdAt = createdAt; self.expiresAt = expiresAt; self.updatedAt = updatedAt
    }
}
public struct RegentsInboxResponse: Codable, Equatable, Sendable {
    public let desktopActiveAtKeyboard: Bool; public let items: [RegentsInboxItem]
    public init(desktopActiveAtKeyboard: Bool = false, items: [RegentsInboxItem] = []) { self.desktopActiveAtKeyboard = desktopActiveAtKeyboard; self.items = items }
}
public struct RegentsInboxCreateResponse: Codable, Equatable, Sendable {
    public let item: RegentsInboxItem; public let suppressMobilePush: Bool
}
public struct RegentsInboxApprovalRequest: Codable, Equatable, Sendable {
    public let kind, title, summary: String
    public let approvalKind, externalId, machineId, machineName, expiresAt: String?
    public init(kind: String = "cloak_approval", approvalKind: String? = nil, externalId: String? = nil, machineId: String? = nil, machineName: String? = nil, title: String, summary: String, expiresAt: String? = nil) {
        self.kind = kind; self.approvalKind = approvalKind; self.externalId = externalId; self.machineId = machineId
        self.machineName = machineName; self.title = title; self.summary = summary; self.expiresAt = expiresAt
    }
}
public protocol RegentsAccountSessionStorage: Sendable {
    func load() throws(RegentsAccountError) -> SealedRegentsAccountSession?
    func save(_ session: SealedRegentsAccountSession) throws(RegentsAccountError)
    func clear() throws(RegentsAccountError)
}

public struct KeychainRegentsAccountStorage: RegentsAccountSessionStorage {
    private let service: String, accountName: String, label: String

    public init(service: String = KeychainStore.service("sh.regents.cloak.regents-account"), accountName: String = "regents-account-session-v1", label: String = "Regents Cloak Account Session") {
        self.service = service; self.accountName = accountName; self.label = label
    }

    private var item: [String: Any] { [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: accountName] }

    public func load() throws(RegentsAccountError) -> SealedRegentsAccountSession? {
        let r = KeychainStore.readData(matching: item, migrationLabel: label)
        if r.status == errSecItemNotFound { return nil }
        guard r.status == errSecSuccess, let data = r.data else { throw .storage("status \(r.status)") }
        do { return try JSONDecoder().decode(SealedRegentsAccountSession.self, from: data) } catch { throw .protocolError("saved session unreadable") }
    }

    public func save(_ session: SealedRegentsAccountSession) throws(RegentsAccountError) {
        let data: Data; do { data = try JSONEncoder().encode(session) } catch { throw .storage("encode failed") }
        let s = KeychainStore.upsert(base: item, label: label, data: data); guard s == errSecSuccess else { throw .storage("save status \(s)") }
    }

    public func clear() throws(RegentsAccountError) {
        let s = KeychainStore.delete(matching: item); guard s == errSecSuccess || s == errSecItemNotFound else { throw .storage("delete status \(s)") }
    }
}

public struct RegentsHTTPResponse: Sendable {
    public let statusCode: Int, body: Data
    public init(statusCode: Int, body: Data) { self.statusCode = statusCode; self.body = body }
}

public protocol RegentsAccountTransport: Sendable { func send(_ request: URLRequest) async throws(RegentsAccountError) -> RegentsHTTPResponse }

public final class NoRedirectRegentsTransport: NSObject, RegentsAccountTransport, URLSessionTaskDelegate, @unchecked Sendable {
    private lazy var session: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 15; cfg.timeoutIntervalForResource = 20
        cfg.httpShouldSetCookies = false; cfg.httpCookieAcceptPolicy = .never; cfg.urlCache = nil
        return URLSession(configuration: cfg, delegate: self, delegateQueue: nil)
    }()
    public override init() { super.init() }

    public func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }

    public func send(_ request: URLRequest) async throws(RegentsAccountError) -> RegentsHTTPResponse {
        do {
            let (data, response) = try await session.data(for: request)
            guard let http = response as? HTTPURLResponse else { throw RegentsAccountError.protocolError("non-HTTP response") }
            return RegentsHTTPResponse(statusCode: http.statusCode, body: data)
        } catch let err as RegentsAccountError { throw err } catch { throw .network(error.localizedDescription) }
    }
}

public enum RegentsAccountCrypto {
    private struct PKCEPairRes: Decodable { let verifier, challenge: String }
    private struct VerifierReq: Encodable { let verifier: String }
    private struct ChallengeRes: Decodable { let challenge: String }
    private struct PollMsgReq: Encodable { let linkId, pkceVerifier: String }
    private struct MsgRes: Decodable { let message: String }
    private struct VerifyReq: Encodable { let publicKeyB64, signatureB64, linkId, pkceVerifier: String }
    private struct ValidRes: Decodable { let valid: Bool }

    public static func base64URLNoPad(_ data: Data) -> String {
        data.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }
    public static func decodeBase64URLNoPad(_ value: String) -> Data? {
        var b64 = value.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        let rem = b64.count % 4; if rem != 0 { b64 += String(repeating: "=", count: 4 - rem) }; return Data(base64Encoded: b64)
    }
    public static func generatePKCEPair() -> (verifier: String, challengeS256: String) {
        let p: PKCEPairRes = try! CloakFFI.invoke("regents_account.generate_pkce_pair"); return (p.verifier, p.challenge)
    }
    public static func pkceS256Challenge(for verifier: String) -> String {
        (try! CloakFFI.invoke("regents_account.compute_pkce_s256_challenge", params: VerifierReq(verifier: verifier)) as ChallengeRes).challenge
    }
    public static func canonicalPollMessage(linkId: String, pkceVerifier: String) -> String {
        (try! CloakFFI.invoke("regents_account.canonical_link_poll_message", params: PollMsgReq(linkId: linkId, pkceVerifier: pkceVerifier)) as MsgRes).message
    }
    public static func verifyPollSignature(publicKeyB64Url: String, linkId: String, pkceVerifier: String, signatureB64Url: String) -> Bool {
        (try? CloakFFI.invoke("regents_account.verify_link_poll_signature", params: VerifyReq(publicKeyB64: publicKeyB64Url, signatureB64: signatureB64Url, linkId: linkId, pkceVerifier: pkceVerifier)) as ValidRes)?.valid ?? false
    }
}

public struct RegentsAccountClient: Sendable {
    public let apiBase: URL, allowLoopbackHTTPForTests: Bool
    public let storage: any RegentsAccountSessionStorage, transport: any RegentsAccountTransport, nowUnix: @Sendable () -> Int64

    public init(
        apiBase: URL = RegentsAccountConstants.defaultAPIBase, allowLoopbackHTTPForTests: Bool = false,
        storage: any RegentsAccountSessionStorage = KeychainRegentsAccountStorage(),
        transport: any RegentsAccountTransport = NoRedirectRegentsTransport(),
        nowUnix: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970) }
    ) throws(RegentsAccountError) {
        try Self.validateURL(apiBase, allowLoopbackHTTP: allowLoopbackHTTPForTests)
        self.apiBase = apiBase; self.allowLoopbackHTTPForTests = allowLoopbackHTTPForTests; self.storage = storage; self.transport = transport; self.nowUnix = nowUnix
    }

    public static func assertAllowed(in profile: SecurityProfile) throws(RegentsAccountError) {
        guard profile.allowsCloudIntegrations else { throw .profileBlocked(profile.refusalMessage(for: "Regents Account (Privy)")) }
    }

    public static func validateURL(_ url: URL, allowLoopbackHTTP: Bool) throws(RegentsAccountError) {
        guard let c = URLComponents(url: url, resolvingAgainstBaseURL: true), let scheme = c.scheme?.lowercased(), let host = c.host?.lowercased(), !host.isEmpty else {
            throw .invalidEndpoint(url.absoluteString)
        }
        if c.user != nil || c.password != nil { throw .invalidEndpoint("embedded URL credentials are not allowed") }
        if scheme == "https" || (scheme == "http" && allowLoopbackHTTP && (host == "127.0.0.1" || host == "localhost")) { return }
        throw .httpsRequired
    }

    public func status(in profile: SecurityProfile) throws(RegentsAccountError) -> RegentsAccountStatus {
        let allowed = profile.allowsCloudIntegrations
        guard let s = try storage.load() else {
            return RegentsAccountStatus(connected: false, suspendedByProfile: false, allowedInCurrentProfile: allowed,
                                        profileNotice: allowed ? nil : profile.refusalMessage(for: "Regents Account (Privy)"),
                                        deviceId: nil, account: nil, sessionExpiresAtUnix: nil)
        }
        return RegentsAccountStatus(connected: true, suspendedByProfile: !allowed, allowedInCurrentProfile: allowed,
                                    profileNotice: allowed ? nil : "Regents Account paused under \(profile.title) (zero background requests).",
                                    deviceId: s.deviceId, account: s.account, sessionExpiresAtUnix: s.sessionExpiresAtUnix)
    }

    public static func validateOptionalTailscaleOrigin(_ raw: String?) throws(RegentsAccountError) -> String? {
        guard let t = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty else { return nil }
        guard CloakPairingPayload.isValidTailscaleOrigin(t) else { throw .invalidEndpoint("tailscaleOrigin must be an https://*.ts.net origin.") }
        return t.hasSuffix("/") ? String(t.dropLast()) : t
    }

    public func startDeviceLink(profile: SecurityProfile, deviceLabel: String, platform: String = "macos", cloakVersion: String, tailscaleOrigin: String? = nil, fingerprint: String? = nil) async throws(RegentsAccountError) -> PendingRegentsDeviceLink {
        try Self.assertAllowed(in: profile)
        let validTS = try Self.validateOptionalTailscaleOrigin(tailscaleOrigin)
        let cleanFP = fingerprint.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.flatMap { $0.isEmpty ? nil : $0 }
        let signingKey = Curve25519.Signing.PrivateKey(), boxKey = Curve25519.KeyAgreement.PrivateKey()
        let signingPubB64 = RegentsAccountCrypto.base64URLNoPad(signingKey.publicKey.rawRepresentation)
        let boxPubB64 = RegentsAccountCrypto.base64URLNoPad(boxKey.publicKey.rawRepresentation)
        let (verifier, challenge) = RegentsAccountCrypto.generatePKCEPair()
        struct StartBody: Encodable { let deviceLabel, platform, cloakVersion, deviceSigningPubKeyB64Url, deviceBoxPubKeyB64Url, pkceChallengeS256: String; let requestedScopes: [String]; let tailscaleOrigin, fingerprint: String? }
        struct StartReply: Decodable { let linkId, shortCode, qrUrl: String; let pollIntervalSeconds: Int?; let expiresAtUnix: Int64 }

        let startBody = try encodeJSON(StartBody(deviceLabel: deviceLabel.trimmingCharacters(in: .whitespacesAndNewlines), platform: platform, cloakVersion: cloakVersion,
                                                 deviceSigningPubKeyB64Url: signingPubB64, deviceBoxPubKeyB64Url: boxPubB64, pkceChallengeS256: challenge,
                                                 requestedScopes: RegentsAccountConstants.defaultV1Scopes, tailscaleOrigin: validTS, fingerprint: cleanFP), error: "could not encode start request")
        let resp = try await sendRequest(path: "api/v1/cloak/device-link/start", method: "POST", bodyData: startBody)
        guard (200..<300).contains(resp.statusCode) else { throw .network("Regents link service returned HTTP \(resp.statusCode).") }
        let wire: StartReply = try decodeJSON(resp.body, error: "malformed start reply")
        guard let qrURL = URL(string: wire.qrUrl) else { throw .protocolError("invalid qrUrl") }
        try Self.validateURL(qrURL, allowLoopbackHTTP: allowLoopbackHTTPForTests)
        return PendingRegentsDeviceLink(linkId: wire.linkId, shortCode: wire.shortCode, qrUrl: qrURL, pollIntervalSeconds: max(1, min(30, wire.pollIntervalSeconds ?? 2)),
                                        expiresAtUnix: wire.expiresAtUnix, requestedScopes: RegentsAccountConstants.defaultV1Scopes,
                                        deviceSigningPubKeyB64Url: signingPubB64, deviceBoxPubKeyB64Url: boxPubB64, pkceVerifier: verifier, signingPrivateKeyRaw: signingKey.rawRepresentation)
    }

    public func pollDeviceLink(profile: SecurityProfile, pending: PendingRegentsDeviceLink, currentProfile: (@Sendable () -> SecurityProfile)? = nil) async throws(RegentsAccountError) -> RegentsDeviceLinkPollStatus {
        try Self.assertAllowed(in: profile)
        if nowUnix() >= pending.expiresAtUnix { throw .challengeExpired }
        let sigB64: String
        do {
            let key = try Curve25519.Signing.PrivateKey(rawRepresentation: pending.signingPrivateKeyRaw)
            sigB64 = RegentsAccountCrypto.base64URLNoPad(try key.signature(for: Data(RegentsAccountCrypto.canonicalPollMessage(linkId: pending.linkId, pkceVerifier: pending.pkceVerifier).utf8)))
        } catch { throw .protocolError("could not sign poll request") }
        struct PollBody: Encodable { let linkId, pkceVerifier, deviceSignatureB64Url: String }
        struct PollReply: Decodable { let status: String; let expiresAtUnix, sessionExpiresAtUnix: Int64?; let deviceId, deviceSessionToken: String?; let account: RegentsAccountSummary? }

        let pollBody = try encodeJSON(PollBody(linkId: pending.linkId, pkceVerifier: pending.pkceVerifier, deviceSignatureB64Url: sigB64), error: "could not encode poll request")
        let resp = try await sendRequest(path: "api/v1/cloak/device-link/poll", method: "POST", bodyData: pollBody)
        try Self.assertAllowed(in: currentProfile?() ?? profile)
        if resp.statusCode == 410 { return .expired }
        let wire: PollReply = try decodeJSON(resp.body, error: "malformed poll reply")
        switch wire.status {
        case "pending": return .pending(expiresAtUnix: wire.expiresAtUnix ?? pending.expiresAtUnix)
        case "denied": return .denied; case "expired": return .expired; case "consumed": return .consumed
        case "approved":
            guard let deviceId = wire.deviceId, let token = wire.deviceSessionToken, let account = wire.account else { throw .protocolError("incomplete approved reply") }
            let normalized = normalizeAccount(account)
            try storage.save(SealedRegentsAccountSession(version: 1, deviceId: deviceId, deviceSessionToken: token,
                                                         sessionExpiresAtUnix: wire.sessionExpiresAtUnix ?? (nowUnix() + 30 * 86_400),
                                                         deviceSigningPubKeyB64Url: pending.deviceSigningPubKeyB64Url, deviceBoxPubKeyB64Url: pending.deviceBoxPubKeyB64Url, account: normalized))
            return .approved(deviceId: deviceId, account: normalized)
        default: throw .protocolError("unknown poll status \(wire.status)")
        }
    }

    public func refreshSummary(profile: SecurityProfile) async throws(RegentsAccountError) -> RegentsAccountSummary {
        try Self.assertAllowed(in: profile)
        guard var session = try storage.load() else { throw .challengeRejected("No Regents account is connected.") }
        let resp = try await sendRequest(path: "api/v1/cloak/account/summary", method: "GET", bearer: session.deviceSessionToken)
        if resp.statusCode == 401 || resp.statusCode == 403 { try? storage.clear(); throw .challengeRejected("Regents session was revoked; local session cleared.") }
        guard (200..<300).contains(resp.statusCode) else { throw .network("Account summary returned HTTP \(resp.statusCode).") }
        let normalized = normalizeAccount(try decodeJSON(resp.body, error: "malformed account summary"))
        session.account = normalized; try storage.save(session); return normalized
    }
    public func reportPresence(profile: SecurityProfile, activeAtKeyboard: Bool, idleSeconds: Int? = nil, tailscaleOrigin: String? = nil, fingerprint: String? = nil) async throws(RegentsAccountError) {
        try Self.assertAllowed(in: profile)
        let validTS = try Self.validateOptionalTailscaleOrigin(tailscaleOrigin)
        let cleanFP = fingerprint.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.flatMap { $0.isEmpty ? nil : $0 }
        guard let session = try storage.load() else { throw .challengeRejected("No Regents account is connected.") }
        struct PresenceBody: Encodable { let activeAtKeyboard: Bool; let idleSeconds: Int?; let tailscaleOrigin, fingerprint: String? }
        let body = try encodeJSON(PresenceBody(activeAtKeyboard: activeAtKeyboard, idleSeconds: idleSeconds.map { max(0, $0) }, tailscaleOrigin: validTS, fingerprint: cleanFP), error: "could not encode presence")
        let resp = try await sendRequest(path: "api/v1/cloak/presence", method: "POST", bearer: session.deviceSessionToken, bodyData: body)
        if resp.statusCode == 401 || resp.statusCode == 403 { try? storage.clear(); throw .challengeRejected("Regents session was revoked; local session cleared.") }
        guard (200..<300).contains(resp.statusCode) else { throw .network("Presence update returned HTTP \(resp.statusCode).") }
    }
    public func fetchDirectory(profile: SecurityProfile) async throws(RegentsAccountError) -> RegentsDirectoryResponse {
        try Self.assertAllowed(in: profile)
        guard let session = try storage.load() else { throw .challengeRejected("No Regents account is connected.") }
        let resp = try await sendRequest(path: "api/v1/cloak/directory", method: "GET", bearer: session.deviceSessionToken)
        if resp.statusCode == 401 || resp.statusCode == 403 { try? storage.clear(); throw .challengeRejected("Regents session was revoked; local session cleared.") }
        guard (200..<300).contains(resp.statusCode) else { throw .network("Directory returned HTTP \(resp.statusCode).") }
        return try decodeJSON(resp.body, error: "malformed directory response")
    }
    public func fetchInbox(profile: SecurityProfile) async throws(RegentsAccountError) -> RegentsInboxResponse {
        try Self.assertAllowed(in: profile)
        guard let session = try storage.load() else { throw .challengeRejected("No Regents account is connected.") }
        let resp = try await sendRequest(path: "api/v1/cloak/inbox", method: "GET", bearer: session.deviceSessionToken)
        if resp.statusCode == 401 || resp.statusCode == 403 { try? storage.clear(); throw .challengeRejected("Regents session was revoked; local session cleared.") }
        guard (200..<300).contains(resp.statusCode) else { throw .network("Inbox returned HTTP \(resp.statusCode).") }
        return try decodeJSON(resp.body, error: "malformed inbox response")
    }
    public func postInboxApproval(profile: SecurityProfile, request: RegentsInboxApprovalRequest) async throws(RegentsAccountError) -> RegentsInboxCreateResponse {
        try Self.assertAllowed(in: profile)
        guard let session = try storage.load() else { throw .challengeRejected("No Regents account is connected.") }
        let body = try encodeJSON(request, error: "could not encode inbox approval")
        let resp = try await sendRequest(path: "api/v1/cloak/inbox", method: "POST", bearer: session.deviceSessionToken, bodyData: body)
        if resp.statusCode == 401 || resp.statusCode == 403 { try? storage.clear(); throw .challengeRejected("Regents session was revoked; local session cleared.") }
        guard (200..<300).contains(resp.statusCode) else { throw .network("Inbox approval returned HTTP \(resp.statusCode).") }
        return try decodeJSON(resp.body, error: "malformed inbox create response")
    }
    @discardableResult
    public func disconnect(profile: SecurityProfile) async throws(RegentsAccountError) -> Bool {
        let previous = try? storage.load(); try storage.clear()
        guard profile.allowsCloudIntegrations, let previous else { return false }
        let endpoint = apiBase.appending(path: "api/v1/cloak/device-link/revoke")
        guard (try? Self.validateURL(endpoint, allowLoopbackHTTP: allowLoopbackHTTPForTests)) != nil else { return false }
        var req = URLRequest(url: endpoint); req.httpMethod = "POST"; req.setValue("Bearer \(previous.deviceSessionToken)", forHTTPHeaderField: "Authorization")
        return (try? await transport.send(req)).map { (200..<300).contains($0.statusCode) } ?? false
    }

    private func sendRequest(path: String, method: String, bearer: String? = nil, bodyData: Data? = nil) async throws(RegentsAccountError) -> RegentsHTTPResponse {
        let endpoint = apiBase.appending(path: path); try Self.validateURL(endpoint, allowLoopbackHTTP: allowLoopbackHTTPForTests)
        var req = URLRequest(url: endpoint); req.httpMethod = method
        if let bearer { req.setValue("Bearer \(bearer)", forHTTPHeaderField: "Authorization") }
        if let bodyData { req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = bodyData }
        let resp = try await transport.send(req); if (300..<400).contains(resp.statusCode) { throw .httpsRequired }; return resp
    }

    private func encodeJSON<T: Encodable>(_ value: T, error message: String) throws(RegentsAccountError) -> Data { do { return try JSONEncoder().encode(value) } catch { throw .protocolError(message) } }
    private func decodeJSON<T: Decodable>(_ data: Data, error message: String) throws(RegentsAccountError) -> T { do { return try JSONDecoder().decode(T.self, from: data) } catch { throw .protocolError(message) } }
    private func normalizeAccount(_ raw: RegentsAccountSummary) -> RegentsAccountSummary {
        RegentsAccountSummary(privyUserId: raw.privyUserId, handle: raw.handle, displayName: raw.displayName, linkedWallets: raw.linkedWallets, linkedDevices: raw.linkedDevices)
    }
}
