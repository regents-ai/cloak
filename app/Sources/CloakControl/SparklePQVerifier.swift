import Foundation

/// Three-stage strict ML-DSA-65 verification for Sparkle 2.9+ updates (DMG, LZMA delta, and staged `Cloak.app`).
public enum SparklePQVerifier {
    public typealias FetchHandler = @Sendable (URL) async throws -> Data
    public typealias CodeVerifier = @Sendable (URL) async -> ReleaseVerification

    public static let allowedDownloadHost = "github.com", maxSidecarBytes = 262_144
    public static let allowedRedirectHosts: Set<String> = ["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"]

    public struct ReleaseEndpoint: Equatable, Sendable {
        public let tag: String
        public let filename: String
        public let releaseBaseURL: URL
        public let isDelta: Bool
        public let deltaToBuild: String?
        public let deltaFromBuild: String?

        public var expectedDMGFilename: String { "Regents-Cloak-\(tag).dmg" }
        public var checksumsURL: URL { releaseBaseURL.appending(path: "checksums.json") }
        public var checksumsSigURL: URL { releaseBaseURL.appending(path: "checksums.json.mldsa65.sig") }
        public var sha256SumsURL: URL { releaseBaseURL.appending(path: "SHA256SUMS.txt") }
        public var sha256SumsSigURL: URL { releaseBaseURL.appending(path: "SHA256SUMS.txt.mldsa65.sig") }

        public init(
            tag: String,
            filename: String,
            releaseBaseURL: URL,
            isDelta: Bool = false,
            deltaToBuild: String? = nil,
            deltaFromBuild: String? = nil
        ) {
            self.tag = tag
            self.filename = filename
            self.releaseBaseURL = releaseBaseURL
            self.isDelta = isDelta
            self.deltaToBuild = deltaToBuild
            self.deltaFromBuild = deltaFromBuild
        }
    }

    public struct VerifiedManifest: Equatable, Sendable {
        public let endpoint: ReleaseEndpoint, checksums: PostQuantumReleaseSignature.ReleaseChecksums
        public let sha256ByFilename: [String: String], keyFingerprintSHA256: String
    }

    public enum VerificationError: Error, Equatable, LocalizedError, Sendable {
        case missingReleasePublicKey
        case untrustedUpdateURL(String), httpFailure(String, Int), sidecarTooLarge(String, Int), disallowedRedirect(String)
        case signatureInvalid(String), manifestBindingMismatch(String), malformedSHA256Sums(String)
        case unlistedArtifact(String), artifactNotFound(String), artifactDigestMismatch(filename: String, expected: String, actual: String), stagedBundleMismatch(String)
        public var errorDescription: String? {
            switch self {
            case .missingReleasePublicKey: "This build is missing a valid pinned ML-DSA-65 release signing key."
            case .untrustedUpdateURL(let d): "Untrusted Sparkle update URL: \(d)"
            case .httpFailure(let f, let c): "Could not fetch \(f) for ML-DSA-65 verification (HTTP \(c))."
            case .sidecarTooLarge(let f, let n): "Release metadata \(f) exceeded size limit (\(n) bytes)."
            case .disallowedRedirect(let h): "Blocked redirect to untrusted host \(h) during ML-DSA-65 check."
            case .signatureInvalid(let f): "ML-DSA-65 signature verification failed for \(f)."
            case .manifestBindingMismatch(let d): "Signed release manifest mismatch: \(d)"
            case .malformedSHA256Sums(let d): "Malformed SHA256SUMS.txt: \(d)"
            case .unlistedArtifact(let f): "Update artifact \(f) is not listed in signed SHA256SUMS.txt."
            case .artifactNotFound(let d): "Could not locate \(d) for ML-DSA-65 byte verification."
            case .artifactDigestMismatch(let f, let e, let a): "SHA-256 mismatch for \(f) (expected \(e.prefix(12))…, got \(a.prefix(12))…)."
            case .stagedBundleMismatch(let d): "Staged Cloak.app failed ML-DSA-65 check: \(d)"
            }
        }
    }

