import CryptoKit
import Darwin
import Foundation
import os

// MARK: - Zero-Config Discovery Constants & Metadata

public enum CloakBonjourConstants {
    public static let serviceType = "_cloak-handoff._tcp."
    public static let domain = "local."
    public static let defaultPort: UInt16 = 17654
    public static let protocolVersion = 2
    public static let capabilities = "wallets,approvals,guardian,chat,screenshots,transfers"
}

public struct CloakBonjourMetadata: Equatable, Sendable {
    public let version: Int
    public let proto: String
    public let deviceName: String
    public let fingerprint: String
    public let tailscaleOrigin: String?
    public let capabilities: [String]

    public init(
        version: Int = CloakBonjourConstants.protocolVersion,
        proto: String = "cloak-handoff",
        deviceName: String,
        fingerprint: String,
        tailscaleOrigin: String? = nil,
        capabilities: [String] = CloakBonjourConstants.capabilities.split(separator: ",").map(String.init)
    ) {
        self.version = version
        self.proto = proto
        self.deviceName = deviceName
        self.fingerprint = fingerprint
        self.tailscaleOrigin = tailscaleOrigin
        self.capabilities = capabilities
    }

    public func txtRecordDictionary() -> [String: Data] {
        var dict: [String: Data] = [
            "v": Data("\(version)".utf8),
            "proto": Data(proto.utf8),
            "device": Data(String(deviceName.prefix(64)).utf8),
            "fp": Data(fingerprint.utf8),
            "caps": Data(capabilities.joined(separator: ",").utf8),
        ]
        if let ts = tailscaleOrigin, CloakPairingPayload.isValidTailscaleOrigin(ts) {
            dict["ts"] = Data(ts.utf8)
        }
        return dict
    }

    public init?(txtRecord: [String: Data]) {
        guard let vData = txtRecord["v"], let vStr = String(data: vData, encoding: .utf8), let v = Int(vStr),
              let pData = txtRecord["proto"], let proto = String(data: pData, encoding: .utf8), proto == "cloak-handoff",
              let dData = txtRecord["device"], let device = String(data: dData, encoding: .utf8), !device.isEmpty,
              let fpData = txtRecord["fp"], let fp = String(data: fpData, encoding: .utf8),
              CloakPairingPayload.isValidFingerprint(fp)
        else {
            return nil
        }
        let ts: String? = txtRecord["ts"].flatMap { String(data: $0, encoding: .utf8) }.flatMap {
            CloakPairingPayload.isValidTailscaleOrigin($0) ? $0 : nil
        }
        let capsStr = txtRecord["caps"].flatMap { String(data: $0, encoding: .utf8) } ?? ""
        let caps = capsStr.split(separator: ",").map(String.init).filter { !$0.isEmpty }
        self.init(version: v, proto: proto, deviceName: device, fingerprint: fp, tailscaleOrigin: ts, capabilities: caps)
    }
}

// MARK: - Pairing QR Payload (LAN + Tailscale Failover)

public struct CloakPairingPayload: Equatable, Sendable {
    public let version: Int
    public let invite: String
    public let lanOrigin: URL?
    public let tailscaleOrigin: URL?
    public let bonjourServiceName: String?
    public let deviceName: String?
    public let fingerprint: String?

