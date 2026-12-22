import CryptoKit
import Darwin
import Foundation
import os

public enum CloakBonjourConstants {
    public static let serviceType = "_cloak-handoff._tcp.", domain = "local."
    public static let defaultPort: UInt16 = 17654, protocolVersion = 2
    #if DEBUG || CLOAK_DEV_PRIVATE_FUNDS
    public static let capabilities = "wallets,approvals,guardian,chat,screenshots,transfers,control,earn,aztec-zktls"
    #else
    public static let capabilities = "wallets,approvals,guardian,chat,screenshots,transfers,control,earn"
    #endif
}

public enum CloakDesktopPlatform: String, Codable, CaseIterable, Sendable {
    case macos, windows, linux, unknown
}

public struct CloakBonjourMetadata: Equatable, Sendable {
    public var version: Int = CloakBonjourConstants.protocolVersion
    public var proto: String = "cloak-handoff"
    public let deviceName, fingerprint: String
    public var tailscaleOrigin: String?
    public var capabilities: [String] = CloakBonjourConstants.capabilities.split(separator: ",").map(String.init)
    public var platform: CloakDesktopPlatform = .macos

    public func txtRecordDictionary() -> [String: Data] {
        var dict: [String: Data] = [
            "v": Data("\(version)".utf8), "proto": Data(proto.utf8), "device": Data(String(deviceName.prefix(64)).utf8),
            "fp": Data(fingerprint.utf8), "caps": Data(capabilities.joined(separator: ",").utf8), "os": Data(platform.rawValue.utf8),
        ]
        if let ts = tailscaleOrigin, CloakPairingPayload.isValidTailscaleOrigin(ts) { dict["ts"] = Data(ts.utf8) }
        return dict
    }
}

public extension CloakBonjourMetadata {
    init?(txtRecord: [String: Data]) {
        func str(_ k: String) -> String? { txtRecord[k].flatMap { String(data: $0, encoding: .utf8) } }
        guard let v = str("v").flatMap(Int.init), let proto = str("proto"), proto == "cloak-handoff",
              let device = str("device"), !device.isEmpty, let fp = str("fp"), CloakPairingPayload.isValidFingerprint(fp) else { return nil }
        self.init(version: v, proto: proto, deviceName: device, fingerprint: fp,
                  tailscaleOrigin: str("ts").flatMap { CloakPairingPayload.isValidTailscaleOrigin($0) ? $0 : nil },
                  capabilities: (str("caps") ?? "").split(separator: ",").map(String.init).filter { !$0.isEmpty },
                  platform: str("os").flatMap(CloakDesktopPlatform.init(rawValue:)) ?? .macos)
    }
}

public struct CloakPairingPayload: Equatable, Sendable {
    public let version: Int, invite: String, lanOrigin: URL?, tailscaleOrigin: URL?, bonjourServiceName: String?, deviceName: String?, fingerprint: String?, platform: CloakDesktopPlatform

    public enum ParseError: LocalizedError, Equatable, Sendable {
        case unsupportedFormat, missingInvite, missingEndpoint, invalidLANOrigin, invalidTailscaleOrigin, invalidFingerprint
        public var errorDescription: String? {
            switch self {
            case .unsupportedFormat: "Not a valid Cloak pairing invitation."
            case .missingInvite: "Pairing invitation is missing its one-time token."
            case .missingEndpoint: "Pairing invitation must include a LAN or Tailscale address."
            case .invalidLANOrigin: "LAN address must be a private local network URL."
            case .invalidTailscaleOrigin: "Tailscale address must be an HTTPS *.ts.net URL."
            case .invalidFingerprint: "Device fingerprint must be 16 lowercase hex characters."
            }
        }
    }

