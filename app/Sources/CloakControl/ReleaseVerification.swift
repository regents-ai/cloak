import CryptoKit
import Foundation
import Security

/// Live on-disk cryptographic identity of the running Cloak bundle (Mach-O SHA-256, CDHash, Team ID, ML-DSA-65 key).
public struct ReleaseVerification: Equatable, Sendable {
    public enum SignaturePosture: Equatable, Sendable {
        case unsigned, invalid(OSStatus), adhoc, trustedTeam(String), otherTeam(String)

        public var isTrustedDeveloperID: Bool { if case .trustedTeam = self { true } else { false } }
        public var isSignedAndValid: Bool {
            switch self { case .adhoc, .trustedTeam, .otherTeam: true; case .unsigned, .invalid: false }
        }
        public var pillTitle: String {
            switch self {
            case .trustedTeam(let t), .otherTeam(let t): "Team \(t)"
            case .adhoc: "Ad-hoc (Dev)"
            case .invalid(let s): "Invalid (\(s))"
            case .unsigned: "Unsigned"
            }
        }
    }

    public static let expectedTeamID = "367G3Z7G3J"
    public static let githubReleasesURL = URL(string: "https://github.com/regents-ai/cloak/releases")!
    public static let websiteInstallURL = URL(string: "https://regents.sh/cloak/install")!

    public let releaseVersion: String; public let buildNumber: String
    public let appPath: String; public let binaryPath: String; public let hasEmbeddedCLI: Bool
    public let binarySHA256: String?; public let cdHash: String?; public let teamID: String?
    public let signaturePosture: SignaturePosture; public let pqPublicKeyFingerprint: String?

    public init(
        releaseVersion: String, buildNumber: String, appPath: String, binaryPath: String,
        hasEmbeddedCLI: Bool, binarySHA256: String?, cdHash: String?, teamID: String?,
        signaturePosture: SignaturePosture, pqPublicKeyFingerprint: String?
    ) {
        self.releaseVersion = releaseVersion; self.buildNumber = buildNumber; self.appPath = appPath
        self.binaryPath = binaryPath; self.hasEmbeddedCLI = hasEmbeddedCLI; self.binarySHA256 = binarySHA256
        self.cdHash = cdHash; self.teamID = teamID; self.signaturePosture = signaturePosture
        self.pqPublicKeyFingerprint = pqPublicKeyFingerprint
    }

    public var releaseTag: String { "\(releaseVersion)-\(buildNumber)" }
    public var quotedAppPath: String { "\"\(appPath)\"" }
    public var quotedBinaryPath: String { "\"\(binaryPath)\"" }
    public var quotedCLIPath: String { "\"\(appPath)/Contents/MacOS/cloak\"" }

    public var verificationCommands: [(label: String, command: String)] {
        let dmg = "Regents-Cloak-\(releaseTag).dmg"
        var cmds: [(label: String, command: String)] = [
            ("App fingerprint", "shasum -a 256 \(quotedBinaryPath)"),
            ("Download fingerprint", "shasum -a 256 ~/Downloads/\(dmg)"),
            ("Apple signature", "codesign -dvv --strict \(quotedAppPath)"),
            ("Notarization", "spctl --assess --type execute -vv \(quotedAppPath)"),
        ]
        if hasEmbeddedCLI {
            let keyFlag = pqPublicKeyFingerprint == nil ? " --public-key <RELEASE_KEY_BASE64>" : ""
            cmds.append((
                pqPublicKeyFingerprint != nil ? "Release signature" : "Release signature (supply key)",
                "\(quotedCLIPath) verify-release --checksums ~/Downloads/checksums.json --signature ~/Downloads/checksums.json.mldsa65.sig\(keyFlag) --dmg ~/Downloads/\(dmg)"
            ))
        }
        return cmds
    }

    public static func sha256Hex(of fileURL: URL) -> String? { PostQuantumReleaseSignature.sha256Hex(ofFileAt: fileURL) }
    @concurrent public static func inspectCurrentBundle() async -> ReleaseVerification { inspect(bundle: .main, fallbackURL: Bundle.main.bundleURL, useCurrentProcessCode: true) }
    @concurrent public static func inspectBundle(at url: URL) async -> ReleaseVerification { inspect(bundle: Bundle(url: url), fallbackURL: url, useCurrentProcessCode: false) }

    private static func inspect(bundle: Bundle?, fallbackURL: URL, useCurrentProcessCode: Bool) -> ReleaseVerification {
        let info = bundle?.infoDictionary
        let bundleURL = bundle?.bundleURL ?? fallbackURL
        let exeURL = bundle?.executableURL ?? (bundleURL.pathExtension == "app" ? bundleURL.appending(path: "Contents/MacOS/RegentsCloak") : fallbackURL)
        let (cdHash, teamID, posture) = readSigningInfo(at: bundleURL, useCurrentProcessCode: useCurrentProcessCode)
        let pqKey = (info?["RegentsPQReleasePublicKey"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let pqFP = pqKey.flatMap { $0.isEmpty ? nil : try? PostQuantumReleaseSignature.publicKeyFingerprint(publicKeyBase64: $0) }
        return ReleaseVerification(
            releaseVersion: (info?["CFBundleShortVersionString"] as? String) ?? "dev",
            buildNumber: (info?["CFBundleVersion"] as? String) ?? "0",
            appPath: bundleURL.path, binaryPath: exeURL.path,
            hasEmbeddedCLI: FileManager.default.isExecutableFile(atPath: bundleURL.appending(path: "Contents/MacOS/cloak").path),
            binarySHA256: sha256Hex(of: exeURL), cdHash: cdHash, teamID: teamID,
            signaturePosture: posture, pqPublicKeyFingerprint: pqFP
        )
    }

    private static func readSigningInfo(at bundleURL: URL, useCurrentProcessCode: Bool) -> (String?, String?, SignaturePosture) {
        var staticCode: SecStaticCode?
        if useCurrentProcessCode {
            var code: SecCode?
            if SecCodeCopySelf([], &code) == errSecSuccess, let code { _ = SecCodeCopyStaticCode(code, [], &staticCode) }
        }
        if staticCode == nil { _ = SecStaticCodeCreateWithPath(bundleURL as CFURL, [], &staticCode) }
        guard let staticCode else { return (nil, nil, .unsigned) }
        let validity = SecStaticCodeCheckValidity(staticCode, [], nil)
        if validity == errSecCSUnsigned { return (nil, nil, .unsigned) }
        var cfInfo: CFDictionary?
        guard SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &cfInfo) == errSecSuccess,
              let dict = cfInfo as? [String: Any]
        else { return (nil, nil, validity == errSecSuccess ? .unsigned : .invalid(validity)) }
        let cdHash = (dict[kSecCodeInfoUnique as String] as? Data)?.map { String(format: "%02x", $0) }.joined()
        let teamID = dict[kSecCodeInfoTeamIdentifier as String] as? String
        let isAdhoc = (((dict[kSecCodeInfoFlags as String] as? NSNumber)?.uint32Value ?? 0) & 0x0002) != 0
        let posture: SignaturePosture = if validity != errSecSuccess { .invalid(validity) }
            else if cdHash == nil { .unsigned }
            else if isAdhoc || teamID == nil { .adhoc }
            else if teamID == expectedTeamID { .trustedTeam(teamID!) }
            else { .otherTeam(teamID!) }
        return (cdHash, teamID, posture)
    }
}