    public static func requirePinnedPublicKey(_ raw: String?) throws -> String {
        let key = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !key.isEmpty, (try? PostQuantumReleaseSignature.publicKeyFingerprint(publicKeyBase64: key)) != nil else {
            throw VerificationError.missingReleasePublicKey
        }
        return key
    }

    public static func parseReleaseEndpoint(from fileURL: URL?) throws -> ReleaseEndpoint {
        guard let url = fileURL else { throw VerificationError.untrustedUpdateURL("missing enclosure URL") }
        let p = url.pathComponents
        guard url.scheme?.lowercased() == "https",
              url.host?.lowercased() == allowedDownloadHost,
              url.query == nil,
              url.fragment == nil,
              p.count == 7,
              p[0...4] == ["/", "regents-ai", "cloak", "releases", "download"],
              !p[5].isEmpty,
              !p[5].contains("..")
        else { throw VerificationError.untrustedUpdateURL(url.absoluteString) }
        let tag = p[5]
        let filename = p[6]
        let baseURL = url.deletingLastPathComponent()
        if filename == "Regents-Cloak-\(tag).dmg" {
            return ReleaseEndpoint(tag: tag, filename: filename, releaseBaseURL: baseURL)
        }
        if let delta = parseDeltaBuilds(from: filename) {
            return ReleaseEndpoint(
                tag: tag,
                filename: filename,
                releaseBaseURL: baseURL,
                isDelta: true,
                deltaToBuild: delta.toBuild,
                deltaFromBuild: delta.fromBuild
            )
        }
        throw VerificationError.untrustedUpdateURL(url.absoluteString)
    }

    private static func parseDeltaBuilds(from filename: String) -> (toBuild: String, fromBuild: String)? {
        guard filename.hasPrefix("Cloak"), filename.hasSuffix(".delta") else { return nil }
        let stem = filename.dropFirst("Cloak".count).dropLast(".delta".count)
        let parts = stem.split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 2 else { return nil }
        let toBuild = String(parts[0])
        let fromBuild = String(parts[1])
        guard !toBuild.isEmpty,
              !fromBuild.isEmpty,
              toBuild != fromBuild,
              toBuild.allSatisfy(\.isASCII),
              fromBuild.allSatisfy(\.isASCII),
              toBuild.allSatisfy(\.isNumber),
              fromBuild.allSatisfy(\.isNumber)
        else { return nil }
        return (toBuild, fromBuild)
    }

    public static func parseSHA256Sums(_ text: String) throws -> [String: String] {
        var map: [String: String] = [:]
        for raw in text.split(whereSeparator: \.isNewline) {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty || line.hasPrefix("#") { continue }
            let f = line.split(maxSplits: 1, omittingEmptySubsequences: true, whereSeparator: \.isWhitespace)
            let hex = f.first.map { String($0).lowercased() } ?? ""
            let name = f.count == 2 ? String(f[1]).trimmingCharacters(in: .whitespaces).trimmingCharacters(in: CharacterSet(charactersIn: "*")) : ""
            guard f.count == 2, hex.count == 64, hex.unicodeScalars.allSatisfy({ ("0"..."9").contains($0) || ("a"..."f").contains($0) }), !name.isEmpty else {
                throw VerificationError.malformedSHA256Sums("invalid entry")
            }
            map[name] = hex
        }
        guard !map.isEmpty else { throw VerificationError.malformedSHA256Sums("no entries") }
        return map
    }