    public enum ParseError: LocalizedError, Equatable, Sendable {
        case unsupportedFormat
        case missingInvite
        case missingEndpoint
        case invalidLANOrigin
        case invalidTailscaleOrigin
        case invalidFingerprint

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
        version: Int = CloakBonjourConstants.protocolVersion,
        invite: String,
        lanOrigin: URL? = nil,
        tailscaleOrigin: URL? = nil,
        bonjourServiceName: String? = nil,
        deviceName: String? = nil,
        fingerprint: String? = nil
    ) throws(ParseError) {
        guard !invite.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw .missingInvite
        }
        if let lan = lanOrigin {
            guard Self.isValidLANOrigin(lan.absoluteString) else { throw .invalidLANOrigin }
        }
        if let ts = tailscaleOrigin {
            guard Self.isValidTailscaleOrigin(ts.absoluteString) else { throw .invalidTailscaleOrigin }
        }
        guard lanOrigin != nil || tailscaleOrigin != nil else {
            throw .missingEndpoint
        }
        if let fp = fingerprint {
            guard Self.isValidFingerprint(fp) else { throw .invalidFingerprint }
        }
        self.version = version
        self.invite = invite
        self.lanOrigin = lanOrigin
        self.tailscaleOrigin = tailscaleOrigin
        self.bonjourServiceName = bonjourServiceName
        self.deviceName = deviceName
        self.fingerprint = fingerprint
    }

    /// Parses either a `regentsmobile://cloak-pair?...` URL or a v2 JSON pairing object.
    public static func parse(_ raw: String) throws(ParseError) -> CloakPairingPayload {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("{") {
            return try parseJSON(trimmed)
        }
        return try parseURL(trimmed)
    }

    public static func parseURL(_ raw: String) throws(ParseError) -> CloakPairingPayload {
        guard let comps = URLComponents(string: raw),
              comps.scheme?.lowercased() == "regentsmobile",
              comps.host?.lowercased() == "cloak-pair"
        else {
            throw .unsupportedFormat
        }
        var params: [String: String] = [:]
        for item in comps.queryItems ?? [] {
            if let value = item.value {
                params[item.name] = value
            }
        }
        guard let invite = params["invite"], !invite.isEmpty else { throw .missingInvite }
        let version = params["v"].flatMap(Int.init) ?? 1
        let lanURL: URL?
        if let rawLAN = params["lan"], !rawLAN.isEmpty {
            guard isValidLANOrigin(rawLAN), let parsed = URL(string: rawLAN) else { throw .invalidLANOrigin }
            lanURL = parsed
        } else {
            lanURL = nil
        }
        let tsURL: URL?
        if let rawServer = params["server"], !rawServer.isEmpty {
            guard isValidTailscaleOrigin(rawServer), let parsed = URL(string: rawServer) else { throw .invalidTailscaleOrigin }
            tsURL = parsed
        } else {
            tsURL = nil
        }
        return try CloakPairingPayload(
            version: version,
            invite: invite,
            lanOrigin: lanURL,
            tailscaleOrigin: tsURL,
            bonjourServiceName: params["bonjour"],
            deviceName: params["name"],
            fingerprint: params["fp"]
        )
    }

    private struct JSONPayload: Decodable {
        let v: Int?
        let type: String?
        let invite: String?
        let lan: String?
        let server: String?
        let bonjour: String?
        let name: String?
        let fp: String?
    }

    public static func parseJSON(_ raw: String) throws(ParseError) -> CloakPairingPayload {
        guard let data = raw.data(using: .utf8),
              let decoded = try? JSONDecoder().decode(JSONPayload.self, from: data),
              decoded.type == "cloak-pair"
        else {
            throw .unsupportedFormat
        }
        guard let invite = decoded.invite, !invite.isEmpty else { throw .missingInvite }
        let lanURL: URL?
        if let rawLAN = decoded.lan, !rawLAN.isEmpty {
            guard isValidLANOrigin(rawLAN), let parsed = URL(string: rawLAN) else { throw .invalidLANOrigin }
            lanURL = parsed
        } else {
            lanURL = nil
        }
        let tsURL: URL?
        if let rawServer = decoded.server, !rawServer.isEmpty {
            guard isValidTailscaleOrigin(rawServer), let parsed = URL(string: rawServer) else { throw .invalidTailscaleOrigin }
            tsURL = parsed
        } else {
            tsURL = nil
        }
        return try CloakPairingPayload(
            version: decoded.v ?? CloakBonjourConstants.protocolVersion,
            invite: invite,
            lanOrigin: lanURL,
            tailscaleOrigin: tsURL,
            bonjourServiceName: decoded.bonjour,
            deviceName: decoded.name,
            fingerprint: decoded.fp
        )
    }

    public func pairingURL() -> URL {
        var comps = URLComponents()
        comps.scheme = "regentsmobile"
        comps.host = "cloak-pair"
        var items: [URLQueryItem] = [
            URLQueryItem(name: "v", value: "\(version)"),
            URLQueryItem(name: "invite", value: invite),
        ]
        if let lan = lanOrigin?.absoluteString {
            items.append(URLQueryItem(name: "lan", value: lan.trimmingCharacters(in: CharacterSet(charactersIn: "/"))))
        }
        if let ts = tailscaleOrigin?.absoluteString {
            items.append(URLQueryItem(name: "server", value: ts.trimmingCharacters(in: CharacterSet(charactersIn: "/"))))
        }
        if let bonjour = bonjourServiceName, !bonjour.isEmpty {
            items.append(URLQueryItem(name: "bonjour", value: bonjour))
        }
        if let name = deviceName, !name.isEmpty {
            items.append(URLQueryItem(name: "name", value: name))
        }
        if let fp = fingerprint, !fp.isEmpty {
            items.append(URLQueryItem(name: "fp", value: fp))
        }
        comps.queryItems = items
        return comps.url!
    }

    public static func isValidTailscaleOrigin(_ raw: String) -> Bool {
        guard raw.count <= 512,
              let comps = URLComponents(string: raw),
              comps.scheme?.lowercased() == "https",
              let host = comps.host?.lowercased(),
              host.hasSuffix(".ts.net"),
              host.count > ".ts.net".count,
              comps.user == nil, comps.password == nil,
              ["", "/"].contains(comps.path),
              comps.query == nil, comps.fragment == nil
        else { return false }
        return true
    }

    public static func isValidLANOrigin(_ raw: String) -> Bool {
        guard raw.count <= 256,
              let comps = URLComponents(string: raw),
              let scheme = comps.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              let host = comps.host?.lowercased(), !host.isEmpty,
              comps.user == nil, comps.password == nil,
              ["", "/"].contains(comps.path),
              comps.query == nil, comps.fragment == nil
        else { return false }
        if host.hasSuffix(".local"), host.count > ".local".count {
            return true
        }
        return isPrivateIPv4(host)
    }

    public static func isPrivateIPv4(_ host: String) -> Bool {
        let octets = host.split(separator: ".").compactMap { UInt8($0) }
        guard octets.count == 4 else { return false }
        let (a, b) = (octets[0], octets[1])
        if a == 10 { return true }
        if a == 172 && (16...31).contains(b) { return true }
        if a == 192 && b == 168 { return true }
        if a == 169 && b == 254 { return true }
        if a == 127 { return true }
        return false
    }

    public static func isValidFingerprint(_ fp: String) -> Bool {
        fp.count == 16 && fp.unicodeScalars.allSatisfy {
            ("0"..."9").contains($0) || ("a"..."f").contains($0)
        }
    }
}

