import CloakControl
import CryptoKit
import Foundation
import Security

// MARK: - Optional Regents Account via Privy (QR Code + Browser PKCE Device Link)
//
// Wire-identical Swift 6 counterpart to `core/crates/cloak-core/src/regents_account.rs`
// and `docs/regents-account-privy-spec.md`.
//
// Hard invariants:
// 1. Strictly optional and permitted ONLY when `SecurityProfile.allowsCloudIntegrations`
//    (`.privateCloud` / "All modes"). Zero network traffic in `.localOnly` or `.anonCloud`.
// 2. Zero Privy secrets in desktop binaries. Only a revocable, device-bound session token
//    is stored in `KeychainStore` (`ThisDeviceOnly`, never iCloud).
// 3. Linked Privy wallets are strictly read-only informational display in v1 and never
//    access Shielded Wallet, `zkAPI`, or `.cloaklibrary` keys.
// 4. `disconnect` wipes local session storage unconditionally even when offline.

public enum RegentsAccountConstants {
    public static let defaultAPIBase = URL(string: "https://regents.sh")!
    public static let signDomain = "cloak-regents-link-v1"
    public static let defaultV1Scopes = ["identity:read", "devices:pair", "wallets:read"]
    public static let defaultTTLSeconds: Int64 = 300
}

public enum RegentsAccountError: Error, LocalizedError, Equatable, Sendable {
    case profileBlocked(String)
    case invalidEndpoint(String)
    case httpsRequired
    case challengeExpired
    case challengeRejected(String)
    case network(String)
    case protocolError(String)
    case storage(String)

    public var errorDescription: String? {
        switch self {
        case .profileBlocked(let msg): msg
        case .invalidEndpoint(let msg): "Invalid Regents account endpoint: \(msg)"
        case .httpsRequired: "HTTPS is required for Regents account links (no HTTP or redirects)."
        case .challengeExpired: "This QR code expired. Generate a fresh code to continue."
        case .challengeRejected(let msg): msg
        case .network(let msg): msg
        case .protocolError(let msg): "Unexpected Regents server response: \(msg)"
        case .storage(let msg): "Could not access local Keychain storage: \(msg)"
        }
    }
}

public struct LinkedPrivyWallet: Codable, Equatable, Hashable, Identifiable, Sendable {
    public var id: String { "\(chainType):\(address.lowercased())" }
    public let chainType: String
    public let address: String
    public let walletClientType: String
    public let readOnly: Bool

    public init(chainType: String, address: String, walletClientType: String, readOnly: Bool = true) {
        self.chainType = chainType
        self.address = address
        self.walletClientType = walletClientType
        self.readOnly = true
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        chainType = try c.decode(String.self, forKey: .chainType)
        address = try c.decode(String.self, forKey: .address)
        walletClientType = try c.decode(String.self, forKey: .walletClientType)
        // Hard v1 custody invariant: always force readOnly = true on decode.
        _ = try c.decodeIfPresent(Bool.self, forKey: .readOnly)
        readOnly = true
    }
}

public struct LinkedRegentsDevice: Codable, Equatable, Hashable, Identifiable, Sendable {
    public var id: String { deviceId }
    public let deviceId: String
    public let platform: String
    public let label: String
    public let boxPubKeyB64Url: String
    public let lastSeenAtUnix: Int64

    public init(
        deviceId: String,
        platform: String,
        label: String,
        boxPubKeyB64Url: String,
        lastSeenAtUnix: Int64
    ) {
        self.deviceId = deviceId
        self.platform = platform
        self.label = label
        self.boxPubKeyB64Url = boxPubKeyB64Url
        self.lastSeenAtUnix = lastSeenAtUnix
    }
}

public struct RegentsAccountSummary: Codable, Equatable, Sendable {
    public let privyUserId: String
    public let handle: String?
    public let displayName: String?
    public let linkedWallets: [LinkedPrivyWallet]
    public let linkedDevices: [LinkedRegentsDevice]

