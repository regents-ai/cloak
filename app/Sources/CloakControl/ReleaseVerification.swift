import CryptoKit
import Foundation
import Security

/// Live on-disk cryptographic identity of the running Cloak bundle:
/// its Mach-O executable SHA-256, Apple Code Directory hash (`CDHash`),
/// local static signature validity (`SecStaticCodeCheckValidity`), Developer ID
/// Team Identifier, and pinned FIPS 204 ML-DSA-65 post-quantum release key
/// fingerprint, plus copy-paste macOS Terminal commands so users can
/// independently verify the build using built-in OS tools (`shasum`, `codesign`,
/// `spctl`, and `cloak verify-release`) rather than trusting the app alone.
public struct ReleaseVerification: Equatable, Sendable {
    public enum SignaturePosture: Equatable, Sendable {
        case unsigned
        case invalid(OSStatus)
        case adhoc
        case trustedTeam(String)
        case otherTeam(String)

        public var isTrustedDeveloperID: Bool {
            if case .trustedTeam = self { return true }
            return false
        }

        public var isSignedAndValid: Bool {
            switch self {
            case .adhoc, .trustedTeam, .otherTeam: true
            case .unsigned, .invalid: false
            }
        }

        public var pillTitle: String {
            switch self {
            case .trustedTeam(let team): "Team \(team)"
            case .otherTeam(let team): "Team \(team)"
            case .adhoc: "Ad-hoc (Dev)"
            case .invalid(let status): "Invalid (\(status))"
            case .unsigned: "Unsigned"
            }
        }
    }

    public static let expectedTeamID = "367G3Z7G3J"
    // Literal addresses, so each one always parses.
    public static let githubReleasesURL = URL(string: "https://github.com/regents-ai/cloak/releases")!
    public static let websiteInstallURL = URL(string: "https://regents.sh/cloak/install")!

    public let releaseVersion: String
    public let buildNumber: String
    public let appPath: String
    public let binaryPath: String
    public let hasEmbeddedCLI: Bool
    public let binarySHA256: String?
    public let cdHash: String?
    public let teamID: String?
    public let signaturePosture: SignaturePosture
    public let pqPublicKeyFingerprint: String?

    public init(
        releaseVersion: String,
        buildNumber: String,
        appPath: String,
        binaryPath: String,
        hasEmbeddedCLI: Bool,
        binarySHA256: String?,
        cdHash: String?,
        teamID: String?,
        signaturePosture: SignaturePosture,
        pqPublicKeyFingerprint: String?
    ) {
        self.releaseVersion = releaseVersion
        self.buildNumber = buildNumber
        self.appPath = appPath
        self.binaryPath = binaryPath
        self.hasEmbeddedCLI = hasEmbeddedCLI
        self.binarySHA256 = binarySHA256
        self.cdHash = cdHash
        self.teamID = teamID
        self.signaturePosture = signaturePosture
        self.pqPublicKeyFingerprint = pqPublicKeyFingerprint
    }

    public var releaseTag: String {
        "\(releaseVersion)-\(buildNumber)"
    }

    public var quotedAppPath: String {
        "\"\(appPath)\""
    }

    public var quotedBinaryPath: String {
        "\"\(binaryPath)\""
    }

    public var quotedCLIPath: String {
        "\"\(appPath)/Contents/MacOS/cloak\""
    }

    /// Built-in macOS Terminal commands users can run independently to verify
    /// this installation and the matching DMG against GitHub Releases and
    /// regents.sh/cloak/install.
    public var verificationCommands: [(label: String, command: String)] {
        let dmgName = "Regents-Cloak-\(releaseTag).dmg"
        var commands: [(label: String, command: String)] = [
            ("App fingerprint", "shasum -a 256 \(quotedBinaryPath)"),
            ("Download fingerprint", "shasum -a 256 ~/Downloads/\(dmgName)"),
            ("Apple signature", "codesign -dvv --strict \(quotedAppPath)"),
            ("Notarization", "spctl --assess --type execute -vv \(quotedAppPath)"),
        ]
        if hasEmbeddedCLI {
            if pqPublicKeyFingerprint != nil {
                commands.append((
                    "Release signature",
                    "\(quotedCLIPath) verify-release --checksums ~/Downloads/checksums.json --signature ~/Downloads/checksums.json.mldsa65.sig --dmg ~/Downloads/\(dmgName)"
                ))
            } else {
                commands.append((
                    "Release signature (supply key)",
                    "\(quotedCLIPath) verify-release --checksums ~/Downloads/checksums.json --signature ~/Downloads/checksums.json.mldsa65.sig --public-key <RELEASE_KEY_BASE64> --dmg ~/Downloads/\(dmgName)"
                ))
            }
        }
        return commands
    }