// MARK: - Network Address & Fingerprint Detection

public enum CloakCompanionNetworkDetector {
    /// Derives a non-secret 16-hex-char public instance fingerprint from the handoff storage key.
    public static func companionFingerprint(from key: SymmetricKey) -> String {
        let derived = HKDF<SHA256>.deriveKey(
            inputKeyMaterial: key,
            info: Data("cloak-companion-public-fp-v1".utf8),
            outputByteCount: 8
        )
        return derived.withUnsafeBytes { bytes in
            bytes.map { String(format: "%02x", $0) }.joined()
        }
    }

    /// Detects this Mac's primary RFC1918 LAN IPv4 address (preferring en0/en1, skipping loopback/utun/awdl).
    public static func detectPrimaryLANIPv4() -> String? {
        var ifaddr: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&ifaddr) == 0, let firstAddr = ifaddr else { return nil }
        defer { freeifaddrs(ifaddr) }

        var preferred: String?
        var fallback: String?

        var ptr: UnsafeMutablePointer<ifaddrs>? = firstAddr
        while let current = ptr {
            defer { ptr = current.pointee.ifa_next }
            let flags = Int32(current.pointee.ifa_flags)
            guard (flags & IFF_UP) != 0, (flags & IFF_RUNNING) != 0, (flags & IFF_LOOPBACK) == 0 else { continue }
            guard let sa = current.pointee.ifa_addr, sa.pointee.sa_family == UInt8(AF_INET) else { continue }
            let name = String(cString: current.pointee.ifa_name)
            if name.hasPrefix("utun") || name.hasPrefix("awdl") || name.hasPrefix("llw") || name.hasPrefix("bridge") {
                continue
            }
            var hostBuffer = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            let result = getnameinfo(
                sa,
                socklen_t(sa.pointee.sa_len),
                &hostBuffer,
                socklen_t(hostBuffer.count),
                nil,
                0,
                NI_NUMERICHOST
            )
            guard result == 0 else { continue }
            let ip = String(decoding: hostBuffer.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self)
            guard CloakPairingPayload.isPrivateIPv4(ip), !ip.hasPrefix("127."), !ip.hasPrefix("169.254.") else { continue }
            if name == "en0" || name == "en1" {
                preferred = ip
                break
            } else if fallback == nil {
                fallback = ip
            }
        }
        return preferred ?? fallback
    }

    public static func lanOrigin(port: UInt16 = CloakBonjourConstants.defaultPort) -> String? {
        guard let ip = detectPrimaryLANIPv4() else { return nil }
        return "http://\(ip):\(port)"
    }
}

// MARK: - Bonjour LAN Advertiser (_cloak-handoff._tcp)

/// Publishes Cloak Mac's handoff listener via mDNS/Bonjour (`_cloak-handoff._tcp.`)
/// so a paired iPhone on the same Wi-Fi discovers it with zero manual IP entry.
@MainActor
public final class CloakBonjourAdvertiser: NSObject, NetServiceDelegate {
    private let logger = Logger(subsystem: "sh.regents.cloak.companion", category: "bonjour")
    private var service: NetService?
    public private(set) var isAdvertising = false
    public private(set) var publishedServiceName: String?
    public private(set) var lastError: String?

    public override init() {
        super.init()
    }