    public init(
        version: Int = CloakBonjourConstants.protocolVersion, invite: String, lanOrigin: URL? = nil, tailscaleOrigin: URL? = nil,
        bonjourServiceName: String? = nil, deviceName: String? = nil, fingerprint: String? = nil, platform: CloakDesktopPlatform = .macos
    ) throws(ParseError) {
        guard !invite.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw .missingInvite }
        if let lan = lanOrigin, !Self.isValidLANOrigin(lan.absoluteString) { throw .invalidLANOrigin }
        if let ts = tailscaleOrigin, !Self.isValidTailscaleOrigin(ts.absoluteString) { throw .invalidTailscaleOrigin }
        guard lanOrigin != nil || tailscaleOrigin != nil else { throw .missingEndpoint }
        if let fp = fingerprint, !Self.isValidFingerprint(fp) { throw .invalidFingerprint }
        self.version = version; self.invite = invite; self.lanOrigin = lanOrigin; self.tailscaleOrigin = tailscaleOrigin
        self.bonjourServiceName = bonjourServiceName; self.deviceName = deviceName; self.fingerprint = fingerprint; self.platform = platform
    }

    public static func parse(_ raw: String) throws(ParseError) -> CloakPairingPayload {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.hasPrefix("{") ? try parseJSON(t) : try parseURL(t)
    }

    public static func parseURL(_ raw: String) throws(ParseError) -> CloakPairingPayload {
        guard let comps = URLComponents(string: raw), comps.scheme?.lowercased() == "regentsmobile", comps.host?.lowercased() == "cloak-pair" else { throw .unsupportedFormat }
        let p = Dictionary((comps.queryItems ?? []).compactMap { item in item.value.map { (item.name, $0) } }, uniquingKeysWith: { _, new in new })
        return try build(version: p["v"].flatMap(Int.init) ?? 1, invite: p["invite"], lan: p["lan"], server: p["server"], bonjour: p["bonjour"], name: p["name"], fp: p["fp"], platform: p["platform"] ?? p["os"])
    }

    private struct JSONPayload: Decodable { let v: Int?, type: String?, invite: String?, lan: String?, server: String?, bonjour: String?, name: String?, fp: String?, platform: String?, os: String? }

    public static func parseJSON(_ raw: String) throws(ParseError) -> CloakPairingPayload {
        guard let data = raw.data(using: .utf8), let d = try? JSONDecoder().decode(JSONPayload.self, from: data), d.type == "cloak-pair" else { throw .unsupportedFormat }
        return try build(version: d.v ?? CloakBonjourConstants.protocolVersion, invite: d.invite, lan: d.lan, server: d.server, bonjour: d.bonjour, name: d.name, fp: d.fp, platform: d.platform ?? d.os)
    }

    private static func build(version: Int, invite: String?, lan: String?, server: String?, bonjour: String?, name: String?, fp: String?, platform: String?) throws(ParseError) -> CloakPairingPayload {
        guard let invite, !invite.isEmpty else { throw .missingInvite }
        var lanURL: URL?, tsURL: URL?
        if let lan, !lan.isEmpty { guard isValidLANOrigin(lan), let u = URL(string: lan) else { throw .invalidLANOrigin }; lanURL = u }
        if let server, !server.isEmpty { guard isValidTailscaleOrigin(server), let u = URL(string: server) else { throw .invalidTailscaleOrigin }; tsURL = u }
        let resolvedPlatform = platform.flatMap { CloakDesktopPlatform(rawValue: $0.lowercased()) } ?? .macos
        return try CloakPairingPayload(version: version, invite: invite, lanOrigin: lanURL, tailscaleOrigin: tsURL, bonjourServiceName: bonjour, deviceName: name, fingerprint: fp, platform: resolvedPlatform)
    }

    public func pairingURL() -> URL {
        var comps = URLComponents(); comps.scheme = "regentsmobile"; comps.host = "cloak-pair"
        let pairs: [(String, String?)] = [
            ("v", "\(version)"), ("invite", invite), ("lan", lanOrigin?.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))),
            ("server", tailscaleOrigin?.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))),
            ("bonjour", bonjourServiceName), ("name", deviceName), ("fp", fingerprint), ("platform", platform.rawValue),
        ]
        comps.queryItems = pairs.compactMap { k, v in v.flatMap { $0.isEmpty ? nil : URLQueryItem(name: k, value: $0) } }
        return comps.url!
    }

    public static func isValidTailscaleOrigin(_ raw: String) -> Bool {
        guard raw.count <= 512, let c = URLComponents(string: raw), c.scheme?.lowercased() == "https", let host = c.host?.lowercased(),
              host.hasSuffix(".ts.net"), host.count > 7, c.user == nil, c.password == nil, ["", "/"].contains(c.path), c.query == nil, c.fragment == nil else { return false }
        return true
    }

    public static func isValidLANOrigin(_ raw: String) -> Bool {
        guard raw.count <= 256, let c = URLComponents(string: raw), let scheme = c.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = c.host?.lowercased(), !host.isEmpty, c.user == nil, c.password == nil, ["", "/"].contains(c.path), c.query == nil, c.fragment == nil else { return false }
        return (host.hasSuffix(".local") && host.count > 6) || isPrivateIPv4(host)
    }

    public static func isPrivateIPv4(_ host: String) -> Bool {
        let o = host.split(separator: ".").compactMap { UInt8($0) }
        return o.count == 4 && (o[0] == 10 || (o[0] == 172 && (16...31).contains(o[1])) || (o[0] == 192 && o[1] == 168) || (o[0] == 169 && o[1] == 254) || o[0] == 127)
    }

    public static func isValidFingerprint(_ fp: String) -> Bool { fp.count == 16 && fp.unicodeScalars.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) } }
}

public enum CloakCompanionNetworkDetector {
    public static func companionFingerprint(from key: SymmetricKey) -> String {
        HKDF<SHA256>.deriveKey(inputKeyMaterial: key, info: Data("cloak-companion-public-fp-v1".utf8), outputByteCount: 8)
            .withUnsafeBytes { $0.map { String(format: "%02x", $0) }.joined() }
    }

    public static func detectPrimaryLANIPv4() -> String? {
        var ifaddr: UnsafeMutablePointer<ifaddrs>?; guard getifaddrs(&ifaddr) == 0, let first = ifaddr else { return nil }; defer { freeifaddrs(ifaddr) }
        var preferred: String?, fallback: String?, ptr: UnsafeMutablePointer<ifaddrs>? = first
        while let cur = ptr {
            defer { ptr = cur.pointee.ifa_next }
            let flags = Int32(cur.pointee.ifa_flags)
            guard (flags & IFF_UP) != 0, (flags & IFF_RUNNING) != 0, (flags & IFF_LOOPBACK) == 0, let sa = cur.pointee.ifa_addr, sa.pointee.sa_family == UInt8(AF_INET) else { continue }
            let name = String(cString: cur.pointee.ifa_name); if ["utun", "awdl", "llw", "bridge"].contains(where: name.hasPrefix) { continue }
            var buf = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            guard getnameinfo(sa, socklen_t(sa.pointee.sa_len), &buf, socklen_t(buf.count), nil, 0, NI_NUMERICHOST) == 0 else { continue }
            let ip = String(decoding: buf.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self)
            guard CloakPairingPayload.isPrivateIPv4(ip), !ip.hasPrefix("127."), !ip.hasPrefix("169.254.") else { continue }
            if name == "en0" || name == "en1" { preferred = ip; break } else if fallback == nil { fallback = ip }
        }
        return preferred ?? fallback
    }

    public static func lanOrigin(port: UInt16 = CloakBonjourConstants.defaultPort) -> String? { detectPrimaryLANIPv4().map { "https://\($0):\(port)" } }
}

@MainActor
public final class CloakBonjourAdvertiser: NSObject, NetServiceDelegate {
    private let logger = Logger(subsystem: "sh.regents.cloak.companion", category: "bonjour")
    private var service: NetService?
    public private(set) var isAdvertising = false, publishedServiceName: String?, lastError: String?
    public override init() { super.init() }