    public static func verifyManifest(
        fileURL: URL?, displayVersion: String, build: String, deltaFilename: String? = nil,
        publicKeyBase64: String, fetch: FetchHandler = defaultFetch
    ) async throws -> VerifiedManifest {
        let ep = try parseReleaseEndpoint(from: fileURL), fp = try PostQuantumReleaseSignature.publicKeyFingerprint(publicKeyBase64: publicKeyBase64)
        async let cD = fetch(ep.checksumsURL); async let cS = fetch(ep.checksumsSigURL)
        async let sD = fetch(ep.sha256SumsURL); async let sS = fetch(ep.sha256SumsSigURL)
        let (cData, cSigData, sData, sSigData) = try await (cD, cS, sD, sS)
        guard let cSig = String(data: cSigData, encoding: .utf8), (try? PostQuantumReleaseSignature.verify(payload: cData, signatureBase64: cSig, publicKeyBase64: publicKeyBase64)) == true else {
            throw VerificationError.signatureInvalid("checksums.json")
        }
        guard let sSig = String(data: sSigData, encoding: .utf8), (try? PostQuantumReleaseSignature.verify(payload: sData, signatureBase64: sSig, publicKeyBase64: publicKeyBase64)) == true else {
            throw VerificationError.signatureInvalid("SHA256SUMS.txt")
        }
        guard let cs = try? JSONDecoder().decode(PostQuantumReleaseSignature.ReleaseChecksums.self, from: cData),
              cs.tag == ep.tag,
              cs.release == displayVersion,
              cs.build == build,
              cs.teamID == ReleaseVerification.expectedTeamID,
              cs.dmgFilename == ep.expectedDMGFilename
        else { throw VerificationError.manifestBindingMismatch("tag/version/build/team mismatch") }
        if ep.isDelta, ep.deltaToBuild != build {
            throw VerificationError.manifestBindingMismatch("delta build mismatch")
        }
        guard let sumsText = String(data: sData, encoding: .utf8) else {
            throw VerificationError.malformedSHA256Sums("non-UTF8")
        }
        let shaMap = try parseSHA256Sums(sumsText)
        guard shaMap[cs.dmgFilename] == cs.dmgSHA256.lowercased() else {
            throw VerificationError.manifestBindingMismatch("DMG digest disagrees with SHA256SUMS.txt")
        }
        if ep.isDelta, shaMap[ep.filename] == nil {
            throw VerificationError.unlistedArtifact(ep.filename)
        }
        if let d = deltaFilename, !d.isEmpty, shaMap[d] == nil {
            throw VerificationError.unlistedArtifact(d)
        }
        return VerifiedManifest(endpoint: ep, checksums: cs, sha256ByFilename: shaMap, keyFingerprintSHA256: fp)
    }

    public static func verifyDownloadedArchive(filename: String, manifest: VerifiedManifest, sparkleCacheRoot: URL) throws -> URL {
        guard let expected = manifest.sha256ByFilename[filename] else { throw VerificationError.unlistedArtifact(filename) }
        guard let file = newest(under: sparkleCacheRoot.appending(path: "PersistentDownloads"), skip: nil, match: { $0.lastPathComponent == filename && !$0.hasDirectoryPath }),
              let actual = PostQuantumReleaseSignature.sha256Hex(ofFileAt: file)?.lowercased()
        else { throw VerificationError.artifactNotFound(filename) }
        guard actual == expected, filename != manifest.checksums.dmgFilename || actual == manifest.checksums.dmgSHA256.lowercased() else {
            throw VerificationError.artifactDigestMismatch(filename: filename, expected: expected, actual: actual)
        }
        return file
    }

    public static func verifyDownloadedArchive(filenames: [String], manifest: VerifiedManifest, sparkleCacheRoot: URL) throws -> URL {
        let candidates = filenames.filter { !$0.isEmpty }
        guard !candidates.isEmpty else { throw VerificationError.artifactNotFound("downloaded archive") }
        var lastMissing: Error = VerificationError.artifactNotFound(candidates[0])
        for name in candidates {
            do { return try verifyDownloadedArchive(filename: name, manifest: manifest, sparkleCacheRoot: sparkleCacheRoot) }
            catch VerificationError.artifactNotFound { lastMissing = VerificationError.artifactNotFound(name) }
        }
        throw lastMissing
    }