    public func start(
        serviceName: String,
        port: UInt16 = CloakBonjourConstants.defaultPort,
        fingerprint: String,
        tailscaleOrigin: String? = nil
    ) {
        stop()
        let sanitizedName = String(serviceName.trimmingCharacters(in: .whitespacesAndNewlines).prefix(63))
        let name = sanitizedName.isEmpty ? "Cloak on Mac" : sanitizedName
        let svc = NetService(
            domain: CloakBonjourConstants.domain,
            type: CloakBonjourConstants.serviceType,
            name: name,
            port: Int32(port)
        )
        let metadata = CloakBonjourMetadata(
            deviceName: name,
            fingerprint: fingerprint,
            tailscaleOrigin: tailscaleOrigin
        )
        svc.setTXTRecord(NetService.data(fromTXTRecord: metadata.txtRecordDictionary()))
        svc.delegate = self
        svc.publish()
        service = svc
        publishedServiceName = name
        isAdvertising = true
        lastError = nil
        logger.notice("advertising Bonjour service _cloak-handoff._tcp on port \(port, privacy: .public)")
    }

    public func updateTailscaleOrigin(_ tailscaleOrigin: String?, deviceName: String, fingerprint: String) {
        guard let service else { return }
        let metadata = CloakBonjourMetadata(
            deviceName: deviceName,
            fingerprint: fingerprint,
            tailscaleOrigin: tailscaleOrigin
        )
        service.setTXTRecord(NetService.data(fromTXTRecord: metadata.txtRecordDictionary()))
    }

    public func stop() {
        service?.stop()
        service?.delegate = nil
        service = nil
        isAdvertising = false
    }

    public nonisolated func netServiceDidPublish(_ sender: NetService) {
        let name = sender.name
        Task { @MainActor [weak self] in
            self?.publishedServiceName = name
            self?.isAdvertising = true
            self?.lastError = nil
        }
    }

    public nonisolated func netService(_ sender: NetService, didNotPublish errorDict: [String: NSNumber]) {
        let code = errorDict[NetService.errorCode]?.intValue ?? -1
        Task { @MainActor [weak self] in
            self?.isAdvertising = false
            self?.lastError = "Bonjour publish error (\(code))"
        }
    }
}

// MARK: - Cryptographic Response Signature (X-Cloak-Signature)

public enum CloakCompanionSignature {
    public static func sha256Hex(_ string: String) -> String {
        let digest = SHA256.hash(data: Data(string.utf8))
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    public static func sign(body: Data, deviceHashHex: String) -> String {
        let keyData = SHA256.hash(data: Data(("cloak-companion-sig-v1:" + deviceHashHex).utf8))
        let key = SymmetricKey(data: Data(keyData))
        let mac = HMAC<SHA256>.authenticationCode(for: body, using: key)
        let hex = mac.map { String(format: "%02x", $0) }.joined()
        return "hmac-sha256=\(hex)"
    }

    public static func verify(header: String, body: Data, bearerToken: String) -> Bool {
        let deviceHash = sha256Hex(bearerToken)
        let expected = sign(body: body, deviceHashHex: deviceHash)
        guard expected.utf8.count == header.utf8.count else { return false }
        var diff: UInt8 = 0
        for (a, b) in zip(expected.utf8, header.utf8) {
            diff |= a ^ b
        }
        return diff == 0
    }
}

// MARK: - Deliverable 2: Signed, Read-Only Local Wallets Summary

public struct CloakCompanionWalletsSummary: Codable, Equatable, Sendable {
    public enum WalletStatus: String, Codable, Sendable {
        case ready, low, notCreated = "not_created", checking, error, disabled
    }

    public enum ArcStatus: String, Codable, Sendable {
        case idle, bridging, pendingAttestation = "pending_attestation", notCreated = "not_created", disabled
    }

    public enum ShieldedStatus: String, Codable, Sendable {
        case ready, locked, notConfigured = "not_configured", disabled
    }

    public enum TorPosture: String, Codable, Sendable {
        case offline, bootstrapping, connected, direct
    }

    public enum BillingMode: String, Codable, Sendable {
        case wallet
        case apiKey = "api_key"
    }

    public struct Boundless: Codable, Equatable, Sendable {
        public let status: WalletStatus
        public let chainID: UInt64
        public let network: String
        public let asset: String
        public let depositAddress: String?
        public let walletBalanceMicroUSD: UInt64
        public let activeDepositMicroUSD: UInt64
        public let totalMicroUSD: UInt64
        public let canRefill: Bool

        public init(
            status: WalletStatus,
            chainID: UInt64 = 4217,
            network: String = "Tempo",
            asset: String = "USDC.e",
            depositAddress: String?,
            walletBalanceMicroUSD: UInt64,
            activeDepositMicroUSD: UInt64,
            totalMicroUSD: UInt64,
            canRefill: Bool
        ) {
            self.status = status
            self.chainID = chainID
            self.network = network
            self.asset = asset
            self.depositAddress = depositAddress
            self.walletBalanceMicroUSD = walletBalanceMicroUSD
            self.activeDepositMicroUSD = activeDepositMicroUSD
            self.totalMicroUSD = totalMicroUSD
            self.canRefill = canRefill
        }
    }