    public func start(serviceName: String, port: UInt16 = CloakBonjourConstants.defaultPort, fingerprint: String, tailscaleOrigin: String? = nil) {
        stop()
        let cleaned = String(serviceName.trimmingCharacters(in: .whitespacesAndNewlines).prefix(63)), name = cleaned.isEmpty ? "Cloak on Mac" : cleaned
        let svc = NetService(domain: CloakBonjourConstants.domain, type: CloakBonjourConstants.serviceType, name: name, port: Int32(port))
        svc.setTXTRecord(NetService.data(fromTXTRecord: CloakBonjourMetadata(deviceName: name, fingerprint: fingerprint, tailscaleOrigin: tailscaleOrigin).txtRecordDictionary()))
        svc.delegate = self; svc.publish(); service = svc; publishedServiceName = name; isAdvertising = true; lastError = nil
        logger.notice("advertising Bonjour service _cloak-handoff._tcp on port \(port, privacy: .public)")
    }

    public func updateTailscaleOrigin(_ tailscaleOrigin: String?, deviceName: String, fingerprint: String) {
        service?.setTXTRecord(NetService.data(fromTXTRecord: CloakBonjourMetadata(deviceName: deviceName, fingerprint: fingerprint, tailscaleOrigin: tailscaleOrigin).txtRecordDictionary()))
    }

    public func stop() { service?.stop(); service?.delegate = nil; service = nil; isAdvertising = false }

    public nonisolated func netServiceDidPublish(_ sender: NetService) {
        let senderID = ObjectIdentifier(sender), name = sender.name
        Task { @MainActor [weak self] in
            guard let self, let current = self.service, ObjectIdentifier(current) == senderID else { return }
            self.publishedServiceName = name; self.isAdvertising = true; self.lastError = nil
        }
    }
    public nonisolated func netService(_ sender: NetService, didNotPublish errorDict: [String: NSNumber]) {
        let senderID = ObjectIdentifier(sender), code = errorDict[NetService.errorCode]?.intValue ?? -1
        Task { @MainActor [weak self] in
            guard let self, let current = self.service, ObjectIdentifier(current) == senderID else { return }
            self.isAdvertising = false; self.lastError = "Bonjour publish error (\(code))"
        }
    }
}

public enum CloakCompanionSignature {
    public static func sha256Hex(_ string: String) -> String { SHA256.hash(data: Data(string.utf8)).map { String(format: "%02x", $0) }.joined() }
    public static func sign(body: Data, deviceHashHex: String) -> String {
        let key = SymmetricKey(data: Data(SHA256.hash(data: Data(("cloak-companion-sig-v1:" + deviceHashHex).utf8))))
        return "hmac-sha256=" + HMAC<SHA256>.authenticationCode(for: body, using: key).map { String(format: "%02x", $0) }.joined()
    }
    public static func verify(header: String, body: Data, bearerToken: String) -> Bool {
        let expected = sign(body: body, deviceHashHex: sha256Hex(bearerToken))
        return expected.utf8.count == header.utf8.count && zip(expected.utf8, header.utf8).reduce(UInt8(0)) { $0 | ($1.0 ^ $1.1) } == 0
    }
}

public struct CloakCompanionWalletsSummary: Codable, Equatable, Sendable {
    public enum WalletStatus: String, Codable, Sendable { case ready, low, notCreated = "not_created", checking, error, disabled }
    public enum ArcStatus: String, Codable, Sendable { case idle, bridging, pendingAttestation = "pending_attestation", notCreated = "not_created", disabled }
    public enum ShieldedStatus: String, Codable, Sendable { case ready, locked, notConfigured = "not_configured", disabled }
    public enum TorPosture: String, Codable, Sendable { case offline, bootstrapping, connected, direct }
    public enum BillingMode: String, Codable, Sendable { case wallet, apiKey = "api_key" }

    public struct Boundless: Codable, Equatable, Sendable {
        public let status: WalletStatus, chainID: UInt64, network: String, asset: String, depositAddress: String?
        public let walletBalanceMicroUSD: UInt64, activeDepositMicroUSD: UInt64, totalMicroUSD: UInt64, canRefill: Bool
        public init(status: WalletStatus, chainID: UInt64 = 4217, network: String = "Tempo", asset: String = "USDC.e", depositAddress: String?, walletBalanceMicroUSD: UInt64, activeDepositMicroUSD: UInt64, totalMicroUSD: UInt64, canRefill: Bool) {
            self.status = status; self.chainID = chainID; self.network = network; self.asset = asset; self.depositAddress = depositAddress
            self.walletBalanceMicroUSD = walletBalanceMicroUSD; self.activeDepositMicroUSD = activeDepositMicroUSD; self.totalMicroUSD = totalMicroUSD; self.canRefill = canRefill
        }
    }

    public struct Surplus: Codable, Equatable, Sendable {
        public let status: WalletStatus, billingMode: BillingMode, chainID: UInt64, network: String, asset: String, depositAddress: String?
        public let walletBalanceMicroUSD: UInt64, apiCreditMicroUSD: UInt64, totalMicroUSD: UInt64, canRefill: Bool
        public init(status: WalletStatus, billingMode: BillingMode, chainID: UInt64 = 8453, network: String = "Base", asset: String = "USDC", depositAddress: String?, walletBalanceMicroUSD: UInt64, apiCreditMicroUSD: UInt64, totalMicroUSD: UInt64, canRefill: Bool) {
            self.status = status; self.billingMode = billingMode; self.chainID = chainID; self.network = network; self.asset = asset; self.depositAddress = depositAddress
            self.walletBalanceMicroUSD = walletBalanceMicroUSD; self.apiCreditMicroUSD = apiCreditMicroUSD; self.totalMicroUSD = totalMicroUSD; self.canRefill = canRefill
        }
    }

