import CloakControl
import CommonCrypto
import CryptoKit
import Foundation
import Security

/// Portable, password-encrypted self-custodial wallet recovery vault (`PAY05` / `PAY07`).
///
/// Format:
/// - Key derivation: PBKDF2-HMAC-SHA512 (`600,000` rounds, OWASP 2025+ recommendation)
///   with a fresh 32-byte CSPRNG salt.
/// - Authenticated encryption: `ChaChaPoly` (256-bit key, 96-bit nonce, 128-bit Poly1305 tag)
///   with versioned AAD binding `format | version | kdf | rounds | salt` so any envelope
///   downgrade or tampering fails authentication deterministically.
/// - Scope: Self-custodial EVM wallet keys (`venice`, `tempo`, `arc`) only — never chats,
///   prompts, API keys, or spend history. Files are written with owner-only `0o600` permissions.
public enum WalletRecoveryVault {
    public static let formatName = "regents-cloak-wallet-vault"
    public static let currentVersion = 1
    public static let kdfName = "pbkdf2-hmac-sha512"
    public static let defaultRounds: UInt32 = 600_000
    public static let minimumPassphraseLength = 12
    public static let fileExtension = "cloakvault"

    public enum WalletKind: String, Codable, CaseIterable, Identifiable, Sendable {
        case venice
        case surplus
        case tempo
        case arc

        public var id: String { rawValue }

        public var title: String {
            switch self {
            case .venice: "Venice Base Wallet"
            case .surplus: "Surplus Base Wallet"
            case .tempo: "Boundless Tempo Wallet"
            case .arc: "Arc Mainnet Wallet"
            }
        }

        public var networkLabel: String {
            switch self {
            case .venice: "Base (chainID 8453 · USDC)"
            case .surplus: "Base (chainID 8453 · USDC · Surplus)"
            case .tempo: "Tempo (chainID 4217 · USDC.e)"
            case .arc: "Arc Mainnet (chainID 5042 · USDC)"
            }
        }

        public var chainID: UInt64 {
            switch self {
            case .venice, .surplus: PaymentNetwork.base.chainID
            case .tempo: PaymentNetwork.tempo.chainID
            case .arc: PaymentNetwork.arc.chainID
            }
        }
    }

    public struct Entry: Codable, Equatable, Identifiable, Sendable {
        public let kind: WalletKind
        public let address: String
        public let chainID: UInt64
        /// Lowercase `0x`-prefixed 32-byte private key hex.
        public let privateKeyHex: String

        public var id: String { "\(kind.rawValue):\(address.lowercased())" }

        public init(kind: WalletKind, address: String, privateKeyHex: String) {
            self.kind = kind
            self.address = address
            self.chainID = kind.chainID
            self.privateKeyHex = privateKeyHex
        }

        public var keyData: Data? {
            let trimmed = privateKeyHex.hasPrefix("0x") ? String(privateKeyHex.dropFirst(2)) : privateKeyHex
            guard trimmed.count == 64 else { return nil }
            var out = Data(capacity: 32)
            var idx = trimmed.startIndex
            while idx < trimmed.endIndex {
                let next = trimmed.index(idx, offsetBy: 2)
                guard let byte = UInt8(trimmed[idx..<next], radix: 16) else { return nil }
                out.append(byte)
                idx = next
            }
            return out.count == 32 ? out : nil
        }
    }

    public struct Payload: Codable, Equatable, Sendable {
        public let exportedAt: Date
        public let entries: [Entry]