    public struct Surplus: Codable, Equatable, Sendable {
        public let status: WalletStatus
        public let billingMode: BillingMode
        public let chainID: UInt64
        public let network: String
        public let asset: String
        public let depositAddress: String?
        public let walletBalanceMicroUSD: UInt64
        public let apiCreditMicroUSD: UInt64
        public let totalMicroUSD: UInt64
        public let canRefill: Bool

        public init(
            status: WalletStatus,
            billingMode: BillingMode,
            chainID: UInt64 = 8453,
            network: String = "Base",
            asset: String = "USDC",
            depositAddress: String?,
            walletBalanceMicroUSD: UInt64,
            apiCreditMicroUSD: UInt64,
            totalMicroUSD: UInt64,
            canRefill: Bool
        ) {
            self.status = status
            self.billingMode = billingMode
            self.chainID = chainID
            self.network = network
            self.asset = asset
            self.depositAddress = depositAddress
            self.walletBalanceMicroUSD = walletBalanceMicroUSD
            self.apiCreditMicroUSD = apiCreditMicroUSD
            self.totalMicroUSD = totalMicroUSD
            self.canRefill = canRefill
        }
    }

    public struct Venice: Codable, Equatable, Sendable {
        public let status: WalletStatus
        public let billingMode: BillingMode
        public let chainID: UInt64
        public let network: String
        public let asset: String
        public let depositAddress: String?
        public let walletBalanceMicroUSD: UInt64
        public let usdCreditMicroUSD: UInt64
        public let diemCreditMicroUSD: UInt64
        public let totalMicroUSD: UInt64
        public let canRefill: Bool

        public init(
            status: WalletStatus,
            billingMode: BillingMode,
            chainID: UInt64 = 8453,
            network: String = "Base",
            asset: String = "USDC",
            depositAddress: String?,
            walletBalanceMicroUSD: UInt64,
            usdCreditMicroUSD: UInt64,
            diemCreditMicroUSD: UInt64,
            totalMicroUSD: UInt64,
            canRefill: Bool
        ) {
            self.status = status
            self.billingMode = billingMode
            self.chainID = chainID
            self.network = network
            self.asset = asset
            self.depositAddress = depositAddress
            self.walletBalanceMicroUSD = walletBalanceMicroUSD
            self.usdCreditMicroUSD = usdCreditMicroUSD
            self.diemCreditMicroUSD = diemCreditMicroUSD
            self.totalMicroUSD = totalMicroUSD
            self.canRefill = canRefill
        }
    }

    public struct Arc: Codable, Equatable, Sendable {
        public let status: ArcStatus
        public let chainID: UInt64
        public let network: String
        public let asset: String
        public let depositAddress: String?
        public let erc20BalanceMicroUSD: UInt64
        public let gatewayBalanceMicroUSD: UInt64
        public let totalMicroUSD: UInt64
        public let pendingCCTPBurns: Int
        public let bridgeAvailable: Bool
        public let canRefill: Bool

        public init(
            status: ArcStatus,
            chainID: UInt64 = 5042,
            network: String = "Arc",
            asset: String = "USDC",
            depositAddress: String?,
            erc20BalanceMicroUSD: UInt64,
            gatewayBalanceMicroUSD: UInt64,
            totalMicroUSD: UInt64,
            pendingCCTPBurns: Int,
            bridgeAvailable: Bool,
            canRefill: Bool
        ) {
            self.status = status
            self.chainID = chainID
            self.network = network
            self.asset = asset
            self.depositAddress = depositAddress
            self.erc20BalanceMicroUSD = erc20BalanceMicroUSD
            self.gatewayBalanceMicroUSD = gatewayBalanceMicroUSD
            self.totalMicroUSD = totalMicroUSD
            self.pendingCCTPBurns = pendingCCTPBurns
            self.bridgeAvailable = bridgeAvailable
            self.canRefill = canRefill
        }
    }

    public struct Shielded: Codable, Equatable, Sendable {
        public let status: ShieldedStatus
        public let network: String
        public let chainID: UInt64
        public let torPosture: TorPosture
        public let noteCount: Int
        public let shieldedBalanceText: String?
        public let isAvailable: Bool

        public init(
            status: ShieldedStatus,
            network: String = "Ethereum",
            chainID: UInt64 = 1,
            torPosture: TorPosture = .offline,
            noteCount: Int = 0,
            shieldedBalanceText: String? = nil,
            isAvailable: Bool = false
        ) {
            self.status = status
            self.network = network
            self.chainID = chainID
            self.torPosture = torPosture
            self.noteCount = noteCount
            self.shieldedBalanceText = shieldedBalanceText
            self.isAvailable = isAvailable
        }
    }

    public let version: Int
    public let generatedAt: String
    public let deviceName: String
    public let securityProfile: SecurityProfile
    public let totalSpendableMicroUSD: UInt64
    public let formattedTotalUSD: String
    public let isLowBalance: Bool
    public let boundless: Boundless
    public let surplus: Surplus
    public let venice: Venice
    public let arc: Arc
    public let shielded: Shielded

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
        shielded: Shielded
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
    }
}