    public struct Venice: Codable, Equatable, Sendable {
        public let status: WalletStatus, billingMode: BillingMode, chainID: UInt64, network: String, asset: String, depositAddress: String?
        public let walletBalanceMicroUSD: UInt64, usdCreditMicroUSD: UInt64, diemCreditMicroUSD: UInt64, totalMicroUSD: UInt64, canRefill: Bool
        public init(status: WalletStatus, billingMode: BillingMode, chainID: UInt64 = 8453, network: String = "Base", asset: String = "USDC", depositAddress: String?, walletBalanceMicroUSD: UInt64, usdCreditMicroUSD: UInt64, diemCreditMicroUSD: UInt64, totalMicroUSD: UInt64, canRefill: Bool) {
            self.status = status; self.billingMode = billingMode; self.chainID = chainID; self.network = network; self.asset = asset; self.depositAddress = depositAddress
            self.walletBalanceMicroUSD = walletBalanceMicroUSD; self.usdCreditMicroUSD = usdCreditMicroUSD; self.diemCreditMicroUSD = diemCreditMicroUSD; self.totalMicroUSD = totalMicroUSD; self.canRefill = canRefill
        }
    }

    public struct Arc: Codable, Equatable, Sendable {
        public let status: ArcStatus, chainID: UInt64, network: String, asset: String, depositAddress: String?
        public let erc20BalanceMicroUSD: UInt64, gatewayBalanceMicroUSD: UInt64, totalMicroUSD: UInt64, pendingCCTPBurns: Int, bridgeAvailable: Bool, canRefill: Bool
        public init(status: ArcStatus, chainID: UInt64 = 5042, network: String = "Arc", asset: String = "USDC", depositAddress: String?, erc20BalanceMicroUSD: UInt64, gatewayBalanceMicroUSD: UInt64, totalMicroUSD: UInt64, pendingCCTPBurns: Int, bridgeAvailable: Bool, canRefill: Bool) {
            self.status = status; self.chainID = chainID; self.network = network; self.asset = asset; self.depositAddress = depositAddress
            self.erc20BalanceMicroUSD = erc20BalanceMicroUSD; self.gatewayBalanceMicroUSD = gatewayBalanceMicroUSD; self.totalMicroUSD = totalMicroUSD
            self.pendingCCTPBurns = pendingCCTPBurns; self.bridgeAvailable = bridgeAvailable; self.canRefill = canRefill
        }
    }

    public struct Shielded: Codable, Equatable, Sendable {
        public let status: ShieldedStatus, network: String, chainID: UInt64, torPosture: TorPosture, noteCount: Int, shieldedBalanceText: String?, isAvailable: Bool
        public init(status: ShieldedStatus, network: String = "Ethereum", chainID: UInt64 = 1, torPosture: TorPosture = .offline, noteCount: Int = 0, shieldedBalanceText: String? = nil, isAvailable: Bool = false) {
            self.status = status; self.network = network; self.chainID = chainID; self.torPosture = torPosture; self.noteCount = noteCount; self.shieldedBalanceText = shieldedBalanceText; self.isAvailable = isAvailable
        }
    }

    public let version: Int, generatedAt: String, deviceName: String, securityProfile: SecurityProfile
    public let totalSpendableMicroUSD: UInt64, formattedTotalUSD: String, isLowBalance: Bool
    public let boundless: Boundless, surplus: Surplus, venice: Venice, arc: Arc, shielded: Shielded
    public let aztec: AztecCompanionSummary?

    public init(
        version: Int = 1,
        generatedAt: String,
        deviceName: String,
        securityProfile: SecurityProfile,
        totalSpendableMicroUSD: UInt64,
        formattedTotalUSD: String,
        isLowBalance: Bool,
        boundless: Boundless,
        surplus: Surplus,
        venice: Venice,
        arc: Arc,
        shielded: Shielded,
        aztec: AztecCompanionSummary? = nil
    ) {
        self.version = version
        self.generatedAt = generatedAt
        self.deviceName = deviceName
        self.securityProfile = securityProfile
        self.totalSpendableMicroUSD = totalSpendableMicroUSD
        self.formattedTotalUSD = formattedTotalUSD
        self.isLowBalance = isLowBalance
        self.boundless = boundless
        self.surplus = surplus
        self.venice = venice
        self.arc = arc
        self.shielded = shielded
        self.aztec = aztec
    }
}

public enum CloakCompanionRedactor {
    public enum RedactionError: LocalizedError, Equatable, Sendable {
        case invalidDepositAddress(String), forbiddenSecretOrPathDetected, securityProfileViolation
        public var errorDescription: String? {
            switch self {
            case .invalidDepositAddress(let rail): "Invalid EVM deposit address for \(rail)."
            case .forbiddenSecretOrPathDetected: "Refused to export payload containing potential key material or local paths."
            case .securityProfileViolation: "Cloud wallet data is disallowed under the current security profile."
            }
        }
    }

    private static let forbiddenSubstrings = ["/users/", "/library/", "/volumes/", "/private/var/", "file://", "privatekeyhex", "private_key", "seedphrase", "seed_phrase", "mnemonic", "nsec1", "xprv", "\"sk-", "\"inf_", "\"vk-"]

