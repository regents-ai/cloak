import CloakControl
import CloakFFI
import Foundation
/// Portable, password-encrypted self-custodial EVM wallet recovery vault (`.cloakvault` v1),
/// backed by `cloak-core::vault` (PBKDF2-HMAC-SHA512 + ChaCha20Poly1305 + k256 secp256k1/Keccak-256).
/// INVARIANT: `.cloakvault` v1 exports ONLY EVM hex keys (`venice`, `surplus`, `tempo`, `arc`)
/// and NEVER includes Zcash 24-word seeds (which use isolated `.cloakzcash` recovery exports).
public enum WalletRecoveryVault {
    public static let formatName = "regents-cloak-wallet-vault"
    public static let currentVersion = 1
    public static let kdfName = "pbkdf2-hmac-sha512"
    public static let defaultRounds: UInt32 = 600_000
    public static let minimumPassphraseLength = 12
    public static let fileExtension = "cloakvault"
    public static let zcashNonOverlapWarning = "EVM .cloakvault v1 backups cover Venice, Surplus, Boundless, Arc, OpenGradient, Taskmarket, POIDH, Arkhai, and IMD keys — they do not include Zcash 24-word recovery seeds."
    public enum WalletKind: String, Codable, CaseIterable, Identifiable, Sendable {
        case venice, surplus, tempo, arc, opengradient, taskmarket, poidh, arkhai, imd
        public var id: String { rawValue }
        private var metadata: (title: String, networkLabel: String, chainID: UInt64) {
            switch self {
            case .venice: ("Venice Base Wallet", "Base (chainID 8453 · USDC)", PaymentNetwork.base.chainID)
            case .surplus: ("Surplus Base Wallet", "Base (chainID 8453 · USDC · Surplus)", PaymentNetwork.base.chainID)
            case .tempo: ("Boundless Wallet", "Base USDC & Tempo USDC.e", PaymentNetwork.tempo.chainID)
            case .arc: ("Arc Mainnet Wallet", "Arc Mainnet (chainID 5042 · USDC)", PaymentNetwork.arc.chainID)
            case .opengradient: ("OpenGradient Base Wallet", "Base (chainID 8453 · $OPG · Isolated)", PaymentNetwork.base.chainID)
            case .taskmarket: ("Taskmarket Wallet", "Base / Tempo (USDC / OUSD)", PaymentNetwork.base.chainID)
            case .poidh: ("POIDH Work Wallet", "Ethereum / Base / Arbitrum (ETH)", PaymentNetwork.base.chainID)
            case .arkhai: ("Arkhai Wallet", "Ethereum Mainnet / Base Sepolia (USDC)", 1)
            case .imd: ("IMD Ethereum Wallet", "Ethereum (chainID 1 · IMD)", PaymentNetwork.ethereum.chainID)
            }
        }
        public var title: String { metadata.title }
        public var networkLabel: String { metadata.networkLabel }
        public var chainID: UInt64 { metadata.chainID }
    }
    public struct Entry: Codable, Equatable, Identifiable, Sendable {
        public let kind: WalletKind
        public let address: String
        public let chainID: UInt64
        public let privateKeyHex: String
        public var id: String { "\(kind.rawValue):\(address.lowercased())" }
        public init(kind: WalletKind, address: String, privateKeyHex: String, chainID: UInt64? = nil) {
            self.kind = kind; self.address = address; self.chainID = chainID ?? kind.chainID; self.privateKeyHex = privateKeyHex
        }
        public var keyData: Data? {
            let trimmed = privateKeyHex.hasPrefix("0x") ? String(privateKeyHex.dropFirst(2)) : privateKeyHex
            guard trimmed.count == 64 else { return nil }
            var out = Data(capacity: 32)
            var idx = trimmed.startIndex
            while idx < trimmed.endIndex {
                let next = trimmed.index(idx, offsetBy: 2)
                guard let byte = UInt8(trimmed[idx..<next], radix: 16) else { return nil }
                out.append(byte); idx = next
            }
            return out.count == 32 ? out : nil
        }
    }
    public struct Payload: Codable, Equatable, Sendable {
        public let exportedAt: Date
        public let entries: [Entry]
        public init(exportedAt: Date = .now, entries: [Entry]) {
            self.exportedAt = exportedAt; self.entries = entries
        }
    }
    public struct Envelope: Codable, Equatable, Sendable {
        public let format: String
        public let version: Int
        public let kdf: String
        public let rounds: UInt32
        public let saltBase64: String
        public let ciphertextBase64: String
    }
    public enum VaultError: LocalizedError, Equatable, Sendable {
        case emptyEntries
        case passphraseTooShort(minimum: Int)
        case invalidEntry(String)
        case kdfFailed
        case invalidEnvelope(String)
        case authenticationFailed
        public var errorDescription: String? {
            switch self {
            case .emptyEntries: "No wallets are available to export."
            case .passphraseTooShort(let min): "Use a recovery passphrase of at least \(min) characters."
            case .invalidEntry(let detail): "Invalid wallet entry: \(detail)"
            case .kdfFailed: "Could not derive encryption key from passphrase."
            case .invalidEnvelope(let detail): "Backup file is invalid or unsupported: \(detail)"
            case .authenticationFailed: "Wrong passphrase or backup file was tampered with."
            }
        }
    }
    private struct SealReq: Encodable { let entries: [Entry]; let passphrase: String; let rounds: UInt32; let exportedAt: Date }
    private struct SealRes: Decodable { let vaultBase64: String }
    private struct OpenReq: Encodable { let vaultBase64: String; let passphrase: String }
    private struct DeriveReq: Encodable { let privateKeyHex: String }
    private struct DeriveRes: Decodable { let address: String }
    public static func seal(
        entries: [Entry],
        passphrase: String,
        rounds: UInt32 = defaultRounds,
        exportedAt: Date = .now
    ) throws(VaultError) -> Data {
        do {
            let res: SealRes = try CloakFFI.invoke(
                "vault.seal",
                params: SealReq(entries: entries, passphrase: passphrase, rounds: rounds, exportedAt: exportedAt)
            )
            guard let data = Data(base64Encoded: res.vaultBase64) else {
                throw VaultError.invalidEnvelope("Could not decode vault envelope.")
            }
            return data
        } catch let err as VaultError {
            throw err
        } catch let err as CloakFFIError {
            throw mapError(err.message)
        } catch {
            throw .invalidEnvelope(error.localizedDescription)
        }
    }
    public static func open(data: Data, passphrase: String) throws(VaultError) -> Payload {
        do {
            return try CloakFFI.invoke("vault.open", params: OpenReq(vaultBase64: data.base64EncodedString(), passphrase: passphrase))
        } catch let err as CloakFFIError {
            throw mapError(err.message)
        } catch {
            throw .invalidEnvelope(error.localizedDescription)
        }
    }
    public static func exportTaskmarketEntry(dataDir: String) -> Entry? {
        struct Req: Encodable { let data_dir: String }
        return (try? CloakFFI.invoke("taskmarket.export_wallet_entry", params: Req(data_dir: dataDir)) as Entry?) ?? nil
    }
    public static func importTaskmarketWallet(privateKeyHex: String, dataDir: String) throws {
        struct Req: Encodable { let data_dir: String; let private_key_hex: String }
        struct Ignored: Decodable {}
        _ = try CloakFFI.invoke("taskmarket.import_wallet", params: Req(data_dir: dataDir, private_key_hex: privateKeyHex)) as Ignored
    }
    public static func exportPoidhEntry(dataDir: String) -> Entry? {
        struct Req: Encodable { let dataDir: String }
        return (try? CloakFFI.invoke("poidh.wallet_export_entry", params: Req(dataDir: dataDir)) as Entry?) ?? nil
    }
    public static func importPoidhWallet(privateKeyHex: String, dataDir: String) throws {
        struct Req: Encodable { let dataDir: String; let privateKeyHex: String }
        struct Ignored: Decodable {}
        _ = try CloakFFI.invoke("poidh.wallet_import", params: Req(dataDir: dataDir, privateKeyHex: privateKeyHex)) as Ignored
    }
    public static func exportImdEntry(dataDir: String) -> Entry? {
        struct Req: Encodable { let dataDir: String }
        return (try? CloakFFI.invoke("imd.export_wallet_entry", params: Req(dataDir: dataDir)) as Entry?) ?? nil
    }
    public static func importImdWallet(privateKeyHex: String, dataDir: String) throws {
        struct Req: Encodable { let dataDir, privateKeyHex: String; let overwriteExisting: Bool }
        struct Ignored: Decodable {}
        _ = try CloakFFI.invoke(
            "imd.wallet_import",
            params: Req(dataDir: dataDir, privateKeyHex: privateKeyHex, overwriteExisting: false)
        ) as Ignored
    }
    public static func write(_ data: Data, to url: URL) throws {
        try Places.writeOwnerOnlyAtomically(data, to: url)
    }
    public static func deriveEVMAddress(privateKey: Data) -> String? {
        guard privateKey.count == 32 else { return nil }
        let hex = privateKey.map { String(format: "%02x", $0) }.joined()
        let res: DeriveRes? = try? CloakFFI.invoke("vault.derive_evm_address", params: DeriveReq(privateKeyHex: hex))
        return res?.address
    }
    private static func mapError(_ msg: String) -> VaultError {
        if msg == "No wallets are available to export." { return .emptyEntries }
        if msg.hasPrefix("Use a recovery passphrase of at least ") { return .passphraseTooShort(minimum: minimumPassphraseLength) }
        if msg == "Wrong passphrase or backup file was tampered with." { return .authenticationFailed }
        if msg == "Could not derive encryption key from passphrase." { return .kdfFailed }
        if let rest = msg.stripPrefix("Invalid wallet entry: ") { return .invalidEntry(rest) }
        if let rest = msg.stripPrefix("Backup file is invalid or unsupported: ") { return .invalidEnvelope(rest) }
        return .invalidEnvelope(msg)
    }
}
private extension String {
    func stripPrefix(_ prefix: String) -> String? {
        hasPrefix(prefix) ? String(dropFirst(prefix.count)) : nil
    }
}