public enum CloakCompanionRedactor {
    public enum RedactionError: LocalizedError, Equatable, Sendable {
        case invalidDepositAddress(String)
        case forbiddenSecretOrPathDetected
        case securityProfileViolation

        public var errorDescription: String? {
            switch self {
            case .invalidDepositAddress(let rail): "Invalid EVM deposit address for \(rail)."
            case .forbiddenSecretOrPathDetected: "Refused to export payload containing potential key material or local paths."
            case .securityProfileViolation: "Cloud wallet data is disallowed under the current security profile."
            }
        }
    }

    private static let forbiddenSubstrings = [
        "/users/", "/library/", "/volumes/", "/private/var/", "file://",
        "privatekeyhex", "private_key", "seedphrase", "seed_phrase",
        "mnemonic", "nsec1", "xprv", "\"sk-", "\"inf_", "\"vk-",
    ]

    public static func isValidEVMAddress(_ raw: String) -> Bool {
        guard raw.count == 42, raw.hasPrefix("0x") else { return false }
        return raw.dropFirst(2).unicodeScalars.allSatisfy {
            ("0"..."9").contains($0) || ("a"..."f").contains($0) || ("A"..."F").contains($0)
        }
    }

    public static func containsForbiddenLeak(_ text: String) -> Bool {
        let lower = text.replacingOccurrences(of: "\\/", with: "/").lowercased()
        if forbiddenSubstrings.contains(where: { lower.contains($0) }) {
            return true
        }
        if lower.contains("~/") {
            return true
        }
        // Detect any 32-byte 0x-prefixed hex string (66 chars) that could be a private key.
        return text.contains(/0x[0-9a-fA-F]{64}/)
    }

    public static func validatedSummaryData(_ summary: CloakCompanionWalletsSummary) throws(RedactionError) -> Data {
        for (rail, addr) in [
            ("boundless", summary.boundless.depositAddress),
            ("surplus", summary.surplus.depositAddress),
            ("venice", summary.venice.depositAddress),
            ("arc", summary.arc.depositAddress),
        ] {
            if let addr, !isValidEVMAddress(addr) {
                throw .invalidDepositAddress(rail)
            }
        }

        if summary.securityProfile == .localOnly || summary.securityProfile == .anonCloud {
            let cloudLeaked =
                summary.boundless.status != .disabled || summary.boundless.depositAddress != nil || summary.boundless.totalMicroUSD != 0
                || summary.surplus.status != .disabled || summary.surplus.depositAddress != nil || summary.surplus.totalMicroUSD != 0
                || summary.venice.status != .disabled || summary.venice.depositAddress != nil || summary.venice.totalMicroUSD != 0
                || summary.arc.status != .disabled || summary.arc.depositAddress != nil || summary.arc.totalMicroUSD != 0
            if cloudLeaked {
                throw .securityProfileViolation
            }
        }

        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(summary),
              let jsonText = String(data: data, encoding: .utf8),
              !containsForbiddenLeak(jsonText)
        else {
            throw .forbiddenSecretOrPathDetected
        }
        return data
    }
}

// MARK: - Deliverable 3A: Remote Face ID Co-Sign Approvals

public enum CloakRemoteApprovalKind: String, Codable, CaseIterable, Sendable {
    case arcBridge = "arc_bridge"
    case shieldedWithdrawal = "shielded_withdrawal"
    case spendCapOverride = "spend_cap_override"
    case walletTransfer = "wallet_transfer"
}

public enum CloakRemoteApprovalStatus: String, Codable, CaseIterable, Sendable {
    case pending, approved, rejected, expired, cancelled
}

public struct CloakRemoteApprovalCreateInput: Codable, Equatable, Sendable {
    public let id: UUID
    public let kind: CloakRemoteApprovalKind
    public let title: String
    public let summary: String
    public let amountMicroUSD: UInt64
    public let formattedAmount: String
    public let sourceRail: String
    public let destinationRail: String
    public let destinationAddress: String?
    public let reason: String
    public let ttlSeconds: Int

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
        ttlSeconds: Int = 300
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
    }
}

public struct CloakRemoteApprovalRequest: Codable, Identifiable, Equatable, Sendable {
    public let id: UUID
    public let kind: CloakRemoteApprovalKind
    public let title: String
    public let summary: String
    public let amountMicroUSD: UInt64
    public let formattedAmount: String
    public let sourceRail: String
    public let destinationRail: String
    public let destinationAddress: String?
    public let reason: String
    public let deviceName: String
    public let status: CloakRemoteApprovalStatus
    public let createdAt: String
    public let expiresAt: String
    public let challengeNonce: String
    public let decidedAt: String?
    public let decidedByDevice: String?
    public let biometricVerified: Bool?
    public let signature: String?
    public let note: String?
}

