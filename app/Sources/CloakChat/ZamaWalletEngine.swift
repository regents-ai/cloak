import CloakControl
import CryptoKit
import Foundation
import Security

public enum ZamaNetwork: String, CaseIterable, Identifiable, Codable, Sendable {
    case sepolia
    case ethereumMainnet
    case polygonMainnet

    public var id: Self { self }

    public static var isMainnetAudited: Bool {
        #if CLOAK_ZAMA_MAINNET_AUDITED
        true
        #else
        false
        #endif
    }

    public static var availableNetworks: [ZamaNetwork] {
        isMainnetAudited ? [.sepolia, .ethereumMainnet] : [.sepolia]
    }

    public var title: String {
        switch self {
        case .sepolia: "Sepolia Testnet"
        case .ethereumMainnet: "Ethereum Mainnet"
        case .polygonMainnet: "Polygon Mainnet"
        }
    }

    public var isMainnet: Bool { self != .sepolia }
    public var requiresRelayerApiKey: Bool { isMainnet }
    public var chainId: UInt64 {
        switch self {
        case .sepolia: 11_155_111
        case .ethereumMainnet: 1
        case .polygonMainnet: 137
        }
    }

    public var wrapperRegistryAddress: String? {
        switch self {
        case .sepolia: "0x2f0750Bbb0A246059d80e94c454586a7F27a128e"
        case .ethereumMainnet: "0xeb5015fF021DB115aCe010f23F55C2591059bBA0"
        case .polygonMainnet: nil
        }
    }

    public var defaultChainRpcURL: String {
        switch self {
        case .sepolia: "https://ethereum-sepolia-rpc.publicnode.com"
        case .ethereumMainnet: "https://ethereum-rpc.publicnode.com"
        case .polygonMainnet: "https://polygon-bor-rpc.publicnode.com"
        }
    }

    public var defaultFheRpcURL: String { defaultChainRpcURL }

    public var defaultRelayerURL: String {
        self == .sepolia ? "https://relayer.testnet.zama.org" : "https://relayer.mainnet.zama.org"
    }

    public var defaultPinnedEndpoints: [String: String] {
        [
            "zama_chain_rpc": defaultChainRpcURL,
            "zama_fhe_rpc": defaultFheRpcURL,
            "zama_relayer": defaultRelayerURL,
        ]
    }
}

public enum ZamaTransportDecision: Equatable, Sendable {
    case allowedTor
    case allowedDirect
    case blockedOffline
    case blockedLocalOnly
    case blockedAnonLinkable
    case blockedMainnetNotAudited
    case blockedMainnetRelayerKeyRequired
    case blockedTorUnavailable

    public var isAllowed: Bool { self == .allowedTor || self == .allowedDirect }

    public var reasonMessage: String? {
        switch self {
        case .allowedTor, .allowedDirect:
            nil
        case .blockedOffline:
            "Strict Offline Session blocks all Zama network traffic."
        case .blockedLocalOnly:
            "Local only blocks Zama network access. Switch Connections to All modes."
        case .blockedAnonLinkable:
            "Live Zama operations stay off under Anon only because wallet addresses and transaction activity remain visible onchain. Switch Connections to All modes to use Zama."
        case .blockedMainnetNotAudited:
            "Zama Mainnet is compile-locked off in this Sepolia preview build."
        case .blockedMainnetRelayerKeyRequired:
            "Mainnet Zama relayer access requires your own relayer API key stored in macOS Keychain."
        case .blockedTorUnavailable:
            "Tor routing is selected for Zama, but no Tor circuit is running yet."
        }
    }
}

public enum ZamaFeeBudget {
    /// Computes `2 * baseFee + priorityFee` failing closed (`nil`) on any `UInt64` overflow.
    public static func computeMaxFeePerGas(baseFee: UInt64, priorityFee: UInt64) -> UInt64? {
        let (doubled, mulOverflow) = baseFee.multipliedReportingOverflow(by: 2)
        guard !mulOverflow else { return nil }
        let (summed, addOverflow) = doubled.addingReportingOverflow(priorityFee)
        guard !addOverflow else { return nil }
        return summed
    }