    public static func isValidEVMAddress(_ raw: String) -> Bool {
        raw.count == 42 && raw.hasPrefix("0x") && raw.dropFirst(2).unicodeScalars.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) || ("A"..."F").contains($0) }
    }

    public static func containsForbiddenLeak(_ text: String) -> Bool {
        let lower = text.replacingOccurrences(of: "\\/", with: "/").lowercased()
        return forbiddenSubstrings.contains(where: lower.contains) || lower.contains("~/") || text.contains(/0x[0-9a-fA-F]{64}/)
    }

    fileprivate static func validatedEncodedData<T: Encodable>(_ value: T, allowTxHash: Bool = false) throws(RedactionError) -> Data {
        let enc = JSONEncoder(); enc.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? enc.encode(value), let text = String(data: data, encoding: .utf8),
              !(allowTxHash ? containsForbiddenLeakAllowingTxHash(text) : containsForbiddenLeak(text)) else { throw .forbiddenSecretOrPathDetected }
        return data
    }

    public static func validatedSummaryData(_ summary: CloakCompanionWalletsSummary) throws(RedactionError) -> Data {
        for (rail, addr) in [("boundless", summary.boundless.depositAddress), ("surplus", summary.surplus.depositAddress), ("venice", summary.venice.depositAddress), ("arc", summary.arc.depositAddress)] {
            if let addr, !isValidEVMAddress(addr) { throw .invalidDepositAddress(rail) }
        }
        if summary.securityProfile == .localOnly || summary.securityProfile == .anonCloud {
            let leaked = summary.boundless.status != .disabled || summary.boundless.depositAddress != nil || summary.boundless.totalMicroUSD != 0
                || summary.surplus.status != .disabled || summary.surplus.depositAddress != nil || summary.surplus.totalMicroUSD != 0
                || summary.venice.status != .disabled || summary.venice.depositAddress != nil || summary.venice.totalMicroUSD != 0
                || summary.arc.status != .disabled || summary.arc.depositAddress != nil || summary.arc.totalMicroUSD != 0
            if leaked { throw .securityProfileViolation }
        }
        return try validatedEncodedData(summary)
    }

    public static func containsForbiddenLeakAllowingTxHash(_ text: String) -> Bool {
        containsForbiddenLeak(text.replacing(/"txHash"\s*:\s*"0x[0-9a-fA-F]{64}"/, with: "\"txHash\":\"<tx>\""))
    }

    public static func validatedControlStatusData(_ status: CloakCompanionControlStatus) throws(RedactionError) -> Data {
        try validatedEncodedData(status, allowTxHash: true)
    }

    public static func validatedTaskmarketTasksData(_ page: CloakTaskmarketTasksPage) throws(RedactionError) -> Data {
        try validatedEncodedData(page, allowTxHash: true)
    }
}

public enum CloakRemoteApprovalKind: String, Codable, CaseIterable, Sendable {
    case arcBridge = "arc_bridge", shieldedWithdrawal = "shielded_withdrawal", spendCapOverride = "spend_cap_override", walletTransfer = "wallet_transfer"
    case railgunShielded = "railgun_shielded", privacyPoolsV2 = "privacy_pools_v2", zkapiCredential = "zkapi_credential", pqFrameTx = "pq_frame_tx"
    case taskmarketAction = "taskmarket_action"
    case aztecZkTlsFund = "aztec_zktls_fund"
    case aztecZkTlsClaim = "aztec_zktls_claim"

    public var isPrivateMoneyRail: Bool {
        switch self {
        case .shieldedWithdrawal, .railgunShielded, .privacyPoolsV2,
             .zkapiCredential, .pqFrameTx, .aztecZkTlsFund, .aztecZkTlsClaim: true
        case .arcBridge, .spendCapOverride, .walletTransfer, .taskmarketAction: false
        }
    }
}

public enum CloakRemoteApprovalStatus: String, Codable, CaseIterable, Sendable { case pending, approved, rejected, expired, cancelled }

public struct CloakApprovalPrivacyMetadata: Codable, Equatable, Sendable {
    public let protocolBadge: String?
    public let aspStatus: String?
    public let aspRoot: String?
    public let proofCommitment: String?
    public let relayerFeeFormatted: String?
    public let pqScheme: String?
    public let frameNonce: UInt64?
    public let torRouted: Bool?
    public let spendGuardrailCap: String?
    public let formalModelRef: String?
}

public struct CloakRemoteApprovalCreateInput: Codable, Equatable, Sendable {
    public let id: UUID, kind: CloakRemoteApprovalKind, title: String, summary: String, amountMicroUSD: UInt64
    public let formattedAmount: String, sourceRail: String, destinationRail: String, destinationAddress: String?, reason: String, ttlSeconds: Int
    public let privacyMetadata: CloakApprovalPrivacyMetadata?
    public let aztecZkTlsMetadata: AztecZkTlsApprovalMetadata?
    public let schemaVersion: UInt32?
    public let stage: String?
    public let artifactOrArgsSha256: String?
    public let currency: String?
    public let policyEpoch: UInt64?
    public let postureHash: String?
    public let approvingPrincipalId: String?
    public init(
        id: UUID = UUID(),
        kind: CloakRemoteApprovalKind,
        title: String,
        summary: String,
        amountMicroUSD: UInt64,
        formattedAmount: String,
        sourceRail: String,
        destinationRail: String,
        destinationAddress: String? = nil,
        reason: String,
        ttlSeconds: Int = 300,
        privacyMetadata: CloakApprovalPrivacyMetadata? = nil,
        aztecZkTlsMetadata: AztecZkTlsApprovalMetadata? = nil,
        schemaVersion: UInt32? = nil,
        stage: String? = nil,
        artifactOrArgsSha256: String? = nil,
        currency: String? = nil,
        policyEpoch: UInt64? = nil,
        postureHash: String? = nil,
        approvingPrincipalId: String? = nil
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.summary = summary
        self.amountMicroUSD = amountMicroUSD
        self.formattedAmount = formattedAmount
        self.sourceRail = sourceRail
        self.destinationRail = destinationRail
        self.destinationAddress = destinationAddress
        self.reason = reason
        self.ttlSeconds = ttlSeconds
        self.privacyMetadata = privacyMetadata
        self.aztecZkTlsMetadata = aztecZkTlsMetadata
        self.schemaVersion = schemaVersion
        self.stage = stage
        self.artifactOrArgsSha256 = artifactOrArgsSha256
        self.currency = currency
        self.policyEpoch = policyEpoch
        self.postureHash = postureHash
        self.approvingPrincipalId = approvingPrincipalId
    }
}

