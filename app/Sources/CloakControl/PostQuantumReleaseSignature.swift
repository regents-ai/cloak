import CryptoKit
import Foundation

/// FIPS 204 `ML-DSA-65` post-quantum release co-signature signing & verification (macOS 26+).
public enum PostQuantumReleaseSignature {
    public static let algorithmName = "ML-DSA-65"
    public static let domainPrefix = Data("regents-cloak-release-mldsa65-v1\n".utf8)
    public static let seedByteCount = 32
    public static let publicKeyByteCount = 1952
    public static let signatureByteCount = 3309

    public enum ArtifactKind: String, Codable, Equatable, Sendable { case dmg; case appBinary = "app_binary" }

    public enum VerificationError: Error, Equatable, LocalizedError, Sendable {
        case invalidBase64(String)
        case invalidKeyLength(expected: Int, actual: Int)
        case invalidSignatureLength(expected: Int, actual: Int)
        case signatureVerificationFailed
        case invalidChecksumsJSON(String)
        case artifactDigestMismatch(expected: String, actual: String)
        case unreadableFile(String)

        public var errorDescription: String? {
            switch self {
            case .invalidBase64(let label): "Invalid base64 encoding for \(label)."
            case .invalidKeyLength(let e, let a): "Invalid ML-DSA-65 key length: expected \(e) bytes, got \(a)."
            case .invalidSignatureLength(let e, let a): "Invalid ML-DSA-65 signature length: expected \(e) bytes, got \(a)."
            case .signatureVerificationFailed: "ML-DSA-65 signature did not verify against the pinned release public key."
            case .invalidChecksumsJSON(let d): "Malformed checksums.json: \(d)"
            case .artifactDigestMismatch(let e, let a): "Artifact SHA-256 mismatch: expected \(e), got \(a)."
            case .unreadableFile(let p): "Could not read file at \(p)."
            }
        }
    }

    public struct Keypair: Equatable, Sendable {
        public let seedBase64: String; public let publicKeyBase64: String; public let keyFingerprintSHA256: String
    }

    public struct ReleaseChecksums: Codable, Equatable, Sendable {
        public let tag: String; public let release: String; public let build: String
        public let dmgFilename: String; public let dmgSHA256: String; public let appBinarySHA256: String
        public let cdhash: String; public let cdhashFull: String?; public let teamID: String
        enum CodingKeys: String, CodingKey {
            case tag, release, build, cdhash
            case dmgFilename = "dmg_filename", dmgSHA256 = "dmg_sha256", appBinarySHA256 = "app_binary_sha256"
            case cdhashFull = "cdhash_full", teamID = "team_id"
        }
    }

    public struct VerificationOutcome: Codable, Equatable, Sendable {
        public let algorithm: String; public let keyFingerprintSHA256: String; public let signatureValid: Bool
        public let tag: String; public let release: String; public let build: String; public let teamID: String
        public let artifactChecked: Bool; public let artifactKind: ArtifactKind?
        public let artifactSHA256: String?; public let artifactMatchesChecksums: Bool?; public let verified: Bool
    }

    public static func generateKeypair() throws -> Keypair {
        let priv = try MLDSA65.PrivateKey()
        let pub = Data(priv.publicKey.rawRepresentation)
        return Keypair(seedBase64: Data(priv.seedRepresentation).base64EncodedString(),
                       publicKeyBase64: pub.base64EncodedString(), keyFingerprintSHA256: sha256Hex(pub))
    }

    public static func publicKeyFingerprint(publicKeyBase64: String) throws -> String {
        sha256Hex(try decodeFixed(publicKeyBase64, label: "ML-DSA-65 public key", expected: publicKeyByteCount, isSig: false))
    }

    public static func sign(payload: Data, seedBase64: String) throws -> String {
        let seed = try decodeFixed(seedBase64, label: "ML-DSA-65 seed", expected: seedByteCount, isSig: false)
        return try MLDSA65.PrivateKey(seedRepresentation: seed, publicKey: nil).signature(for: domainPrefix + payload).base64EncodedString()
    }

    public static func verify(payload: Data, signatureBase64: String, publicKeyBase64: String) throws -> Bool {
        let pub = try MLDSA65.PublicKey(rawRepresentation: decodeFixed(publicKeyBase64, label: "ML-DSA-65 public key", expected: publicKeyByteCount, isSig: false))
        let sig = try decodeFixed(signatureBase64, label: "ML-DSA-65 signature", expected: signatureByteCount, isSig: true)
        return pub.isValidSignature(sig, for: domainPrefix + payload)
    }

    public static func verifyRelease(
        checksumsData: Data, signatureBase64: String, publicKeyBase64: String,
        artifactURL: URL? = nil, artifactKind: ArtifactKind = .dmg
    ) throws -> VerificationOutcome {
        let fingerprint = try publicKeyFingerprint(publicKeyBase64: publicKeyBase64)
        guard try verify(payload: checksumsData, signatureBase64: signatureBase64, publicKeyBase64: publicKeyBase64) else {
            throw VerificationError.signatureVerificationFailed
        }
        let checksums: ReleaseChecksums
        do { checksums = try JSONDecoder().decode(ReleaseChecksums.self, from: checksumsData) }
        catch { throw VerificationError.invalidChecksumsJSON(error.localizedDescription) }

        var actualSHA: String?
        if let artifactURL {
            guard let sha = sha256Hex(ofFileAt: artifactURL) else { throw VerificationError.unreadableFile(artifactURL.path) }
            let expected = (artifactKind == .dmg ? checksums.dmgSHA256 : checksums.appBinarySHA256).lowercased()
            guard sha.lowercased() == expected else { throw VerificationError.artifactDigestMismatch(expected: expected, actual: sha) }
            actualSHA = sha
        }
        return VerificationOutcome(
            algorithm: algorithmName, keyFingerprintSHA256: fingerprint, signatureValid: true,
            tag: checksums.tag, release: checksums.release, build: checksums.build, teamID: checksums.teamID,
            artifactChecked: actualSHA != nil, artifactKind: actualSHA != nil ? artifactKind : nil,
            artifactSHA256: actualSHA, artifactMatchesChecksums: actualSHA != nil ? true : nil, verified: true
        )
    }

    public static func sha256Hex(ofFileAt fileURL: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: fileURL) else { return nil }
        defer { try? handle.close() }
        var hasher = SHA256()
        while let chunk = try? handle.read(upToCount: 1_048_576), !chunk.isEmpty { hasher.update(data: chunk) }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }

    private static func decodeFixed(_ base64: String, label: String, expected: Int, isSig: Bool) throws -> Data {
        guard let data = Data(base64Encoded: base64.trimmingCharacters(in: .whitespacesAndNewlines)) else {
            throw VerificationError.invalidBase64(label)
        }
        guard data.count == expected else {
            throw isSig ? VerificationError.invalidSignatureLength(expected: expected, actual: data.count)
                        : VerificationError.invalidKeyLength(expected: expected, actual: data.count)
        }
        return data
    }

    private static func sha256Hex(_ data: Data) -> String { SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined() }
}