    public static func verifyStagedAppBundle(manifest: VerifiedManifest, sparkleCacheRoot: URL, codeVerifier: CodeVerifier = { await ReleaseVerification.inspectBundle(at: $0) }) async throws -> URL {
        let fm = FileManager.default
        guard let appURL = newest(under: sparkleCacheRoot, skip: "PersistentDownloads", match: {
            $0.pathExtension == "app" && fm.fileExists(atPath: $0.appending(path: "Contents/MacOS/RegentsCloak").path)
        }) else { throw VerificationError.artifactNotFound("staged Cloak.app") }
        guard let actual = PostQuantumReleaseSignature.sha256Hex(ofFileAt: appURL.appending(path: "Contents/MacOS/RegentsCloak"))?.lowercased() else {
            throw VerificationError.stagedBundleMismatch("unreadable RegentsCloak executable")
        }
        let expected = manifest.checksums.appBinarySHA256.lowercased()
        guard actual == expected else { throw VerificationError.artifactDigestMismatch(filename: "Cloak.app/Contents/MacOS/RegentsCloak", expected: expected, actual: actual) }
        let info = await codeVerifier(appURL)
        guard info.signaturePosture == .trustedTeam(manifest.checksums.teamID), info.teamID == manifest.checksums.teamID,
              info.cdHash?.lowercased() == manifest.checksums.cdhash.lowercased()
        else { throw VerificationError.stagedBundleMismatch("CDHash or TeamIdentifier mismatch") }
        return appURL
    }

    public static func sparkleCacheRoot(for bundle: Bundle = .main) -> URL {
        (FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first ?? FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Caches"))
            .appending(path: bundle.bundleIdentifier ?? "sh.regents.cloak").appending(path: "org.sparkle-project.Sparkle")
    }

    private final class RedirectGuard: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ s: URLSession, task: URLSessionTask, willPerformHTTPRedirection r: HTTPURLResponse, newRequest req: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
            let ok = req.url.map { $0.scheme?.lowercased() == "https" && allowedRedirectHosts.contains($0.host?.lowercased() ?? "") } ?? false
            completionHandler(ok ? req : nil)
        }
    }

    public static func defaultFetch(_ url: URL) async throws -> Data {
        try await defaultFetch(url, maxBytes: maxSidecarBytes)
    }

    public static func defaultFetch(_ url: URL, maxBytes: Int) async throws -> Data {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.requestCachePolicy = .reloadIgnoringLocalCacheData; cfg.httpCookieStorage = nil; cfg.httpShouldSetCookies = false
        cfg.timeoutIntervalForRequest = 15; cfg.timeoutIntervalForResource = 20
        let session = URLSession(configuration: cfg, delegate: RedirectGuard(), delegateQueue: nil); defer { session.finishTasksAndInvalidate() }
        var req = URLRequest(url: url); req.setValue("curl/8.7.1", forHTTPHeaderField: "User-Agent")
        let (data, resp) = try await session.data(for: req)
        guard let http = resp as? HTTPURLResponse else { throw VerificationError.httpFailure(url.lastPathComponent, 0) }
        if (300...399).contains(http.statusCode) { throw VerificationError.disallowedRedirect(http.value(forHTTPHeaderField: "Location") ?? "unknown") }
        guard http.statusCode == 200 else { throw VerificationError.httpFailure(url.lastPathComponent, http.statusCode) }
        guard data.count <= maxBytes else { throw VerificationError.sidecarTooLarge(url.lastPathComponent, data.count) }
        return data
    }

    private static func newest(under dir: URL, skip: String?, match: (URL) -> Bool) -> URL? {
        guard let items = FileManager.default.enumerator(at: dir, includingPropertiesForKeys: [.contentModificationDateKey]) else { return nil }
        var best: (URL, Date)?
        for case let u as URL in items {
            if let skip, u.lastPathComponent == skip { items.skipDescendants(); continue }
            if u.pathExtension == "app" { items.skipDescendants() }
            guard match(u) else { continue }
            let d = (try? u.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            if best == nil || d > best!.1 { best = (u, d) }
        }
        return best?.0
    }
}