public struct CloakRemoteApprovalRequest: Codable, Identifiable, Equatable, Sendable {
    public let id: UUID, kind: CloakRemoteApprovalKind, title: String, summary: String, amountMicroUSD: UInt64
    public let formattedAmount: String, sourceRail: String, destinationRail: String, destinationAddress: String?
    public let reason: String, deviceName: String, status: CloakRemoteApprovalStatus, createdAt: String, expiresAt: String, challengeNonce: String
    public let privacyMetadata: CloakApprovalPrivacyMetadata?
    public let aztecZkTlsMetadata: AztecZkTlsApprovalMetadata?
    public let schemaVersion: UInt32?, stage: String?, artifactOrArgsSha256: String?, currency: String?, policyEpoch: UInt64?, postureHash: String?, approvingPrincipalId: String?
    public let decidedAt: String?, decidedByDevice: String?, biometricVerified: Bool?, signature: String?, note: String?

    public enum UXResolution: Equatable, Sendable {
        case pending(remainingSeconds: Int)
        case stalePolicyDrift
        case expired
        case approved
        case rejected(reason: String?)
        case cancelled
    }

    public func uxResolution(now: Date = .now, livePolicyEpoch: UInt64? = nil) -> UXResolution {
        if note?.localizedCaseInsensitiveContains("policy_epoch_drift") == true {
            return .stalePolicyDrift
        }
        switch status {
        case .approved:
            return .approved
        case .expired:
            return .expired
        case .cancelled:
            return .cancelled
        case .rejected:
            let trimmed = note?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return .rejected(reason: trimmed.isEmpty ? nil : trimmed)
        case .pending:
            if let live = livePolicyEpoch, let bound = policyEpoch, live > 0, bound > 0, live != bound {
                return .stalePolicyDrift
            }
            guard let exp = CloakCompanionUX.parseRFC3339(expiresAt), exp > now else {
                return .expired
            }
            return .pending(remainingSeconds: max(1, Int(ceil(exp.timeIntervalSince(now)))))
        }
    }
}