        public init(exportedAt: Date = .now, entries: [Entry]) {
            self.exportedAt = exportedAt
            self.entries = entries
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
            case .emptyEntries:
                "No wallets are available to export."
            case .passphraseTooShort(let min):
                "Use a recovery passphrase of at least \(min) characters."
            case .invalidEntry(let detail):
                "Invalid wallet entry: \(detail)"
            case .kdfFailed:
                "Could not derive encryption key from passphrase."
            case .invalidEnvelope(let detail):
                "Backup file is invalid or unsupported: \(detail)"
            case .authenticationFailed:
                "Wrong passphrase or backup file was tampered with."
            }
        }
    }

    /// Encrypts `entries` into a versioned `.cloakvault` JSON envelope.
    public static func seal(
        entries: [Entry],
        passphrase: String,
        rounds: UInt32 = defaultRounds,
        exportedAt: Date = .now
    ) throws(VaultError) -> Data {
        guard !entries.isEmpty else { throw .emptyEntries }
        let trimmedPass = passphrase.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmedPass.count >= minimumPassphraseLength else {
            throw .passphraseTooShort(minimum: minimumPassphraseLength)
        }
        guard rounds >= 100_000, rounds <= 5_000_000 else {
            throw .invalidEnvelope("KDF rounds out of allowed range")
        }
        try validateEntries(entries)

        let salt = randomBytes(count: 32)
        let key = try deriveKey(passphrase: passphrase, salt: salt, rounds: rounds)
        let saltB64 = salt.base64EncodedString()
        let aad = additionalAuthenticatedData(
            format: formatName,
            version: currentVersion,
            kdf: kdfName,
            rounds: rounds,
            saltBase64: saltB64)

        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.sortedKeys]
        guard var plaintext = try? encoder.encode(Payload(exportedAt: exportedAt, entries: entries)) else {
            throw .invalidEntry("Could not encode wallet payload.")
        }
        defer { Places.zeroize(&plaintext) }

        let sealed: ChaChaPoly.SealedBox
        do {
            sealed = try ChaChaPoly.seal(plaintext, using: key, authenticating: aad)
        } catch {
            throw .kdfFailed
        }

        let envelope = Envelope(
            format: formatName,
            version: currentVersion,
            kdf: kdfName,
            rounds: rounds,
            saltBase64: saltB64,
            ciphertextBase64: sealed.combined.base64EncodedString()
        )
        let envEncoder = JSONEncoder()
        envEncoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let out = try? envEncoder.encode(envelope) else {
            throw .invalidEnvelope("Could not encode vault envelope.")
        }
        return out
    }

    /// Decrypts and authenticates a `.cloakvault` JSON envelope using `passphrase`.
    public static func open(data: Data, passphrase: String) throws(VaultError) -> Payload {
        let envelope: Envelope
        do {
            envelope = try JSONDecoder().decode(Envelope.self, from: data)
        } catch {
            throw .invalidEnvelope("File is not a valid Cloak wallet backup.")
        }
        guard envelope.format == formatName else {
            throw .invalidEnvelope("Unrecognized backup format '\(envelope.format)'.")
        }
        guard envelope.version == currentVersion else {
            throw .invalidEnvelope("Unsupported backup version \(envelope.version).")
        }
        guard envelope.kdf == kdfName else {
            throw .invalidEnvelope("Unsupported KDF '\(envelope.kdf)'.")
        }
        guard envelope.rounds >= 100_000, envelope.rounds <= 5_000_000 else {
            throw .invalidEnvelope("Invalid KDF iteration count.")
        }
        guard let salt = Data(base64Encoded: envelope.saltBase64), salt.count == 32 else {
            throw .invalidEnvelope("Invalid salt.")
        }
        guard let combined = Data(base64Encoded: envelope.ciphertextBase64),
            let box = try? ChaChaPoly.SealedBox(combined: combined)
        else {
            throw .invalidEnvelope("Corrupted ciphertext.")
        }

        let key = try deriveKey(passphrase: passphrase, salt: salt, rounds: envelope.rounds)
        let aad = additionalAuthenticatedData(
            format: envelope.format,
            version: envelope.version,
            kdf: envelope.kdf,
            rounds: envelope.rounds,
            saltBase64: envelope.saltBase64)

        var plaintext: Data
        do {
            plaintext = try ChaChaPoly.open(box, using: key, authenticating: aad)
        } catch {
            throw .authenticationFailed
        }
        defer { Places.zeroize(&plaintext) }

        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        guard let payload = try? decoder.decode(Payload.self, from: plaintext) else {
            throw .invalidEnvelope("Decrypted payload format was unreadable.")
        }
        guard !payload.entries.isEmpty else {
            throw .emptyEntries
        }
        try validateEntries(payload.entries)
        return payload
    }

    /// Writes sealed vault bytes atomically with owner-only `0o600` POSIX permissions.
    public static func write(_ data: Data, to url: URL) throws {
        try Places.writeOwnerOnlyAtomically(data, to: url)
    }

    // MARK: - Internal Crypto Helpers

    private static func validateEntries(_ entries: [Entry]) throws(VaultError) {
        var seenKinds: Set<WalletKind> = []
        for entry in entries {
            guard seenKinds.insert(entry.kind).inserted else {
                throw .invalidEntry("Duplicate \(entry.kind.title) entry in backup.")
            }
            guard entry.chainID == entry.kind.chainID else {
                throw .invalidEntry("\(entry.kind.title) chain ID mismatch.")
            }
            guard ArcClient.isValidEVMAddress(entry.address) else {
                throw .invalidEntry("\(entry.kind.title) has an invalid EVM address.")
            }
            guard let keyBytes = entry.keyData, keyBytes.contains(where: { $0 != 0 }) else {
                throw .invalidEntry("\(entry.kind.title) key must be a non-zero 32-byte key.")
            }
        }
    }

    private static func additionalAuthenticatedData(
        format: String,
        version: Int,
        kdf: String,
        rounds: UInt32,
        saltBase64: String
    ) -> Data {
        Data("\(format)|v\(version)|\(kdf)|\(rounds)|\(saltBase64)".utf8)
    }

    private static func randomBytes(count: Int) -> Data {
        var bytes = Data(count: count)
        let status = bytes.withUnsafeMutableBytes { buf -> OSStatus in
            guard let base = buf.baseAddress else { return errSecParam }
            return SecRandomCopyBytes(kSecRandomDefault, count, base)
        }
        if status == errSecSuccess { return bytes }
        // Fallback using CryptoKit CSPRNG SymmetricKey material.
        return SymmetricKey(size: .bits256).withUnsafeBytes { Data($0.prefix(count)) }
    }

    private static func deriveKey(passphrase: String, salt: Data, rounds: UInt32) throws(VaultError) -> SymmetricKey {
        var passData = Data(passphrase.utf8)
        defer { Places.zeroize(&passData) }
        var derived = [UInt8](repeating: 0, count: 32)
        defer { Places.zeroize(&derived) }
        let status: Int32 = passData.withUnsafeBytes { passPtr in
            salt.withUnsafeBytes { saltPtr in
                CCKeyDerivationPBKDF(
                    CCPBKDFAlgorithm(kCCPBKDF2),
                    passPtr.bindMemory(to: Int8.self).baseAddress,
                    passData.count,
                    saltPtr.bindMemory(to: UInt8.self).baseAddress,
                    salt.count,
                    CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA512),
                    rounds,
                    &derived,
                    derived.count
                )
            }
        }
        guard status == kCCSuccess else { throw .kdfFailed }
        return SymmetricKey(data: derived)
    }
}