    /// Computes cumulative maximum gas fee across multi-tx flows (`approve + wrap`) and fails
    /// closed (`nil`) on overflow or if cumulative spend exceeds the approved `maxFeeWei` cap.
    public static func checkCumulativeMaxFee(
        priorCumulativeWei: UInt128,
        gasLimit: UInt64,
        maxFeePerGas: UInt64,
        approvedCapWei: UInt128
    ) -> UInt128? {
        let (stepMax, mulOverflow) = UInt128(gasLimit).multipliedReportingOverflow(by: UInt128(maxFeePerGas))
        guard !mulOverflow else { return nil }
        let (nextTotal, addOverflow) = priorCumulativeWei.addingReportingOverflow(stepMax)
        guard !addOverflow, nextTotal <= approvedCapWei else { return nil }
        return nextTotal
    }

    /// Computes the deterministic host-side SHA-256 digest over the ordered prepared transactions,
    /// matching Rust `compute_zama_prepared_tx_bundle_digest` (`[{"chainId":...,"data":...,"to":...,"value":...}]`).
    public static func computePreparedTxBundleDigest(
        _ txs: [(chainId: UInt64, to: String, data: String, value: String)]
    ) -> String? {
        guard !txs.isEmpty else { return nil }
        let items: [[String: Any]] = txs.map { tx in
            let cleanVal = tx.value.trimmingCharacters(in: .whitespacesAndNewlines)
            return [
                "chainId": tx.chainId,
                "data": tx.data.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                "to": tx.to.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                "value": cleanVal.isEmpty ? "0" : cleanVal,
            ]
        }
        guard let json = try? JSONSerialization.data(
            withJSONObject: items,
            options: [.sortedKeys, .withoutEscapingSlashes]
        ) else { return nil }
        return "sha256:" + SHA256.hash(data: json).map { String(format: "%02x", $0) }.joined()
    }
}

public enum ZamaBrokerPolicy {
    public static let allowedRoles: Set<String> = ["zama_chain_rpc", "zama_fhe_rpc", "zama_relayer"]
    public static let allowedMethods: Set<String> = ["GET", "POST"]
    public static let telemetryHeaderPrefix = "x-zama-sdk-"
    public static let blockedWorkerHeaders: Set<String> = [
        "host",
        "cookie",
        "proxy-authorization",
        "proxy-connection",
        "x-api-key",
        "authorization",
    ]

    public static func decide(
        profile: SecurityProfile,
        offlineSessionEnforced: Bool,
        preferTor: Bool,
        torAvailable: Bool,
        network: ZamaNetwork,
        hasRelayerApiKey: Bool
    ) -> ZamaTransportDecision {
        if offlineSessionEnforced { return .blockedOffline }
        switch profile {
        case .localOnly:
            return .blockedLocalOnly
        case .anonCloud:
            return .blockedAnonLinkable
        case .privateCloud:
            if network.isMainnet && !ZamaNetwork.isMainnetAudited {
                return .blockedMainnetNotAudited
            }
            if network.requiresRelayerApiKey && !hasRelayerApiKey {
                return .blockedMainnetRelayerKeyRequired
            }
            if preferTor {
                return torAvailable ? .allowedTor : .blockedTorUnavailable
            }
            return .allowedDirect
        }
    }

    /// Validates a worker broker URL AND pins `(scheme, host, port)` to `pinnedEndpoints[role]`,
    /// closing arbitrary-HTTPS SSRF and exfiltration from a compromised worker.
    public static func allowsBrokerURL(
        _ rawURL: String,
        role: String,
        pinnedEndpoints: [String: String],
        decision: ZamaTransportDecision,
        allowLoopbackHTTP: Bool = false
    ) -> URL? {
        guard decision.isAllowed,
              allowedRoles.contains(role),
              let pinnedRaw = pinnedEndpoints[role],
              let reqURL = BrokerURLValidator.validateURL(rawURL, allowLoopbackHTTP: allowLoopbackHTTP),
              let pinURL = BrokerURLValidator.validateURL(pinnedRaw, allowLoopbackHTTP: allowLoopbackHTTP),
              sameOrigin(reqURL, pinURL) else {
            return nil
        }
        return reqURL
    }