public enum CloakCompanionUX {
    public static func parseRFC3339(_ raw: String) -> Date? {
        (try? Date(raw, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
            ?? (try? Date(raw, strategy: .iso8601))
    }

    public static func deviceLabel(_ raw: String?, maxLength: Int = 64) -> String {
        let limit = max(1, maxLength)
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if trimmed.isEmpty {
            return "Mobile device"
        }
        if trimmed.count > limit {
            return String(trimmed.prefix(limit - 1)) + "…"
        }
        return trimmed
    }

    public static func remainingText(_ seconds: Int) -> String {
        let clamped = max(0, seconds)
        return clamped >= 60 ? "\(clamped / 60)m \(clamped % 60)s left" : "\(clamped)s left"
    }

    public static func stalePolicyExplanation(title: String) -> String {
        "Blocked “\(deviceLabel(title, maxLength: 48))” because security settings on this Mac tightened. Start the action again if you still want to approve it."
    }
}

public struct CloakRemoteApprovalPolicy: Equatable, Sendable {
    public let dailyAutoApproveCapMicroUSD: UInt64, largeArcBridgeThresholdMicroUSD: UInt64
    public init(dailyAutoApproveCapMicroUSD: UInt64 = 50_000_000, largeArcBridgeThresholdMicroUSD: UInt64 = 25_000_000) {
        self.dailyAutoApproveCapMicroUSD = dailyAutoApproveCapMicroUSD; self.largeArcBridgeThresholdMicroUSD = largeArcBridgeThresholdMicroUSD
    }
    public enum Decision: Equatable, Sendable { case autoApprove, requireRemoteFaceID(reason: String), requireLocalConfirmation(reason: String) }

    public func evaluate(kind: CloakRemoteApprovalKind, amountMicroUSD: UInt64, spentTodayMicroUSD: UInt64, isPhonePaired: Bool) -> Decision {
        let reason: String? = switch kind {
        case .shieldedWithdrawal: "Shielded wallet withdrawals require biometric co-sign."
        case .railgunShielded: "RAILGUN shielded operations require explicit biometric co-sign."
        case .privacyPoolsV2: "Privacy Pools v2 (Base ppUSDC -> x402) withdrawals require ASP-verified biometric co-sign."
        case .zkapiCredential: "One-time zkAPI anonymous credential issuance requires explicit biometric co-sign."
        case .pqFrameTx: "Post-quantum LeanSPHINCS / EIP-8141 Frame transactions require biometric co-sign."
        case .taskmarketAction: "Taskmarket financial actions require biometric co-sign."
        case .aztecZkTlsFund: "Revolut zkTLS to private Aztec funding requires biometric co-sign."
        case .aztecZkTlsClaim: "Private Aztec zkTLS note claims require biometric co-sign."
        case .arcBridge where amountMicroUSD >= largeArcBridgeThresholdMicroUSD: "Large Arc cross-rail bridge exceeds \(UnifiedBalanceSummary.formatUSD(largeArcBridgeThresholdMicroUSD)) threshold."
        case .spendCapOverride: "Spend exceeds daily auto-approve cap (\(UnifiedBalanceSummary.formatUSD(dailyAutoApproveCapMicroUSD)))."
        case .arcBridge, .walletTransfer: {
            let (projected, overflow) = spentTodayMicroUSD.addingReportingOverflow(amountMicroUSD)
            return (overflow || projected > dailyAutoApproveCapMicroUSD) ? "Exceeds Mac daily auto-approve cap (\(UnifiedBalanceSummary.formatUSD(dailyAutoApproveCapMicroUSD)))." : nil
        }()
        }
        guard let reason else { return .autoApprove }
        return isPhonePaired ? .requireRemoteFaceID(reason: reason) : .requireLocalConfirmation(reason: reason)
    }
}

public struct CloakGuardianBundle: Codable, Equatable, Sendable {
    public var schemaVersion: Int = 1, bundleID: UUID = UUID()
    public let deviceName, createdAt: String
    public let walletKinds: [WalletRecoveryVault.WalletKind], walletAddresses: [String: String], envelopeSHA256: String, envelope: WalletRecoveryVault.Envelope
}

public enum CloakGuardianBuilder {
    public enum GuardianError: LocalizedError, Equatable, Sendable {
        case invalidVaultEnvelope, invalidWalletMetadata, weakKDFParameters, checksumMismatch, forbiddenPlaintextDetected
        public var errorDescription: String? {
            switch self {
            case .invalidVaultEnvelope: "Encrypted .cloakvault envelope is invalid."
            case .invalidWalletMetadata: "Guardian bundle wallet kinds and addresses must match valid EVM addresses."
            case .weakKDFParameters: "Encrypted .cloakvault KDF parameters are below minimum security requirements."
            case .checksumMismatch: "Guardian envelope SHA-256 checksum does not match."
            case .forbiddenPlaintextDetected: "Guardian bundle must never contain plaintext private keys or local paths."
            }
        }
    }

    public static func envelopeSHA256(for envelope: WalletRecoveryVault.Envelope) -> String {
        CloakCompanionSignature.sha256Hex("\(envelope.format)|\(envelope.version)|\(envelope.kdf)|\(envelope.rounds)|\(envelope.saltBase64)|\(envelope.ciphertextBase64)")
    }

    public static func build(
        fromEncryptedVaultData vaultData: Data, walletAddresses: [WalletRecoveryVault.WalletKind: String],
        deviceName: String, bundleID: UUID = UUID(), createdAt: Date = .now
    ) throws(GuardianError) -> CloakGuardianBundle {
        guard let envelope = try? JSONDecoder().decode(WalletRecoveryVault.Envelope.self, from: vaultData) else { throw .invalidVaultEnvelope }
        let sortedKinds = WalletRecoveryVault.WalletKind.allCases.filter { walletAddresses[$0] != nil }
        guard !sortedKinds.isEmpty else { throw .invalidWalletMetadata }
        var addrMap: [String: String] = [:]
        for kind in sortedKinds {
            guard let addr = walletAddresses[kind], CloakCompanionRedactor.isValidEVMAddress(addr) else { throw .invalidWalletMetadata }
            addrMap[kind.rawValue] = addr
        }
        let iso = ISO8601DateFormatter(); iso.formatOptions = [.withInternetDateTime]
        let bundle = CloakGuardianBundle(schemaVersion: 1, bundleID: bundleID, deviceName: deviceName, createdAt: iso.string(from: createdAt),
                                         walletKinds: sortedKinds, walletAddresses: addrMap, envelopeSHA256: envelopeSHA256(for: envelope), envelope: envelope)
        try verifyIntegrity(bundle); return bundle
    }

    public static func verifyIntegrity(_ bundle: CloakGuardianBundle) throws(GuardianError) {
        let env = bundle.envelope
        guard bundle.schemaVersion == 1, env.format == WalletRecoveryVault.formatName, env.version == WalletRecoveryVault.currentVersion, env.kdf == WalletRecoveryVault.kdfName else { throw .invalidVaultEnvelope }
        guard env.rounds >= 100_000, env.rounds <= 5_000_000 else { throw .weakKDFParameters }
        guard let salt = Data(base64Encoded: env.saltBase64), salt.count == 32, let cipher = Data(base64Encoded: env.ciphertextBase64), cipher.count >= 28 else { throw .invalidVaultEnvelope }
        guard bundle.envelopeSHA256 == envelopeSHA256(for: env) else { throw .checksumMismatch }
        guard !bundle.walletKinds.isEmpty, bundle.walletAddresses.count == bundle.walletKinds.count,
              bundle.walletKinds.allSatisfy({ bundle.walletAddresses[$0.rawValue].map(CloakCompanionRedactor.isValidEVMAddress) ?? false }) else { throw .invalidWalletMetadata }
        guard (try? CloakCompanionRedactor.validatedEncodedData(bundle)) != nil else { throw .forbiddenPlaintextDetected }
    }
}

public struct CloakRemoteChatHistoryMessage: Codable, Equatable, Sendable {
    public let role: String, text: String
}

public struct CloakRemoteChatTurnRequest: Codable, Equatable, Sendable {
    public let turnID: UUID, threadID: UUID, prompt: String, history: [CloakRemoteChatHistoryMessage]?, model: String?, sharedFolderIDs: [String]?, maxTokens: Int?
    public init(turnID: UUID = UUID(), threadID: UUID? = nil, prompt: String, history: [CloakRemoteChatHistoryMessage]? = nil,
                model: String? = nil, sharedFolderIDs: [String]? = nil, maxTokens: Int? = nil) {
        self.turnID = turnID; self.threadID = threadID ?? turnID; self.prompt = prompt
        self.history = history; self.model = model; self.sharedFolderIDs = sharedFolderIDs; self.maxTokens = maxTokens
    }
}

public struct CloakRemoteChatTurnResponse: Codable, Equatable, Sendable {
    public let turnID: UUID, threadID: UUID, answer: String, model: String, route: String
    public let securityProfile: SecurityProfile, groundedFolderNames: [String], latencyMs: Int64, completedAt: String
    public init(turnID: UUID, threadID: UUID, answer: String, model: String, route: String = "cloak_mac_local",
                securityProfile: SecurityProfile, groundedFolderNames: [String], latencyMs: Int64, completedAt: String) {
        self.turnID = turnID; self.threadID = threadID; self.answer = answer; self.model = model; self.route = route
        self.securityProfile = securityProfile; self.groundedFolderNames = groundedFolderNames; self.latencyMs = latencyMs; self.completedAt = completedAt
    }
}

public enum CloakRemoteChatPolicy {
    public static func authorizeFolders(requestedIDs: [String], sharedIDs: [String], approvedFolders: [PhoneScreenshotFolder]) -> [PhoneScreenshotFolder]? {
        let sharedSet = Set(sharedIDs); var resolved: [PhoneScreenshotFolder] = []
        for id in requestedIDs {
            guard sharedSet.contains(id), let folder = approvedFolders.first(where: { $0.id == id }) else { return nil }
            resolved.append(folder)
        }
        return resolved
    }
}

// MARK: - Remote Desktop Control & Idle Earn (Cloak Incognito Pause, Darkbloom/Antseed, Emergency Lock)

public struct CloakEarnProviderStatus: Codable, Equatable, Sendable {
    public let id, name, status: String; public let canControl: Bool; public let activeModel: String?; public let pausedByQoS: Bool
    public let requestsServed: Int; public let earnedMicroUSD: UInt64?; public let formattedEarnedUSD: String?; public let settlement, detail: String

    public init(id: String, name: String, status: String, canControl: Bool, activeModel: String? = nil, pausedByQoS: Bool = false,
                requestsServed: Int = 0, earnedMicroUSD: UInt64? = nil, formattedEarnedUSD: String? = nil, settlement: String, detail: String) {
        self.id = id; self.name = name; self.status = status; self.canControl = canControl; self.activeModel = activeModel; self.pausedByQoS = pausedByQoS
        self.requestsServed = requestsServed; self.earnedMicroUSD = earnedMicroUSD; self.formattedEarnedUSD = formattedEarnedUSD; self.settlement = settlement; self.detail = detail
    }
}

public struct CloakEarnStatus: Codable, Equatable, Sendable {
    public let providers: [CloakEarnProviderStatus]
    public init(providers: [CloakEarnProviderStatus]) { self.providers = providers }
}

public struct CloakTaskmarketTask: Codable, Equatable, Sendable {
    public let id, title: String; public let requester: String?; public let status: String; public let rewardMicroUSD: UInt64; public let formattedRewardUSD: String
    public let progress: Double?; public let canCancel, canAccept: Bool; public let createdAt: String; public let expiresAt, txHash: String?; public let detail: String
    public let pendingApprovalId, opKind: String?
}

public struct CloakTaskmarketStatus: Codable, Equatable, Sendable {
    public let status: String; public let canControl, workerEnabled, autoAccept, pausedByQoS: Bool
    public let activeTaskCount, queuedTaskCount, completedTaskCount: Int
    public let totalEarnedMicroUSD: UInt64; public let formattedEarnedUSD: String
    public let pendingEscrowMicroUSD: UInt64; public let formattedPendingUSD, settlement: String
    public let activeModel: String?; public let detail: String; public let activeTasks: [CloakTaskmarketTask]
}

public struct CloakTaskmarketTasksPage: Codable, Equatable, Sendable {
    public let tasks: [CloakTaskmarketTask]; public let nextCursor: String?
    public init(tasks: [CloakTaskmarketTask], nextCursor: String?) { self.tasks = tasks; self.nextCursor = nextCursor }
}

public struct CloakCompanionControlStatus: Codable, Equatable, Sendable {
    public let version: Int
    public let platform: CloakDesktopPlatform
    public let deviceName: String
    public let securityProfile: SecurityProfile
    public let appsPaused: Bool
    public let connectedAppCount: Int
    public let earn: CloakEarnStatus
    public let taskmarket: CloakTaskmarketStatus?
    public let capabilities: [String]?
    public let updatedAt: String

    public init(
        version: Int = 1,
        platform: CloakDesktopPlatform = .macos,
        deviceName: String,
        securityProfile: SecurityProfile,
        appsPaused: Bool,
        connectedAppCount: Int,
        earn: CloakEarnStatus,
        taskmarket: CloakTaskmarketStatus? = nil,
        capabilities: [String]? = nil,
        updatedAt: String
    ) {
        self.version = version
        self.platform = platform
        self.deviceName = deviceName
        self.securityProfile = securityProfile
        self.appsPaused = appsPaused
        self.connectedAppCount = connectedAppCount
        self.earn = earn
        self.taskmarket = taskmarket
        self.capabilities = capabilities
        self.updatedAt = updatedAt
    }
}

public struct CloakControlAppsRequest: Codable, Equatable, Sendable { public let paused: Bool; public init(paused: Bool) { self.paused = paused } }
public struct CloakControlEarnRequest: Codable, Equatable, Sendable { public let provider, action: String; public init(provider: String, action: String) { self.provider = provider; self.action = action } }
public struct CloakControlSecurityProfileRequest: Codable, Equatable, Sendable { public let securityProfile: String; public init(securityProfile: String) { self.securityProfile = securityProfile } }
public struct CloakControlTaskmarketRequest: Codable, Equatable, Sendable { public let action: String?; public let autoAccept: Bool?; public init(action: String? = nil, autoAccept: Bool? = nil) { self.action = action; self.autoAccept = autoAccept } }
public struct CloakControlTaskmarketTaskActionRequest: Codable, Equatable, Sendable { public let taskId, action: String; public init(taskId: String, action: String) { self.taskId = taskId; self.action = action } }
public struct CloakControlTaskmarketTasksRequest: Codable, Equatable, Sendable { public let limit: Int; public let cursor: String?; public init(limit: Int = 25, cursor: String? = nil) { self.limit = limit; self.cursor = cursor } }
public struct CloakControlRejection: Error, Equatable, Sendable { public let code: Int; public let error, message: String; public init(code: Int, error: String, message: String) { self.code = code; self.error = error; self.message = message } }