    public init(
        privyUserId: String,
        handle: String? = nil,
        displayName: String? = nil,
        linkedWallets: [LinkedPrivyWallet] = [],
        linkedDevices: [LinkedRegentsDevice] = []
    ) {
        self.privyUserId = privyUserId
        self.handle = handle
        self.displayName = displayName
        self.linkedWallets = linkedWallets.map {
            LinkedPrivyWallet(
                chainType: $0.chainType,
                address: $0.address,
                walletClientType: $0.walletClientType,
                readOnly: true
            )
        }
        self.linkedDevices = linkedDevices
    }

    public var primaryLabel: String {
        if let handle, !handle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return handle
        }
        if let displayName, !displayName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return displayName
        }
        return privyUserId
    }
}

/// Ephemeral in-memory QR / browser PKCE challenge (never persisted to disk).
public struct PendingRegentsDeviceLink: Sendable {
    public let linkId: String
    public let shortCode: String
    public let qrUrl: URL
    public let pollIntervalSeconds: Int
    public let expiresAtUnix: Int64
    public let requestedScopes: [String]
    public let deviceSigningPubKeyB64Url: String
    public let deviceBoxPubKeyB64Url: String

    let pkceVerifier: String
    let signingPrivateKeyRaw: Data

    public init(
        linkId: String,
        shortCode: String,
        qrUrl: URL,
        pollIntervalSeconds: Int,
        expiresAtUnix: Int64,
        requestedScopes: [String],
        deviceSigningPubKeyB64Url: String,
        deviceBoxPubKeyB64Url: String,
        pkceVerifier: String,
        signingPrivateKeyRaw: Data
    ) {
        self.linkId = linkId
        self.shortCode = shortCode
        self.qrUrl = qrUrl
        self.pollIntervalSeconds = pollIntervalSeconds
        self.expiresAtUnix = expiresAtUnix
        self.requestedScopes = requestedScopes
        self.deviceSigningPubKeyB64Url = deviceSigningPubKeyB64Url
        self.deviceBoxPubKeyB64Url = deviceBoxPubKeyB64Url
        self.pkceVerifier = pkceVerifier
        self.signingPrivateKeyRaw = signingPrivateKeyRaw
    }
}

public enum RegentsDeviceLinkPollStatus: Equatable, Sendable {
    case pending(expiresAtUnix: Int64)
    case approved(deviceId: String, account: RegentsAccountSummary)
    case denied
    case expired
    case consumed
}

public struct RegentsAccountStatus: Equatable, Sendable {
    public let connected: Bool
    public let suspendedByProfile: Bool
    public let allowedInCurrentProfile: Bool
    public let profileNotice: String?
    public let deviceId: String?
    public let account: RegentsAccountSummary?
    public let sessionExpiresAtUnix: Int64?

    public init(
        connected: Bool,
        suspendedByProfile: Bool,
        allowedInCurrentProfile: Bool,
        profileNotice: String?,
        deviceId: String?,
        account: RegentsAccountSummary?,
        sessionExpiresAtUnix: Int64?
    ) {
        self.connected = connected
        self.suspendedByProfile = suspendedByProfile
        self.allowedInCurrentProfile = allowedInCurrentProfile
        self.profileNotice = profileNotice
        self.deviceId = deviceId
        self.account = account
        self.sessionExpiresAtUnix = sessionExpiresAtUnix
    }
}

public struct SealedRegentsAccountSession: Codable, Equatable, Sendable {
    public let version: Int
    public let deviceId: String
    public let deviceSessionToken: String
    public let sessionExpiresAtUnix: Int64
    public let deviceSigningPubKeyB64Url: String
    public let deviceBoxPubKeyB64Url: String
    public var account: RegentsAccountSummary
}

// MARK: - Storage & Transport Seams (Testable Without Live Network or Keychain Prompts)

public protocol RegentsAccountSessionStorage: Sendable {
    func load() throws(RegentsAccountError) -> SealedRegentsAccountSession?
    func save(_ session: SealedRegentsAccountSession) throws(RegentsAccountError)
    func clear() throws(RegentsAccountError)
}

public struct KeychainRegentsAccountStorage: RegentsAccountSessionStorage {
    private let service: String
    private let accountName: String
    private let label: String