    private static func sameOrigin(_ lhs: URL, _ rhs: URL) -> Bool {
        let ls = lhs.scheme?.lowercased()
        let rs = rhs.scheme?.lowercased()
        let lh = lhs.host?.lowercased()
        let rh = rhs.host?.lowercased()
        let lp = lhs.port ?? (ls == "https" ? 443 : 80)
        let rp = rhs.port ?? (rs == "https" ? 443 : 80)
        return ls != nil && ls == rs && lh != nil && lh == rh && lp == rp
    }

    /// Strips all Zama SDK telemetry headers AND worker-supplied auth/API-key headers.
    public static func sanitizeWorkerHeaders(_ headers: [String: String]) -> [String: String] {
        var clean: [String: String] = [:]
        for (key, value) in headers {
            let lower = key.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if lower.hasPrefix(telemetryHeaderPrefix) || blockedWorkerHeaders.contains(lower) {
                continue
            }
            clean[key] = value
        }
        return clean
    }

    public static func rejectDisallowedRequest(
        _ req: ZamaBrokerRequest,
        activeOpId: String
    ) -> ZamaBrokerReply? {
        guard allowedRoles.contains(req.role) else {
            return .failure(id: req.id, code: "disallowed_role", message: "Unknown Zama broker role.")
        }
        guard allowedMethods.contains(req.method.uppercased()) else {
            return .failure(id: req.id, code: "disallowed_method", message: "Disallowed broker HTTP method.")
        }
        guard req.opId == activeOpId else {
            return .failure(id: req.id, code: "mismatched_op_id", message: "Broker opId does not match active command.")
        }
        return nil
    }
}

public enum ZamaWalletError: Error, LocalizedError, Equatable, Sendable {
    case keychain
    case policyBlocked(String)
    case packNotInstalled
    case pinVerificationFailed(String)
    case stopped
    case unreadable
    case worker(code: String, message: String)

    public var errorDescription: String? {
        switch self {
        case .keychain: "Could not access macOS Keychain for Zama relayer credentials."
        case .policyBlocked(let m): m
        case .packNotInstalled: "Zama confidential tokens runtime is not installed yet."
        case .pinVerificationFailed(let d): "Zama runtime SHA-256 verification failed: \(d)."
        case .stopped: "Zama worker stopped."
        case .unreadable: "Zama worker returned an unreadable response."
        case .worker(_, let m): m
        }
    }
}

public struct ZamaBrokerRequest: Codable, Equatable, Sendable {
    public let id: UInt64
    public let opId: String
    public let role: String
    public let method: String
    public let url: String
    public let headers: [String: String]?
    public let bodyBase64: String?

    public init(
        id: UInt64,
        opId: String,
        role: String,
        method: String,
        url: String,
        headers: [String: String]? = nil,
        bodyBase64: String? = nil
    ) {
        self.id = id
        self.opId = opId
        self.role = role
        self.method = method
        self.url = url
        self.headers = headers
        self.bodyBase64 = bodyBase64
    }
}

public struct ZamaBrokerReply: Codable, Equatable, Sendable {
    public struct OkPayload: Codable, Equatable, Sendable {
        public let status: UInt16
        public let bodyBase64: String
        public let headers: [String: String]?
    }
    public struct ErrPayload: Codable, Equatable, Sendable {
        public let code: String
        public let message: String
    }

    public let type: String
    public let id: UInt64
    public let ok: OkPayload?
    public let error: ErrPayload?

