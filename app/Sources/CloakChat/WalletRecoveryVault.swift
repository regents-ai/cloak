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

    // MARK: - Secp256k1 Key-to-Address Derivation & Validation

    /// Derives the canonical EIP-55 checksummed Ethereum address from a 32-byte
    /// secp256k1 private key (`0 < k < n`), returning `nil` for invalid scalars.
    public static func deriveEVMAddress(privateKey: Data) -> String? {
        Secp256k1EVMAddress.derive(privateKey: privateKey)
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
            guard var keyBytes = entry.keyData, keyBytes.contains(where: { $0 != 0 }) else {
                throw .invalidEntry("\(entry.kind.title) key must be a non-zero 32-byte key.")
            }
            defer { Places.zeroize(&keyBytes) }
            guard let derived = deriveEVMAddress(privateKey: keyBytes) else {
                throw .invalidEntry("\(entry.kind.title) private key is outside the secp256k1 scalar range.")
            }
            guard derived.lowercased() == entry.address.lowercased() else {
                throw .invalidEntry("\(entry.kind.title) private key does not match address \(entry.address) (derived \(derived)).")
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

/// Pure-Swift secp256k1 public-key derivation (`k * G`) + Ethereum Keccak-256 +
/// EIP-55 checksum formatting used by `WalletRecoveryVault` to verify that every
/// backed-up or restored 32-byte key cryptographically matches its declared EVM address.
private enum Secp256k1EVMAddress {
    /// 256-bit unsigned integer stored in 4 little-endian 64-bit limbs.
    private struct U256: Equatable {
        var l0: UInt64
        var l1: UInt64
        var l2: UInt64
        var l3: UInt64

        static let zero = U256(l0: 0, l1: 0, l2: 0, l3: 0)
        static let one = U256(l0: 1, l1: 0, l2: 0, l3: 0)

        /// secp256k1 field prime `p = 2^256 - 2^32 - 977`.
        static let p = U256(
            l0: 0xFFFF_FFFE_FFFF_FC2F,
            l1: 0xFFFF_FFFF_FFFF_FFFF,
            l2: 0xFFFF_FFFF_FFFF_FFFF,
            l3: 0xFFFF_FFFF_FFFF_FFFF
        )
        /// `p - 2` for Fermat modular inversion.
        static let pMinus2 = U256(
            l0: 0xFFFF_FFFE_FFFF_FC2D,
            l1: 0xFFFF_FFFF_FFFF_FFFF,
            l2: 0xFFFF_FFFF_FFFF_FFFF,
            l3: 0xFFFF_FFFF_FFFF_FFFF
        )
        /// secp256k1 curve order `n`.
        static let n = U256(
            l0: 0xBFD2_5E8C_D036_4141,
            l1: 0xBAAE_DCE6_AF48_A03B,
            l2: 0xFFFF_FFFF_FFFF_FFFE,
            l3: 0xFFFF_FFFF_FFFF_FFFF
        )
        /// secp256k1 generator `Gx`.
        static let gx = U256(
            l0: 0x59F2_815B_16F8_1798,
            l1: 0x029B_FCDB_2DCE_28D9,
            l2: 0x55A0_6295_CE87_0B07,
            l3: 0x79BE_667E_F9DC_BBAC
        )
        /// secp256k1 generator `Gy`.
        static let gy = U256(
            l0: 0x9C47_D08F_FB10_D4B8,
            l1: 0xFD17_B448_A685_5419,
            l2: 0x5DA4_FBFC_0E11_08A8,
            l3: 0x483A_DA77_26A3_C465
        )
        /// `2^256 mod p = 2^32 + 977`.
        static let reductionC: UInt64 = 0x1_0000_03D1

        var isZero: Bool { (l0 | l1 | l2 | l3) == 0 }

        static func fromBigEndian(_ bytes: Data) -> U256? {
            guard bytes.count == 32 else { return nil }
            func readBE(_ offset: Int) -> UInt64 {
                var v: UInt64 = 0
                for i in 0..<8 {
                    v = (v << 8) | UInt64(bytes[bytes.startIndex + offset + i])
                }
                return v
            }
            return U256(l0: readBE(24), l1: readBE(16), l2: readBE(8), l3: readBE(0))
        }

        func toBigEndianBytes() -> [UInt8] {
            var out = [UInt8](repeating: 0, count: 32)
            let limbs = [l3, l2, l1, l0]
            for (idx, limb) in limbs.enumerated() {
                for b in 0..<8 {
                    out[idx * 8 + b] = UInt8((limb >> (56 - b * 8)) & 0xff)
                }
            }
            return out
        }

        func bit(at index: Int) -> Bool {
            let limbIdx = index >> 6
            let bitIdx = index & 63
            let limb: UInt64 = switch limbIdx {
            case 0: l0
            case 1: l1
            case 2: l2
            default: l3
            }
            return ((limb >> bitIdx) & 1) != 0
        }

        static func >= (lhs: U256, rhs: U256) -> Bool {
            if lhs.l3 != rhs.l3 { return lhs.l3 > rhs.l3 }
            if lhs.l2 != rhs.l2 { return lhs.l2 > rhs.l2 }
            if lhs.l1 != rhs.l1 { return lhs.l1 > rhs.l1 }
            return lhs.l0 >= rhs.l0
        }

        static func addRaw(_ a: U256, _ b: U256) -> (U256, UInt64) {
            let (s0, c0) = a.l0.addingReportingOverflow(b.l0)
            let (s1a, c1a) = a.l1.addingReportingOverflow(b.l1)
            let (s1, c1b) = s1a.addingReportingOverflow(c0 ? 1 : 0)
            let (s2a, c2a) = a.l2.addingReportingOverflow(b.l2)
            let (s2, c2b) = s2a.addingReportingOverflow((c1a || c1b) ? 1 : 0)
            let (s3a, c3a) = a.l3.addingReportingOverflow(b.l3)
            let (s3, c3b) = s3a.addingReportingOverflow((c2a || c2b) ? 1 : 0)
            return (U256(l0: s0, l1: s1, l2: s2, l3: s3), (c3a || c3b) ? 1 : 0)
        }

        static func subRaw(_ a: U256, _ b: U256) -> (U256, UInt64) {
            let (d0, b0) = a.l0.subtractingReportingOverflow(b.l0)
            let (d1a, b1a) = a.l1.subtractingReportingOverflow(b.l1)
            let (d1, b1b) = d1a.subtractingReportingOverflow(b0 ? 1 : 0)
            let (d2a, b2a) = a.l2.subtractingReportingOverflow(b.l2)
            let (d2, b2b) = d2a.subtractingReportingOverflow((b1a || b1b) ? 1 : 0)
            let (d3a, b3a) = a.l3.subtractingReportingOverflow(b.l3)
            let (d3, b3b) = d3a.subtractingReportingOverflow((b2a || b2b) ? 1 : 0)
            return (U256(l0: d0, l1: d1, l2: d2, l3: d3), (b3a || b3b) ? 1 : 0)
        }

        static func addMod(_ a: U256, _ b: U256) -> U256 {
            let (sum, carry) = addRaw(a, b)
            if carry != 0 || sum >= p {
                return subRaw(sum, p).0
            }
            return sum
        }

        static func subMod(_ a: U256, _ b: U256) -> U256 {
            let (diff, borrow) = subRaw(a, b)
            if borrow != 0 {
                return addRaw(diff, p).0
            }
            return diff
        }

        static func mulMod(_ a: U256, _ b: U256) -> U256 {
            let al = [a.l0, a.l1, a.l2, a.l3]
            let bl = [b.l0, b.l1, b.l2, b.l3]
            var t = [UInt64](repeating: 0, count: 8)
            for i in 0..<4 {
                var carry: UInt64 = 0
                for j in 0..<4 {
                    let (hi, lo) = al[i].multipliedFullWidth(by: bl[j])
                    let (s1, c1) = t[i + j].addingReportingOverflow(lo)
                    let (s2, c2) = s1.addingReportingOverflow(carry)
                    t[i + j] = s2
                    carry = hi &+ (c1 ? 1 : 0) &+ (c2 ? 1 : 0)
                }
                t[i + 4] = carry
            }
            // Fast secp256k1 reduction: 2^256 == reductionC (mod p).
            var r = [t[0], t[1], t[2], t[3], 0]
            var carry: UInt64 = 0
            for i in 0..<4 {
                let (hi, lo) = t[i + 4].multipliedFullWidth(by: reductionC)
                let (s1, c1) = r[i].addingReportingOverflow(lo)
                let (s2, c2) = s1.addingReportingOverflow(carry)
                r[i] = s2
                carry = hi &+ (c1 ? 1 : 0) &+ (c2 ? 1 : 0)
            }
            r[4] = carry
            let (hi2, lo2) = r[4].multipliedFullWidth(by: reductionC)
            let (u0, c0) = r[0].addingReportingOverflow(lo2)
            let (u1a, c1a) = r[1].addingReportingOverflow(hi2)
            let (u1, c1b) = u1a.addingReportingOverflow(c0 ? 1 : 0)
            let (u2, c2) = r[2].addingReportingOverflow((c1a || c1b) ? 1 : 0)
            let (u3, c3) = r[3].addingReportingOverflow(c2 ? 1 : 0)
            var res = U256(l0: u0, l1: u1, l2: u2, l3: u3)
            if c3 {
                let (res2, _) = addRaw(res, U256(l0: reductionC, l1: 0, l2: 0, l3: 0))
                res = res2
            }
            if res >= p {
                res = subRaw(res, p).0
            }
            if res >= p {
                res = subRaw(res, p).0
            }
            return res
        }

        static func sqrMod(_ a: U256) -> U256 { mulMod(a, a) }

        static func invMod(_ a: U256) -> U256 {
            var base = a
            var result = U256.one
            for bitIndex in 0..<256 {
                if pMinus2.bit(at: bitIndex) {
                    result = mulMod(result, base)
                }
                base = sqrMod(base)
            }
            return result
        }
    }

    private struct JacobianPoint {
        var x: U256
        var y: U256
        var z: U256

        static let infinity = JacobianPoint(x: .zero, y: .one, z: .zero)
        var isInfinity: Bool { z.isZero }

        func doubled() -> JacobianPoint {
            if isInfinity || y.isZero { return .infinity }
            let a = U256.sqrMod(x)
            let b = U256.sqrMod(y)
            let c = U256.sqrMod(b)
            let xb = U256.addMod(x, b)
            let dHalf = U256.subMod(U256.subMod(U256.sqrMod(xb), a), c)
            let d = U256.addMod(dHalf, dHalf)
            let e = U256.addMod(U256.addMod(a, a), a)
            let f = U256.sqrMod(e)
            let twoD = U256.addMod(d, d)
            let x3 = U256.subMod(f, twoD)
            let twoC = U256.addMod(c, c)
            let fourC = U256.addMod(twoC, twoC)
            let eightC = U256.addMod(fourC, fourC)
            let y3 = U256.subMod(U256.mulMod(e, U256.subMod(d, x3)), eightC)
            let yz = U256.mulMod(y, z)
            let z3 = U256.addMod(yz, yz)
            return JacobianPoint(x: x3, y: y3, z: z3)
        }

        func addingAffine(x2: U256, y2: U256) -> JacobianPoint {
            if isInfinity {
                return JacobianPoint(x: x2, y: y2, z: .one)
            }
            let z1z1 = U256.sqrMod(z)
            let u2 = U256.mulMod(x2, z1z1)
            let s2 = U256.mulMod(y2, U256.mulMod(z, z1z1))
            let h = U256.subMod(u2, x)
            if h.isZero {
                if s2 == y {
                    return doubled()
                }
                return .infinity
            }
            let hh = U256.sqrMod(h)
            let twoHH = U256.addMod(hh, hh)
            let i = U256.addMod(twoHH, twoHH)
            let j = U256.mulMod(h, i)
            let sDiff = U256.subMod(s2, y)
            let r = U256.addMod(sDiff, sDiff)
            let v = U256.mulMod(x, i)
            let twoV = U256.addMod(v, v)
            let x3 = U256.subMod(U256.subMod(U256.sqrMod(r), j), twoV)
            let yj = U256.mulMod(y, j)
            let twoYJ = U256.addMod(yj, yj)
            let y3 = U256.subMod(U256.mulMod(r, U256.subMod(v, x3)), twoYJ)
            let zh = U256.addMod(z, h)
            let z3 = U256.subMod(U256.subMod(U256.sqrMod(zh), z1z1), hh)
            return JacobianPoint(x: x3, y: y3, z: z3)
        }
    }

    static func derive(privateKey: Data) -> String? {
        guard let k = U256.fromBigEndian(privateKey), !k.isZero, !(k >= U256.n) else {
            return nil
        }
        var acc = JacobianPoint.infinity
        for bitIndex in stride(from: 255, through: 0, by: -1) {
            acc = acc.doubled()
            if k.bit(at: bitIndex) {
                acc = acc.addingAffine(x2: .gx, y2: .gy)
            }
        }
        guard !acc.isInfinity else { return nil }
        let zInv = U256.invMod(acc.z)
        let zInv2 = U256.sqrMod(zInv)
        let zInv3 = U256.mulMod(zInv2, zInv)
        let ax = U256.mulMod(acc.x, zInv2)
        let ay = U256.mulMod(acc.y, zInv3)
        var pubkey64 = ax.toBigEndianBytes()
        pubkey64.append(contentsOf: ay.toBigEndianBytes())
        let digest = keccak256(pubkey64)
        let lowerHex = digest[12..<32].map { String(format: "%02x", $0) }.joined()
        return toEIP55Checksum(lowerHex)
    }

    private static func toEIP55Checksum(_ lowerHex: String) -> String {
        let hashHex = keccak256(Array(lowerHex.utf8)).map { String(format: "%02x", $0) }.joined()
        var out = "0x"
        out.reserveCapacity(42)
        for (c, h) in zip(lowerHex, hashHex) {
            if c >= "a" && c <= "f", let nibble = Int(String(h), radix: 16), nibble >= 8 {
                out.append(c.uppercased())
            } else {
                out.append(c)
            }
        }
        return out
    }

    private static let rc: [UInt64] = [
        0x0000_0000_0000_0001, 0x0000_0000_0000_8082, 0x8000_0000_0000_808A, 0x8000_0000_8000_8000,
        0x0000_0000_0000_808B, 0x0000_0000_8000_0001, 0x8000_0000_8000_8081, 0x8000_0000_0000_8009,
        0x0000_0000_0000_008A, 0x0000_0000_0000_0088, 0x0000_0000_8000_8009, 0x0000_0000_8000_000A,
        0x0000_0000_8000_808B, 0x8000_0000_0000_008B, 0x8000_0000_0000_8089, 0x8000_0000_0000_8003,
        0x8000_0000_0000_8002, 0x8000_0000_0000_0080, 0x0000_0000_0000_800A, 0x8000_0000_8000_000A,
        0x8000_0000_8000_8081, 0x8000_0000_0000_8080, 0x0000_0000_8000_0001, 0x8000_0000_8000_8008,
    ]
    private static let rotc: [UInt64] = [
        1, 3, 6, 10, 15, 21, 28, 36, 45, 55, 2, 14, 27, 41, 56, 8, 25, 43, 62, 18, 39, 61, 20, 44,
    ]
    private static let piln: [Int] = [
        10, 7, 11, 17, 18, 3, 5, 16, 8, 21, 24, 4, 15, 23, 19, 13, 12, 2, 20, 14, 22, 9, 6, 1,
    ]

    private static func keccak256(_ input: [UInt8]) -> [UInt8] {
        var st = [UInt64](repeating: 0, count: 25)
        let rate = 136
        var offset = 0
        while offset + rate <= input.count {
            for i in 0..<(rate / 8) {
                var lane: UInt64 = 0
                for b in 0..<8 {
                    lane |= UInt64(input[offset + i * 8 + b]) << (8 * b)
                }
                st[i] ^= lane
            }
            keccakF1600(&st)
            offset += rate
        }
        var block = [UInt8](repeating: 0, count: rate)
        let rem = input.count - offset
        for i in 0..<rem {
            block[i] = input[offset + i]
        }
        block[rem] ^= 0x01
        block[rate - 1] ^= 0x80
        for i in 0..<(rate / 8) {
            var lane: UInt64 = 0
            for b in 0..<8 {
                lane |= UInt64(block[i * 8 + b]) << (8 * b)
            }
            st[i] ^= lane
        }
        keccakF1600(&st)
        var out = [UInt8](repeating: 0, count: 32)
        for i in 0..<4 {
            for b in 0..<8 {
                out[i * 8 + b] = UInt8((st[i] >> (8 * b)) & 0xff)
            }
        }
        return out
    }

    private static func keccakF1600(_ st: inout [UInt64]) {
        var bc = [UInt64](repeating: 0, count: 5)
        for round in 0..<24 {
            for i in 0..<5 {
                bc[i] = st[i] ^ st[i + 5] ^ st[i + 10] ^ st[i + 15] ^ st[i + 20]
            }
            for i in 0..<5 {
                let t = bc[(i + 4) % 5] ^ ((bc[(i + 1) % 5] << 1) | (bc[(i + 1) % 5] >> 63))
                for j in stride(from: 0, to: 25, by: 5) {
                    st[j + i] ^= t
                }
            }
            var t = st[1]
            for i in 0..<24 {
                let j = piln[i]
                bc[0] = st[j]
                let r = rotc[i]
                st[j] = (t << r) | (t >> (64 - r))
                t = bc[0]
            }
            for j in stride(from: 0, to: 25, by: 5) {
                for i in 0..<5 { bc[i] = st[j + i] }
                for i in 0..<5 {
                    st[j + i] ^= (~bc[(i + 1) % 5]) & bc[(i + 2) % 5]
                }
            }
            st[0] ^= rc[round]
        }
    }
}