    /// Computes SHA-256 hex digest of any file using streaming 1 MiB chunks.
    public static func sha256Hex(of fileURL: URL) -> String? {
        PostQuantumReleaseSignature.sha256Hex(ofFileAt: fileURL)
    }

    /// Inspects the running `Bundle.main` off the main actor.
    @concurrent public static func inspectCurrentBundle() async -> ReleaseVerification {
        inspect(bundle: .main, fallbackURL: Bundle.main.bundleURL, useCurrentProcessCode: true)
    }

    /// Inspects an `.app` bundle or Mach-O URL on disk off the main actor.
    @concurrent public static func inspectBundle(at url: URL) async -> ReleaseVerification {
        inspect(bundle: Bundle(url: url), fallbackURL: url, useCurrentProcessCode: false)
    }

    private static func inspect(
        bundle: Bundle?,
        fallbackURL: URL,
        useCurrentProcessCode: Bool
    ) -> ReleaseVerification {
        let info = bundle?.infoDictionary
        let release = (info?["CFBundleShortVersionString"] as? String) ?? "dev"
        let build = (info?["CFBundleVersion"] as? String) ?? "0"
        let bundleURL = bundle?.bundleURL ?? fallbackURL
        let executableURL = bundle?.executableURL
            ?? (bundleURL.pathExtension == "app"
                ? bundleURL.appending(path: "Contents/MacOS/RegentsCloak")
                : fallbackURL)
        let cliURL = bundleURL.appending(path: "Contents/MacOS/cloak")
        let hasEmbeddedCLI = FileManager.default.isExecutableFile(atPath: cliURL.path)
        let binarySHA256 = sha256Hex(of: executableURL)
        let targetForSigning = bundle?.bundleURL ?? fallbackURL
        let (cdHash, teamID, signaturePosture) = readSigningInfo(
            at: targetForSigning,
            useCurrentProcessCode: useCurrentProcessCode)
        let pqKey = (info?["RegentsPQReleasePublicKey"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let pqFingerprint = pqKey.flatMap { key in
            key.isEmpty ? nil : try? PostQuantumReleaseSignature.publicKeyFingerprint(publicKeyBase64: key)
        }
        return ReleaseVerification(
            releaseVersion: release,
            buildNumber: build,
            appPath: bundleURL.path,
            binaryPath: executableURL.path,
            hasEmbeddedCLI: hasEmbeddedCLI,
            binarySHA256: binarySHA256,
            cdHash: cdHash,
            teamID: teamID,
            signaturePosture: signaturePosture,
            pqPublicKeyFingerprint: pqFingerprint
        )
    }

    private static func readSigningInfo(
        at bundleURL: URL,
        useCurrentProcessCode: Bool
    ) -> (cdHash: String?, teamID: String?, posture: SignaturePosture) {
        var staticCode: SecStaticCode?
        if useCurrentProcessCode {
            var code: SecCode?
            if SecCodeCopySelf([], &code) == errSecSuccess, let code {
                _ = SecCodeCopyStaticCode(code, [], &staticCode)
            }
        }
        if staticCode == nil {
            _ = SecStaticCodeCreateWithPath(bundleURL as CFURL, [], &staticCode)
        }
        guard let staticCode else { return (nil, nil, .unsigned) }

        let validity = SecStaticCodeCheckValidity(staticCode, [], nil)
        if validity == errSecCSUnsigned {
            return (nil, nil, .unsigned)
        }

        var cfInfo: CFDictionary?
        let flags = SecCSFlags(rawValue: kSecCSSigningInformation)
        let infoStatus = SecCodeCopySigningInformation(staticCode, flags, &cfInfo)
        guard infoStatus == errSecSuccess, let dict = cfInfo as? [String: Any] else {
            return (nil, nil, validity == errSecSuccess ? .unsigned : .invalid(validity))
        }

        let cdHash = (dict[kSecCodeInfoUnique as String] as? Data)?
            .map { String(format: "%02x", $0) }
            .joined()
        let teamID = dict[kSecCodeInfoTeamIdentifier as String] as? String
        let flagsRaw = (dict[kSecCodeInfoFlags as String] as? NSNumber)?.uint32Value ?? 0
        let adhocFlag: UInt32 = 0x0002 // kSecCodeSignatureAdhoc
        let isAdhoc = (flagsRaw & adhocFlag) != 0

        let posture: SignaturePosture
        if validity != errSecSuccess {
            posture = .invalid(validity)
        } else if cdHash == nil {
            posture = .unsigned
        } else if isAdhoc || teamID == nil {
            posture = .adhoc
        } else if teamID == expectedTeamID {
            posture = .trustedTeam(teamID!)
        } else {
            posture = .otherTeam(teamID!)
        }
        return (cdHash, teamID, posture)
    }
}