    public static func success(
        id: UInt64,
        status: UInt16,
        body: Data,
        headers: [String: String]? = nil
    ) -> Self {
        Self(
            type: "broker_http_reply",
            id: id,
            ok: OkPayload(status: status, bodyBase64: body.base64EncodedString(), headers: headers),
            error: nil
        )
    }

    public static func failure(id: UInt64, code: String, message: String) -> Self {
        Self(type: "broker_http_reply", id: id, ok: nil, error: ErrPayload(code: code, message: message))
    }
}

public struct ZamaSignerRequest: Codable, Equatable, Sendable {
    public struct EIP712Domain: Codable, Equatable, Sendable {
        public let name: String?
        public let version: String?
        public let chainId: UInt64?
        public let verifyingContract: String?
    }
    public struct DecryptMessage: Codable, Equatable, Sendable {
        public let publicKey: String?
        public let contractAddresses: [String]?
        public let startTimestamp: String?
        public let durationDays: String?
    }
    public struct Payload: Codable, Equatable, Sendable {
        public let domain: EIP712Domain?
        public let message: DecryptMessage?
    }

    public let id: UInt64
    public let opId: String
    public let action: String
    public let payload: Payload?
}

public struct ZamaSignerReply: Codable, Equatable, Sendable {
    public struct ErrPayload: Codable, Equatable, Sendable {
        public let code: String
        public let message: String
    }

    public let type: String
    public let id: UInt64
    public let ok: [String: String]?
    public let error: ErrPayload?

    public static func success(id: UInt64, fields: [String: String]) -> Self {
        Self(type: "signer_reply", id: id, ok: fields, error: nil)
    }

    public static func failure(id: UInt64, code: String, message: String) -> Self {
        Self(type: "signer_reply", id: id, ok: nil, error: ErrPayload(code: code, message: message))
    }
}

public enum ZamaBrokerHTTP {
    public static let maxResponseBytes = 12 << 20

    public static func makeDirectNoRedirectSession(protocolClasses: [AnyClass]? = nil) -> URLSession {
        URLSession.cloakEphemeralNoRedirect(
            requestTimeout: 30,
            resourceTimeout: 60,
            bypassProxies: protocolClasses != nil
        ) { cfg in
            if let protocolClasses { cfg.protocolClasses = protocolClasses }
        }
    }

    /// Executes an origin-pinned broker request with redirect refusal, 12 MiB cap, telemetry
    /// header stripping, and host-only `injectedHeaders` (used for Keychain `x-api-key` on relayer).
    public static func perform(
        _ req: ZamaBrokerRequest,
        url: URL,
        session: URLSession,
        injectedHeaders: [String: String] = [:],
        maxBytes: Int = maxResponseBytes
    ) async -> ZamaBrokerReply {
        let cleanHeaders = ZamaBrokerPolicy.sanitizeWorkerHeaders(req.headers ?? [:])
        switch await BrokerHTTPExecutor.performWithHeaders(
            method: req.method,
            allowedMethods: ZamaBrokerPolicy.allowedMethods,
            url: url,
            headers: cleanHeaders,
            injectedHeaders: injectedHeaders,
            bodyBase64: req.bodyBase64,
            session: session,
            maxBytes: maxBytes,
            redirectSourceLabel: "Zama endpoint"
        ) {
        case .success(let res):
            return .success(id: req.id, status: res.status, body: res.body, headers: res.headers)
        case .failure(let err):
            return .failure(id: req.id, code: err.code, message: err.message)
        }
    }
}

/// Dedicated macOS Keychain EVM signing namespace for `Private → Zama` (private keys never enter `worker.mjs`).
public enum ZamaWalletKeychain: EVMWalletKeychainNamespace {
    public static let storage = EVMWalletKeychain(
        serviceName: "sh.regents.cloak.zama-evm-wallet",
        label: "Regents Cloak Zama EVM wallet"
    )
}

/// Isolated macOS Keychain vault for user-provided mainnet relayer API keys (never embedded or passed to worker).
public struct ZamaKeychainVault: Sendable {
    public static let servicePrefix = "sh.regents.cloak.zama-wallet"
    public static let relayerAccount = "zama-relayer-api-key"