public struct CloakRemoteApprovalPolicy: Equatable, Sendable {
    public let dailyAutoApproveCapMicroUSD: UInt64
    public let largeArcBridgeThresholdMicroUSD: UInt64

    public init(
        dailyAutoApproveCapMicroUSD: UInt64 = 50_000_000,
        largeArcBridgeThresholdMicroUSD: UInt64 = 25_000_000
    ) {
        self.dailyAutoApproveCapMicroUSD = dailyAutoApproveCapMicroUSD
        self.largeArcBridgeThresholdMicroUSD = largeArcBridgeThresholdMicroUSD
    }

    public enum Decision: Equatable, Sendable {
        case autoApprove
        case requireRemoteFaceID(reason: String)
        case requireLocalConfirmation(reason: String)
    }

    public func evaluate(
        kind: CloakRemoteApprovalKind,
        amountMicroUSD: UInt64,
        spentTodayMicroUSD: UInt64,
        isPhonePaired: Bool
    ) -> Decision {
        let reason: String? = switch kind {
        case .shieldedWithdrawal:
            "Shielded wallet withdrawals require biometric co-sign."
        case .arcBridge where amountMicroUSD >= largeArcBridgeThresholdMicroUSD:
            "Large Arc cross-rail bridge exceeds \(UnifiedBalanceSummary.formatUSD(largeArcBridgeThresholdMicroUSD)) threshold."
        case .spendCapOverride:
            "Spend exceeds daily auto-approve cap (\(UnifiedBalanceSummary.formatUSD(dailyAutoApproveCapMicroUSD)))."
        case .arcBridge, .walletTransfer:
            {
                let (projected, overflow) = spentTodayMicroUSD.addingReportingOverflow(amountMicroUSD)
                if overflow || projected > dailyAutoApproveCapMicroUSD {
                    return "Exceeds Mac daily auto-approve cap (\(UnifiedBalanceSummary.formatUSD(dailyAutoApproveCapMicroUSD)))."
                }
                return nil
            }()
        }
        guard let reason else { return .autoApprove }
        return isPhonePaired ? .requireRemoteFaceID(reason: reason) : .requireLocalConfirmation(reason: reason)
    }
}

// MARK: - Deliverable 3B: .cloakvault Guardian Recovery Protocol

public struct CloakGuardianBundle: Codable, Equatable, Sendable {
    public let schemaVersion: Int
    public let bundleID: UUID
    public let deviceName: String
    public let createdAt: String
    public let walletKinds: [WalletRecoveryVault.WalletKind]
    public let walletAddresses: [String: String]
    public let envelopeSHA256: String
    public let envelope: WalletRecoveryVault.Envelope

    public init(
        schemaVersion: Int = 1,
        bundleID: UUID = UUID(),
        deviceName: String,
        createdAt: String,
        walletKinds: [WalletRecoveryVault.WalletKind],
        walletAddresses: [String: String],
        envelopeSHA256: String,
        envelope: WalletRecoveryVault.Envelope
    ) {
        self.schemaVersion = schemaVersion
        self.bundleID = bundleID
        self.deviceName = deviceName
        self.createdAt = createdAt
        self.walletKinds = walletKinds
        self.walletAddresses = walletAddresses
        self.envelopeSHA256 = envelopeSHA256
        self.envelope = envelope
    }
}

public enum CloakGuardianBuilder {
    public enum GuardianError: LocalizedError, Equatable, Sendable {
        case invalidVaultEnvelope
        case invalidWalletMetadata
        case weakKDFParameters
        case checksumMismatch
        case forbiddenPlaintextDetected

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
        let canonical = "\(envelope.format)|\(envelope.version)|\(envelope.kdf)|\(envelope.rounds)|\(envelope.saltBase64)|\(envelope.ciphertextBase64)"
        let digest = SHA256.hash(data: Data(canonical.utf8))
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    /// Packages an already-encrypted `.cloakvault` file into a versioned iPhone Guardian bundle.
    /// Never accepts or handles plaintext private keys.
    public static func build(
        fromEncryptedVaultData vaultData: Data,
        walletAddresses: [WalletRecoveryVault.WalletKind: String],
        deviceName: String,
        bundleID: UUID = UUID(),
        createdAt: Date = .now
    ) throws(GuardianError) -> CloakGuardianBundle {
        guard let envelope = try? JSONDecoder().decode(WalletRecoveryVault.Envelope.self, from: vaultData) else {
            throw .invalidVaultEnvelope
        }
        let sortedKinds = WalletRecoveryVault.WalletKind.allCases.filter { walletAddresses[$0] != nil }
        guard !sortedKinds.isEmpty else { throw .invalidWalletMetadata }
        var addrMap: [String: String] = [:]
        for kind in sortedKinds {
            guard let addr = walletAddresses[kind], CloakCompanionRedactor.isValidEVMAddress(addr) else {
                throw .invalidWalletMetadata
            }
            addrMap[kind.rawValue] = addr
        }
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime]
        let bundle = CloakGuardianBundle(
            schemaVersion: 1,
            bundleID: bundleID,
            deviceName: deviceName,
            createdAt: iso.string(from: createdAt),
            walletKinds: sortedKinds,
            walletAddresses: addrMap,
            envelopeSHA256: envelopeSHA256(for: envelope),
            envelope: envelope
        )
        try verifyIntegrity(bundle)
        return bundle
    }