    public init(
        service: String = KeychainStore.service("sh.regents.cloak.regents-account"),
        accountName: String = "regents-account-session-v1",
        label: String = "Regents Cloak Account Session"
    ) {
        self.service = service
        self.accountName = accountName
        self.label = label
    }

    private var item: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: accountName,
        ]
    }

    public func load() throws(RegentsAccountError) -> SealedRegentsAccountSession? {
        let result = KeychainStore.readData(matching: item, migrationLabel: label)
        if result.status == errSecItemNotFound { return nil }
        guard result.status == errSecSuccess, let data = result.data else {
            throw .storage("status \(result.status)")
        }
        do {
            return try JSONDecoder().decode(SealedRegentsAccountSession.self, from: data)
        } catch {
            throw .protocolError("saved session unreadable")
        }
    }

    public func save(_ session: SealedRegentsAccountSession) throws(RegentsAccountError) {
        let data: Data
        do {
            data = try JSONEncoder().encode(session)
        } catch {
            throw .storage("encode failed")
        }
        let status = KeychainStore.upsert(base: item, label: label, data: data)
        guard status == errSecSuccess else {
            throw .storage("save status \(status)")
        }
    }

    public func clear() throws(RegentsAccountError) {
        let status = KeychainStore.delete(matching: item)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw .storage("delete status \(status)")
        }
    }
}

public struct RegentsHTTPResponse: Sendable {
    public let statusCode: Int
    public let body: Data

    public init(statusCode: Int, body: Data) {
        self.statusCode = statusCode
        self.body = body
    }
}

public protocol RegentsAccountTransport: Sendable {
    func send(_ request: URLRequest) async throws(RegentsAccountError) -> RegentsHTTPResponse
}

public final class NoRedirectRegentsTransport: NSObject, RegentsAccountTransport, URLSessionTaskDelegate, @unchecked Sendable {
    private lazy var session: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.timeoutIntervalForRequest = 15
        cfg.timeoutIntervalForResource = 20
        cfg.httpShouldSetCookies = false
        cfg.httpCookieAcceptPolicy = .never
        cfg.urlCache = nil
        return URLSession(configuration: cfg, delegate: self, delegateQueue: nil)
    }()

    public override init() {
        super.init()
    }

    public func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        // Fail closed on all HTTP redirects to prevent host or scheme escape.
        completionHandler(nil)
    }

    public func send(_ request: URLRequest) async throws(RegentsAccountError) -> RegentsHTTPResponse {
        do {
            let (data, response) = try await session.data(for: request)
            guard let http = response as? HTTPURLResponse else {
                throw RegentsAccountError.protocolError("non-HTTP response")
            }
            return RegentsHTTPResponse(statusCode: http.statusCode, body: data)
        } catch let err as RegentsAccountError {
            throw err
        } catch {
            throw .network(error.localizedDescription)
        }
    }
}

// MARK: - Crypto & URL Validation Helpers (Byte-for-Byte Rust Parity)

public enum RegentsAccountCrypto {
    public static func base64URLNoPad(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    public static func decodeBase64URLNoPad(_ value: String) -> Data? {
        var b64 = value
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let rem = b64.count % 4
        if rem != 0 {
            b64 += String(repeating: "=", count: 4 - rem)
        }
        return Data(base64Encoded: b64)
    }

    public static func generatePKCEPair() -> (verifier: String, challengeS256: String) {
        var bytes = [UInt8](repeating: 0, count: 32)
        _ = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        let verifier = base64URLNoPad(Data(bytes))
        return (verifier, pkceS256Challenge(for: verifier))
    }

    public static func pkceS256Challenge(for verifier: String) -> String {
        let digest = SHA256.hash(data: Data(verifier.utf8))
        return base64URLNoPad(Data(digest))
    }

    public static func canonicalPollMessage(linkId: String, pkceVerifier: String) -> String {
        "\(RegentsAccountConstants.signDomain):\(linkId):\(pkceVerifier)"
    }

    public static func verifyPollSignature(
        publicKeyB64Url: String,
        linkId: String,
        pkceVerifier: String,
        signatureB64Url: String
    ) -> Bool {
        guard let pubData = decodeBase64URLNoPad(publicKeyB64Url),
              let sigData = decodeBase64URLNoPad(signatureB64Url),
              let pubKey = try? Curve25519.Signing.PublicKey(rawRepresentation: pubData)
        else {
            return false
        }
        let message = Data(canonicalPollMessage(linkId: linkId, pkceVerifier: pkceVerifier).utf8)
        return pubKey.isValidSignature(sigData, for: message)
    }
}

// MARK: - Client

public struct RegentsAccountClient: Sendable {
    public let apiBase: URL
    public let allowLoopbackHTTPForTests: Bool
    public let storage: any RegentsAccountSessionStorage
    public let transport: any RegentsAccountTransport
    public let nowUnix: @Sendable () -> Int64