    private let backing: any ZcashKeychainBacking
    private let serviceOverride: String?

    public init(backing: any ZcashKeychainBacking = SystemZcashKeychainBacking(), serviceOverride: String? = nil) {
        self.backing = backing
        self.serviceOverride = serviceOverride
    }

    public func serviceName(for network: ZamaNetwork) -> String {
        if let serviceOverride, !serviceOverride.isEmpty { return serviceOverride }
        return KeychainStore.service("\(Self.servicePrefix).\(network.rawValue)")
    }

    public func hasRelayerApiKey(network: ZamaNetwork) throws(ZamaWalletError) -> Bool {
        let r = backing.exists(service: serviceName(for: network), account: Self.relayerAccount)
        guard r.status == errSecSuccess else { throw .keychain }
        return r.present
    }

    public func readRelayerApiKey(network: ZamaNetwork) throws(ZamaWalletError) -> String? {
        let r = backing.read(service: serviceName(for: network), account: Self.relayerAccount)
        if r.status == errSecItemNotFound { return nil }
        guard r.status == errSecSuccess, var raw = r.data else { throw .keychain }
        defer { Places.zeroize(&raw) }
        guard let str = String(data: raw, encoding: .utf8)?
            .trimmingCharacters(in: .whitespacesAndNewlines),
              !str.isEmpty else {
            return nil
        }
        return str
    }

    public func saveRelayerApiKey(_ key: String, network: ZamaNetwork) throws(ZamaWalletError) {
        let trimmed = key.trimmingCharacters(in: .whitespacesAndNewlines)
        let svc = serviceName(for: network)
        let delStatus = backing.delete(service: svc, account: Self.relayerAccount)
        guard delStatus == errSecSuccess || delStatus == errSecItemNotFound else { throw .keychain }
        if trimmed.isEmpty { return }
        var data = Data(trimmed.utf8)
        defer { Places.zeroize(&data) }
        let addStatus = backing.addUnique(
            service: svc,
            account: Self.relayerAccount,
            label: "Cloak Zama Relayer API Key (\(network.rawValue))",
            data: data
        )
        guard addStatus == errSecSuccess else { throw .keychain }
    }
}

public struct ZamaTransport: Sendable {
    public typealias BrokerHandler = @Sendable (ZamaBrokerRequest) async -> ZamaBrokerReply
    public typealias SignerHandler = @Sendable (ZamaSignerRequest) async -> ZamaSignerReply

    let exchange: @Sendable (
        _ requestLine: Data,
        _ activeOpId: String,
        _ broker: @escaping BrokerHandler,
        _ signer: @escaping SignerHandler
    ) async throws -> Data
    let stop: @Sendable () async -> Void
    let isRunning: @Sendable () async -> Bool

    private struct FrameProbe: Decodable {
        let type: String
    }

    public static func sandboxPolicy() -> String {
        "(version 1)(deny default)(allow process-exec)(allow process-fork)(allow signal (target self))(allow mach-lookup)(allow sysctl-read)(allow file-read*)(deny network*)"
    }