    public static func verifyIntegrity(_ bundle: CloakGuardianBundle) throws(GuardianError) {
        guard bundle.schemaVersion == 1 else { throw .invalidVaultEnvelope }
        let env = bundle.envelope
        guard env.format == WalletRecoveryVault.formatName,
              env.version == WalletRecoveryVault.currentVersion,
              env.kdf == WalletRecoveryVault.kdfName
        else { throw .invalidVaultEnvelope }
        guard env.rounds >= 100_000, env.rounds <= 5_000_000 else { throw .weakKDFParameters }
        guard let salt = Data(base64Encoded: env.saltBase64), salt.count == 32 else { throw .invalidVaultEnvelope }
        guard let cipher = Data(base64Encoded: env.ciphertextBase64), cipher.count >= 28 else { throw .invalidVaultEnvelope }

        let expected = envelopeSHA256(for: env)
        guard bundle.envelopeSHA256 == expected else { throw .checksumMismatch }

        guard !bundle.walletKinds.isEmpty, bundle.walletAddresses.count == bundle.walletKinds.count else {
            throw .invalidWalletMetadata
        }
        for kind in bundle.walletKinds {
            guard let addr = bundle.walletAddresses[kind.rawValue], CloakCompanionRedactor.isValidEVMAddress(addr) else {
                throw .invalidWalletMetadata
            }
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let encoded = try? encoder.encode(bundle),
              let text = String(data: encoded, encoding: .utf8),
              !CloakCompanionRedactor.containsForbiddenLeak(text)
        else {
            throw .forbiddenPlaintextDetected
        }
    }
}

// MARK: - Deliverable 3C: Remote "Cloak on Mac" Chat Turn

public struct CloakRemoteChatHistoryMessage: Codable, Equatable, Sendable {
    public let role: String
    public let text: String

    public init(role: String, text: String) {
        self.role = role
        self.text = text
    }
}

public struct CloakRemoteChatTurnRequest: Codable, Equatable, Sendable {
    public let turnID: UUID
    public let threadID: UUID
    public let prompt: String
    public let history: [CloakRemoteChatHistoryMessage]?
    public let model: String?
    public let sharedFolderIDs: [String]?
    public let maxTokens: Int?

    public init(
        turnID: UUID = UUID(),
        threadID: UUID? = nil,
        prompt: String,
        history: [CloakRemoteChatHistoryMessage]? = nil,
        model: String? = nil,
        sharedFolderIDs: [String]? = nil,
        maxTokens: Int? = nil
    ) {
        self.turnID = turnID
        self.threadID = threadID ?? turnID
        self.prompt = prompt
        self.history = history
        self.model = model
        self.sharedFolderIDs = sharedFolderIDs
        self.maxTokens = maxTokens
    }
}

public struct CloakRemoteChatTurnResponse: Codable, Equatable, Sendable {
    public let turnID: UUID
    public let threadID: UUID
    public let answer: String
    public let model: String
    public let route: String
    public let securityProfile: SecurityProfile
    public let groundedFolderNames: [String]
    public let latencyMs: Int64
    public let completedAt: String

    public init(
        turnID: UUID,
        threadID: UUID,
        answer: String,
        model: String,
        route: String = "cloak_mac_local",
        securityProfile: SecurityProfile,
        groundedFolderNames: [String],
        latencyMs: Int64,
        completedAt: String
    ) {
        self.turnID = turnID
        self.threadID = threadID
        self.answer = answer
        self.model = model
        self.route = route
        self.securityProfile = securityProfile
        self.groundedFolderNames = groundedFolderNames
        self.latencyMs = latencyMs
        self.completedAt = completedAt
    }
}

public enum CloakRemoteChatPolicy {
    /// Resolves only explicitly shared & approved folders by opaque 64-hex ID.
    /// Fails closed if any requested folder ID is not both approved on Mac AND shared with the phone.
    public static func authorizeFolders(
        requestedIDs: [String],
        sharedIDs: [String],
        approvedFolders: [PhoneScreenshotFolder]
    ) -> [PhoneScreenshotFolder]? {
        let sharedSet = Set(sharedIDs)
        var resolved: [PhoneScreenshotFolder] = []
        for id in requestedIDs {
            guard sharedSet.contains(id),
                  let folder = approvedFolders.first(where: { $0.id == id })
            else {
                return nil
            }
            resolved.append(folder)
        }
        return resolved
    }
}