    public init(
        apiBase: URL = RegentsAccountConstants.defaultAPIBase,
        allowLoopbackHTTPForTests: Bool = false,
        storage: any RegentsAccountSessionStorage = KeychainRegentsAccountStorage(),
        transport: any RegentsAccountTransport = NoRedirectRegentsTransport(),
        nowUnix: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970) }
    ) throws(RegentsAccountError) {
        try Self.validateURL(apiBase, allowLoopbackHTTP: allowLoopbackHTTPForTests)
        self.apiBase = apiBase
        self.allowLoopbackHTTPForTests = allowLoopbackHTTPForTests
        self.storage = storage
        self.transport = transport
        self.nowUnix = nowUnix
    }

    public static func assertAllowed(in profile: SecurityProfile) throws(RegentsAccountError) {
        guard profile.allowsCloudIntegrations else {
            throw .profileBlocked(profile.refusalMessage(for: "Regents Account (Privy)"))
        }
    }

    public static func validateURL(_ url: URL, allowLoopbackHTTP: Bool) throws(RegentsAccountError) {
        guard let comps = URLComponents(url: url, resolvingAgainstBaseURL: true),
              let scheme = comps.scheme?.lowercased(),
              let host = comps.host?.lowercased(),
              !host.isEmpty
        else {
            throw .invalidEndpoint(url.absoluteString)
        }
        if comps.user != nil || comps.password != nil {
            throw .invalidEndpoint("embedded URL credentials are not allowed")
        }
        if scheme == "https" { return }
        if scheme == "http", allowLoopbackHTTP, (host == "127.0.0.1" || host == "localhost") { return }
        throw .httpsRequired
    }

    public func status(in profile: SecurityProfile) throws(RegentsAccountError) -> RegentsAccountStatus {
        let allowed = profile.allowsCloudIntegrations
        let refusal = allowed ? nil : profile.refusalMessage(for: "Regents Account (Privy)")
        guard let session = try storage.load() else {
            return RegentsAccountStatus(
                connected: false,
                suspendedByProfile: false,
                allowedInCurrentProfile: allowed,
                profileNotice: refusal,
                deviceId: nil,
                account: nil,
                sessionExpiresAtUnix: nil
            )
        }
        return RegentsAccountStatus(
            connected: true,
            suspendedByProfile: !allowed,
            allowedInCurrentProfile: allowed,
            profileNotice: allowed
                ? nil
                : "Regents Account paused under \(profile.title) (zero background requests).",
            deviceId: session.deviceId,
            account: session.account,
            sessionExpiresAtUnix: session.sessionExpiresAtUnix
        )
    }

    public func startDeviceLink(
        profile: SecurityProfile,
        deviceLabel: String,
        platform: String = "macos",
        cloakVersion: String
    ) async throws(RegentsAccountError) -> PendingRegentsDeviceLink {
        try Self.assertAllowed(in: profile)

        let signingKey = Curve25519.Signing.PrivateKey()
        let boxKey = Curve25519.KeyAgreement.PrivateKey()
        let signingPubB64 = RegentsAccountCrypto.base64URLNoPad(signingKey.publicKey.rawRepresentation)
        let boxPubB64 = RegentsAccountCrypto.base64URLNoPad(boxKey.publicKey.rawRepresentation)
        let (verifier, challenge) = RegentsAccountCrypto.generatePKCEPair()

        struct StartBody: Encodable {
            let deviceLabel: String
            let platform: String
            let cloakVersion: String
            let deviceSigningPubKeyB64Url: String
            let deviceBoxPubKeyB64Url: String
            let pkceChallengeS256: String
            let requestedScopes: [String]
        }
        struct StartReply: Decodable {
            let linkId: String
            let shortCode: String
            let qrUrl: String
            let pollIntervalSeconds: Int?
            let expiresAtUnix: Int64
        }

        let endpoint = apiBase.appending(path: "api/v1/cloak/device-link/start")
        try Self.validateURL(endpoint, allowLoopbackHTTP: allowLoopbackHTTPForTests)
        var req = URLRequest(url: endpoint)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        do {
            req.httpBody = try JSONEncoder().encode(
                StartBody(
                    deviceLabel: deviceLabel.trimmingCharacters(in: .whitespacesAndNewlines),
                    platform: platform,
                    cloakVersion: cloakVersion,
                    deviceSigningPubKeyB64Url: signingPubB64,
                    deviceBoxPubKeyB64Url: boxPubB64,
                    pkceChallengeS256: challenge,
                    requestedScopes: RegentsAccountConstants.defaultV1Scopes
                )
            )
        } catch {
            throw .protocolError("could not encode start request")
        }

        let resp = try await transport.send(req)
        if (300..<400).contains(resp.statusCode) { throw .httpsRequired }
        guard (200..<300).contains(resp.statusCode) else {
            throw .network("Regents link service returned HTTP \(resp.statusCode).")
        }

        let wire: StartReply
        do {
            wire = try JSONDecoder().decode(StartReply.self, from: resp.body)
        } catch {
            throw .protocolError("malformed start reply")
        }
        guard let qrURL = URL(string: wire.qrUrl) else {
            throw .protocolError("invalid qrUrl")
        }
        try Self.validateURL(qrURL, allowLoopbackHTTP: allowLoopbackHTTPForTests)

        return PendingRegentsDeviceLink(
            linkId: wire.linkId,
            shortCode: wire.shortCode,
            qrUrl: qrURL,
            pollIntervalSeconds: max(1, min(30, wire.pollIntervalSeconds ?? 2)),
            expiresAtUnix: wire.expiresAtUnix,
            requestedScopes: RegentsAccountConstants.defaultV1Scopes,
            deviceSigningPubKeyB64Url: signingPubB64,
            deviceBoxPubKeyB64Url: boxPubB64,
            pkceVerifier: verifier,
            signingPrivateKeyRaw: signingKey.rawRepresentation
        )
    }

    public func pollDeviceLink(
        profile: SecurityProfile,
        pending: PendingRegentsDeviceLink
    ) async throws(RegentsAccountError) -> RegentsDeviceLinkPollStatus {
        try Self.assertAllowed(in: profile)
        if nowUnix() >= pending.expiresAtUnix {
            throw .challengeExpired
        }

        let sigB64: String
        do {
            let key = try Curve25519.Signing.PrivateKey(rawRepresentation: pending.signingPrivateKeyRaw)
            let msg = Data(
                RegentsAccountCrypto.canonicalPollMessage(
                    linkId: pending.linkId,
                    pkceVerifier: pending.pkceVerifier
                ).utf8
            )
            let sig = try key.signature(for: msg)
            sigB64 = RegentsAccountCrypto.base64URLNoPad(sig)
        } catch {
            throw .protocolError("could not sign poll request")
        }

        struct PollBody: Encodable {
            let linkId: String
            let pkceVerifier: String
            let deviceSignatureB64Url: String
        }
        struct PollReply: Decodable {
            let status: String
            let expiresAtUnix: Int64?
            let deviceId: String?
            let deviceSessionToken: String?
            let sessionExpiresAtUnix: Int64?
            let account: RegentsAccountSummary?
        }

        let endpoint = apiBase.appending(path: "api/v1/cloak/device-link/poll")
        try Self.validateURL(endpoint, allowLoopbackHTTP: allowLoopbackHTTPForTests)
        var req = URLRequest(url: endpoint)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        do {
            req.httpBody = try JSONEncoder().encode(
                PollBody(
                    linkId: pending.linkId,
                    pkceVerifier: pending.pkceVerifier,
                    deviceSignatureB64Url: sigB64
                )
            )
        } catch {
            throw .protocolError("could not encode poll request")
        }

        let resp = try await transport.send(req)
        if (300..<400).contains(resp.statusCode) { throw .httpsRequired }
        if resp.statusCode == 410 { return .expired }

        let wire: PollReply
        do {
            wire = try JSONDecoder().decode(PollReply.self, from: resp.body)
        } catch {
            throw .protocolError("malformed poll reply")
        }

        switch wire.status {
        case "pending":
            return .pending(expiresAtUnix: wire.expiresAtUnix ?? pending.expiresAtUnix)
        case "denied":
            return .denied
        case "expired":
            return .expired
        case "consumed":
            return .consumed
        case "approved":
            guard let deviceId = wire.deviceId,
                  let token = wire.deviceSessionToken,
                  let account = wire.account
            else {
                throw .protocolError("incomplete approved reply")
            }
            let normalized = RegentsAccountSummary(
                privyUserId: account.privyUserId,
                handle: account.handle,
                displayName: account.displayName,
                linkedWallets: account.linkedWallets,
                linkedDevices: account.linkedDevices
            )
            let sealed = SealedRegentsAccountSession(
                version: 1,
                deviceId: deviceId,
                deviceSessionToken: token,
                sessionExpiresAtUnix: wire.sessionExpiresAtUnix ?? (nowUnix() + 30 * 86_400),
                deviceSigningPubKeyB64Url: pending.deviceSigningPubKeyB64Url,
                deviceBoxPubKeyB64Url: pending.deviceBoxPubKeyB64Url,
                account: normalized
            )
            try storage.save(sealed)
            return .approved(deviceId: deviceId, account: normalized)
        default:
            throw .protocolError("unknown poll status \(wire.status)")
        }
    }

    public func refreshSummary(profile: SecurityProfile) async throws(RegentsAccountError) -> RegentsAccountSummary {
        try Self.assertAllowed(in: profile)
        guard var session = try storage.load() else {
            throw .challengeRejected("No Regents account is connected.")
        }
        let endpoint = apiBase.appending(path: "api/v1/cloak/account/summary")
        try Self.validateURL(endpoint, allowLoopbackHTTP: allowLoopbackHTTPForTests)
        var req = URLRequest(url: endpoint)
        req.httpMethod = "GET"
        req.setValue("Bearer \(session.deviceSessionToken)", forHTTPHeaderField: "Authorization")

        let resp = try await transport.send(req)
        if (300..<400).contains(resp.statusCode) { throw .httpsRequired }
        if resp.statusCode == 401 || resp.statusCode == 403 {
            try? storage.clear()
            throw .challengeRejected("Regents session was revoked; local session cleared.")
        }
        guard (200..<300).contains(resp.statusCode) else {
            throw .network("Account summary returned HTTP \(resp.statusCode).")
        }
        let raw: RegentsAccountSummary
        do {
            raw = try JSONDecoder().decode(RegentsAccountSummary.self, from: resp.body)
        } catch {
            throw .protocolError("malformed account summary")
        }
        let normalized = RegentsAccountSummary(
            privyUserId: raw.privyUserId,
            handle: raw.handle,
            displayName: raw.displayName,
            linkedWallets: raw.linkedWallets,
            linkedDevices: raw.linkedDevices
        )
        session.account = normalized
        try storage.save(session)
        return normalized
    }

    @discardableResult
    public func disconnect(profile: SecurityProfile) async throws(RegentsAccountError) -> Bool {
        let previous = try? storage.load()
        try storage.clear()
        guard profile.allowsCloudIntegrations, let previous else {
            return false
        }
        let endpoint = apiBase.appending(path: "api/v1/cloak/device-link/revoke")
        guard (try? Self.validateURL(endpoint, allowLoopbackHTTP: allowLoopbackHTTPForTests)) != nil else {
            return false
        }
        var req = URLRequest(url: endpoint)
        req.httpMethod = "POST"
        req.setValue("Bearer \(previous.deviceSessionToken)", forHTTPHeaderField: "Authorization")
        if let resp = try? await transport.send(req) {
            return (200..<300).contains(resp.statusCode)
        }
        return false
    }
}