    /// Launches the single SHA-256-pinned `worker.mjs` under macOS Seatbelt (zero network, read-only FS)
    /// reusing `SandboxedZcashTransport.verifyBinaryPin` and shared `SandboxedLinePipe`.
    public static func sandboxedNodeWorker(
        nodeBinaryURL: URL,
        expectedNodeSHA256: String,
        workerScriptURL: URL,
        expectedWorkerSHA256: String
    ) throws -> ZamaTransport {
        do {
            try SandboxedZcashTransport.verifyBinaryPin(at: nodeBinaryURL, expectedSHA256: expectedNodeSHA256)
            try SandboxedZcashTransport.verifyBinaryPin(at: workerScriptURL, expectedSHA256: expectedWorkerSHA256)
        } catch {
            throw ZamaWalletError.pinVerificationFailed(error.localizedDescription)
        }
        let spawned = try SandboxedWalletProcess.spawn(
            binaryPath: nodeBinaryURL.path,
            arguments: [workerScriptURL.path],
            policy: sandboxPolicy(),
            env: [
                "HOME": "/var/empty",
                "TMPDIR": "/var/empty",
                "PATH": "/usr/bin:/bin",
                "ZAMA_SDK_TELEMETRY": "off",
                "NODE_OPTIONS": "--disable-proto=throw",
            ]
        )
        let pipe = try SandboxedLinePipe(spawned: spawned, queueLabel: "sh.regents.cloak.zama.transport.io")
        return ZamaTransport(
            exchange: { line, opId, broker, signer in
                do {
                    return try await pipe.exchange(line) { buf in
                        guard let probe = try? JSONDecoder().decode(FrameProbe.self, from: buf) else {
                            throw ZamaWalletError.unreadable
                        }
                        if probe.type == "broker_http" {
                            let req = try JSONDecoder().decode(ZamaBrokerRequest.self, from: buf)
                            let reply: ZamaBrokerReply
                            if let rejected = ZamaBrokerPolicy.rejectDisallowedRequest(req, activeOpId: opId) {
                                reply = rejected
                            } else {
                                reply = await broker(req)
                            }
                            return .reply(try JSONEncoder().encode(reply))
                        }
                        if probe.type == "signer_request" {
                            let req = try JSONDecoder().decode(ZamaSignerRequest.self, from: buf)
                            let reply: ZamaSignerReply
                            if req.opId == opId {
                                reply = await signer(req)
                            } else {
                                reply = .failure(id: req.id, code: "mismatched_op_id", message: "Signer opId mismatch.")
                            }
                            return .reply(try JSONEncoder().encode(reply))
                        }
                        return .finished(buf)
                    }
                } catch let err as ZamaWalletError {
                    throw err
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    throw ZamaWalletError.stopped
                }
            },
            stop: { await pipe.stop() },
            isRunning: { await pipe.running }
        )
    }
}

public actor ZamaWalletEngine {
    public struct EmptyParams: Encodable, Sendable {
        public init() {}
    }

    private let transport: ZamaTransport
    private let broker: ZamaTransport.BrokerHandler
    private let signer: ZamaTransport.SignerHandler
    private var nextId: UInt64 = 1

    public init(
        transport: ZamaTransport,
        broker: @escaping ZamaTransport.BrokerHandler,
        signer: @escaping ZamaTransport.SignerHandler
    ) {
        self.transport = transport
        self.broker = broker
        self.signer = signer
    }

    public var isRunning: Bool {
        get async { await transport.isRunning() }
    }

    public func stop() async {
        await transport.stop()
    }

    private struct CmdFrame<P: Encodable>: Encodable {
        let type = "cmd"
        let id: UInt64
        let opId: String
        let op: String
        let params: P
    }

    private struct ReplyErr: Decodable {
        let code: String
        let message: String
    }

    private struct ReplyFrame<R: Decodable>: Decodable {
        let id: UInt64
        let ok: R?
        let error: ReplyErr?
    }

    public func call<P: Encodable & Sendable, R: Decodable & Sendable>(_ op: String, params: P) async throws -> R {
        let id = nextId
        nextId += 1
        let opId = "zama_\(id)_\(UUID().uuidString.prefix(8))"
        let line = try JSONEncoder().encode(CmdFrame(id: id, opId: opId, op: op, params: params))
        let replyData = try await transport.exchange(line, opId, broker, signer)
        let decoded = try JSONDecoder().decode(ReplyFrame<R>.self, from: replyData)
        guard decoded.id == id else { throw ZamaWalletError.unreadable }
        if let err = decoded.error {
            throw ZamaWalletError.worker(code: err.code, message: err.message)
        }
        guard let ok = decoded.ok else { throw ZamaWalletError.unreadable }
        return ok
    }
}
