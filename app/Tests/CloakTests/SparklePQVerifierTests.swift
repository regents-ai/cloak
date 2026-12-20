@testable import CloakControl
import Foundation
import Testing

@Suite("SparklePQVerifier")
struct SparklePQVerifierTests {
    private func signedRelease(dmg: Data = Data("dmg".utf8), delta: Data = Data("delta".utf8), bin: Data = Data("macho".utf8)) throws
        -> (kp: PostQuantumReleaseSignature.Keypair, url: URL, files: [String: Data], deltaName: String, cdhash: String) {
        let kp = try PostQuantumReleaseSignature.generateKeypair(), cdhash = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678", tag = "0.9.7-600"
        let tmp = FileManager.default.temporaryDirectory.appending(path: "pq-t-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: tmp) }
        let dF = tmp.appending(path: "d"), lF = tmp.appending(path: "l"), bF = tmp.appending(path: "b")
        try dmg.write(to: dF); try delta.write(to: lF); try bin.write(to: bF)
        let dH = try #require(PostQuantumReleaseSignature.sha256Hex(ofFileAt: dF)), lH = try #require(PostQuantumReleaseSignature.sha256Hex(ofFileAt: lF)), bH = try #require(PostQuantumReleaseSignature.sha256Hex(ofFileAt: bF))
        let dmgName = "Regents-Cloak-\(tag).dmg", deltaName = "Regents-Cloak-\(tag)-from-594.delta"
        let cJSON = Data("{\"tag\":\"\(tag)\",\"release\":\"0.9.7\",\"build\":\"600\",\"dmg_filename\":\"\(dmgName)\",\"dmg_sha256\":\"\(dH)\",\"app_binary_sha256\":\"\(bH)\",\"cdhash\":\"\(cdhash)\",\"team_id\":\"\(ReleaseVerification.expectedTeamID)\"}".utf8)
        let sTxt = Data("# Regents Cloak\n\(dH)  \(dmgName)\n\(lH)  \(deltaName)\n".utf8)
        let cSig = Data(try PostQuantumReleaseSignature.sign(payload: cJSON, seedBase64: kp.seedBase64).utf8), sSig = Data(try PostQuantumReleaseSignature.sign(payload: sTxt, seedBase64: kp.seedBase64).utf8)
        return (kp, URL(string: "https://github.com/regents-ai/cloak/releases/download/\(tag)/\(dmgName)")!,
                ["checksums.json": cJSON, "checksums.json.mldsa65.sig": cSig, "SHA256SUMS.txt": sTxt, "SHA256SUMS.txt.mldsa65.sig": sSig], deltaName, cdhash)
    }

    @Test("Verifies valid ML-DSA-65 release across Stages 1, 2 (DMG & delta), and 3 (staged Cloak.app) and fails closed on tampering")
    func verifiesAndFailsClosed() async throws {
        let dmg = Data("valid-dmg".utf8), delta = Data("valid-delta".utf8), bin = Data("valid-macho".utf8), rel = try signedRelease(dmg: dmg, delta: delta, bin: bin)
        let m = try await SparklePQVerifier.verifyManifest(fileURL: rel.url, displayVersion: "0.9.7", build: "600", deltaFilename: rel.deltaName, publicKeyBase64: rel.kp.publicKeyBase64, fetch: { rel.files[$0.lastPathComponent]! })
        let cache = FileManager.default.temporaryDirectory.appending(path: "spq-\(UUID().uuidString)"); defer { try? FileManager.default.removeItem(at: cache) }
        let dl = cache.appending(path: "PersistentDownloads/t"), st = cache.appending(path: "Installation/t/Cloak.app/Contents/MacOS")
        try FileManager.default.createDirectory(at: dl, withIntermediateDirectories: true); try FileManager.default.createDirectory(at: st, withIntermediateDirectories: true)
        try dmg.write(to: dl.appending(path: m.checksums.dmgFilename)); try delta.write(to: dl.appending(path: rel.deltaName)); try bin.write(to: st.appending(path: "RegentsCloak"))
        _ = try SparklePQVerifier.verifyDownloadedArchive(filename: m.checksums.dmgFilename, manifest: m, sparkleCacheRoot: cache)
        _ = try SparklePQVerifier.verifyDownloadedArchive(filename: rel.deltaName, manifest: m, sparkleCacheRoot: cache)
        let ok = ReleaseVerification(releaseVersion: "0.9.7", buildNumber: "600", appPath: st.path, binaryPath: st.appending(path: "RegentsCloak").path, hasEmbeddedCLI: true, binarySHA256: m.checksums.appBinarySHA256, cdHash: rel.cdhash, teamID: ReleaseVerification.expectedTeamID, signaturePosture: .trustedTeam(ReleaseVerification.expectedTeamID), pqPublicKeyFingerprint: rel.kp.keyFingerprintSHA256)
        _ = try await SparklePQVerifier.verifyStagedAppBundle(manifest: m, sparkleCacheRoot: cache, codeVerifier: { _ in ok })
        for bad in ["http://github.com/regents-ai/cloak/releases/download/0.9.7-600/Regents-Cloak-0.9.7-600.dmg", "https://evil.example/regents-ai/cloak/releases/download/0.9.7-600/Regents-Cloak-0.9.7-600.dmg", "https://github.com/regents-ai/cloak/releases/download/0.9.7-600/wrong.dmg"] {
            #expect(throws: SparklePQVerifier.VerificationError.self) { _ = try SparklePQVerifier.parseReleaseEndpoint(from: URL(string: bad)) }
        }
        let other = try PostQuantumReleaseSignature.generateKeypair()
        await #expect(throws: SparklePQVerifier.VerificationError.signatureInvalid("checksums.json")) { _ = try await SparklePQVerifier.verifyManifest(fileURL: rel.url, displayVersion: "0.9.7", build: "600", publicKeyBase64: other.publicKeyBase64, fetch: { rel.files[$0.lastPathComponent]! }) }
        await #expect(throws: SparklePQVerifier.VerificationError.manifestBindingMismatch("tag/version/build/team mismatch")) { _ = try await SparklePQVerifier.verifyManifest(fileURL: rel.url, displayVersion: "0.9.7", build: "601", publicKeyBase64: rel.kp.publicKeyBase64, fetch: { rel.files[$0.lastPathComponent]! }) }
        await #expect(throws: SparklePQVerifier.VerificationError.unlistedArtifact("missing.delta")) { _ = try await SparklePQVerifier.verifyManifest(fileURL: rel.url, displayVersion: "0.9.7", build: "600", deltaFilename: "missing.delta", publicKeyBase64: rel.kp.publicKeyBase64, fetch: { rel.files[$0.lastPathComponent]! }) }
        try Data("tampered".utf8).write(to: dl.appending(path: m.checksums.dmgFilename)); try Data("tampered".utf8).write(to: st.appending(path: "RegentsCloak"))
        #expect(throws: SparklePQVerifier.VerificationError.self) { _ = try SparklePQVerifier.verifyDownloadedArchive(filename: m.checksums.dmgFilename, manifest: m, sparkleCacheRoot: cache) }
        await #expect(throws: SparklePQVerifier.VerificationError.self) { _ = try await SparklePQVerifier.verifyStagedAppBundle(manifest: m, sparkleCacheRoot: cache) }
    }

    @Test("verifyDownloadedArchive verifies delta-only downloads and fails closed on tampered delta")
    func verifiesDeltaOnlyAndRejectsTamperedDelta() async throws {
        let dmg = Data("valid-dmg-2".utf8), delta = Data("valid-delta-2".utf8), rel = try signedRelease(dmg: dmg, delta: delta)
        let m = try await SparklePQVerifier.verifyManifest(fileURL: rel.url, displayVersion: "0.9.7", build: "600", deltaFilename: rel.deltaName, publicKeyBase64: rel.kp.publicKeyBase64, fetch: { rel.files[$0.lastPathComponent]! })
        let cache = FileManager.default.temporaryDirectory.appending(path: "spq-delta-\(UUID().uuidString)"); defer { try? FileManager.default.removeItem(at: cache) }
        let dl = cache.appending(path: "PersistentDownloads/t"); try FileManager.default.createDirectory(at: dl, withIntermediateDirectories: true)
        try delta.write(to: dl.appending(path: rel.deltaName))
        let verified = try SparklePQVerifier.verifyDownloadedArchive(filenames: [rel.deltaName, m.checksums.dmgFilename], manifest: m, sparkleCacheRoot: cache)
        #expect(verified.lastPathComponent == rel.deltaName)
        try dmg.write(to: dl.appending(path: m.checksums.dmgFilename))
        try Data("tampered-delta".utf8).write(to: dl.appending(path: rel.deltaName))
        #expect(throws: SparklePQVerifier.VerificationError.self) {
            _ = try SparklePQVerifier.verifyDownloadedArchive(filenames: [rel.deltaName, m.checksums.dmgFilename], manifest: m, sparkleCacheRoot: cache)
        }
    }

    private func signedDeltaRelease(
        tag: String = "0.11.8-1658",
        displayVersion: String = "0.11.8",
        build: String = "1658",
        deltaFilename: String = "Cloak1658-1657.delta",
        includeDeltaInSums: Bool = true,
        dmg: Data = Data("dmg-1658".utf8),
        delta: Data = Data("delta-1658-from-1657".utf8),
        bin: Data = Data("macho-1658".utf8)
    ) throws -> (kp: PostQuantumReleaseSignature.Keypair, deltaURL: URL, dmgURL: URL, files: [String: Data], cdhash: String) {
        let kp = try PostQuantumReleaseSignature.generateKeypair()
        let cdhash = "0123456789abcdef0123456789abcdef01234567"
        let tmp = FileManager.default.temporaryDirectory.appending(path: "pq-d-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmp) }
        let dF = tmp.appending(path: "d")
        let lF = tmp.appending(path: "l")
        let bF = tmp.appending(path: "b")
        try dmg.write(to: dF)
        try delta.write(to: lF)
        try bin.write(to: bF)
        let dH = try #require(PostQuantumReleaseSignature.sha256Hex(ofFileAt: dF))
        let lH = try #require(PostQuantumReleaseSignature.sha256Hex(ofFileAt: lF))
        let bH = try #require(PostQuantumReleaseSignature.sha256Hex(ofFileAt: bF))
        let dmgName = "Regents-Cloak-\(tag).dmg"
        let cJSON = Data(
            "{\"tag\":\"\(tag)\",\"release\":\"\(displayVersion)\",\"build\":\"\(build)\",\"dmg_filename\":\"\(dmgName)\",\"dmg_sha256\":\"\(dH)\",\"app_binary_sha256\":\"\(bH)\",\"cdhash\":\"\(cdhash)\",\"team_id\":\"\(ReleaseVerification.expectedTeamID)\"}"
                .utf8
        )
        var sums = "# Regents Cloak\n\(dH)  \(dmgName)\n"
        if includeDeltaInSums {
            sums += "\(lH)  \(deltaFilename)\n"
        }
        let sTxt = Data(sums.utf8)
        let cSig = Data(try PostQuantumReleaseSignature.sign(payload: cJSON, seedBase64: kp.seedBase64).utf8)
        let sSig = Data(try PostQuantumReleaseSignature.sign(payload: sTxt, seedBase64: kp.seedBase64).utf8)
        let base = "https://github.com/regents-ai/cloak/releases/download/\(tag)"
        return (
            kp,
            URL(string: "\(base)/\(deltaFilename)")!,
            URL(string: "\(base)/\(dmgName)")!,
            [
                "checksums.json": cJSON,
                "checksums.json.mldsa65.sig": cSig,
                "SHA256SUMS.txt": sTxt,
                "SHA256SUMS.txt.mldsa65.sig": sSig,
            ],
            cdhash
        )
    }

    @Test("Sparkle .delta endpoint parses validly and rejects malformed delta URLs")
    func parsesDeltaEndpointsStrictly() throws {
        let validURL = URL(string: "https://github.com/regents-ai/cloak/releases/download/0.11.8-1658/Cloak1658-1657.delta")
        let ep = try SparklePQVerifier.parseReleaseEndpoint(from: validURL)
        #expect(ep.isDelta)
        #expect(ep.tag == "0.11.8-1658")
        #expect(ep.filename == "Cloak1658-1657.delta")
        #expect(ep.expectedDMGFilename == "Regents-Cloak-0.11.8-1658.dmg")
        #expect(ep.deltaToBuild == "1658")
        #expect(ep.deltaFromBuild == "1657")

        for bad in [
            "https://github.com/regents-ai/cloak/releases/download/0.11.8-1658/Cloak1658-1658.delta",
            "https://github.com/regents-ai/cloak/releases/download/0.11.8-1658/Cloak1658.delta",
            "https://github.com/regents-ai/cloak/releases/download/0.11.8-1658/Cloak-1658-1657.delta",
            "https://github.com/regents-ai/cloak/releases/download/0.11.8-1658/Cloak1658-1657.delta?x=1",
            "https://evil.example/regents-ai/cloak/releases/download/0.11.8-1658/Cloak1658-1657.delta",
        ] {
            #expect(throws: SparklePQVerifier.VerificationError.self) {
                _ = try SparklePQVerifier.parseReleaseEndpoint(from: URL(string: bad))
            }
        }
    }

    @Test("ML-DSA-65 Stage 1 & 2 verify valid .delta, reject mismatched/missing/tampered .delta, and support full-DMG fallback")
    func verifiesDeltaManifestFallbackAndBlocksTampering() async throws {
        let dmg = Data("dmg-bytes-1658".utf8)
        let delta = Data("delta-bytes-1658".utf8)
        let rel = try signedDeltaRelease(dmg: dmg, delta: delta)

        // Stage 1 succeeds for a real Sparkle delta enclosure URL.
        let m = try await SparklePQVerifier.verifyManifest(
            fileURL: rel.deltaURL,
            displayVersion: "0.11.8",
            build: "1658",
            deltaFilename: "Cloak1658-1657.delta",
            publicKeyBase64: rel.kp.publicKeyBase64,
            fetch: { rel.files[$0.lastPathComponent]! }
        )
        #expect(m.endpoint.isDelta)
        #expect(m.checksums.dmgFilename == "Regents-Cloak-0.11.8-1658.dmg")

        // Stage 1 rejects a delta whose target build disagrees with the release build.
        let wrongBuildRel = try signedDeltaRelease(
            tag: "0.11.8-1658",
            build: "1658",
            deltaFilename: "Cloak1659-1657.delta"
        )
        await #expect(throws: SparklePQVerifier.VerificationError.manifestBindingMismatch("delta build mismatch")) {
            _ = try await SparklePQVerifier.verifyManifest(
                fileURL: wrongBuildRel.deltaURL,
                displayVersion: "0.11.8",
                build: "1658",
                deltaFilename: "Cloak1659-1657.delta",
                publicKeyBase64: wrongBuildRel.kp.publicKeyBase64,
                fetch: { wrongBuildRel.files[$0.lastPathComponent]! }
            )
        }

        // Stage 1 rejects a delta missing from signed SHA256SUMS.txt.
        let unlistedRel = try signedDeltaRelease(includeDeltaInSums: false)
        await #expect(throws: SparklePQVerifier.VerificationError.unlistedArtifact("Cloak1658-1657.delta")) {
            _ = try await SparklePQVerifier.verifyManifest(
                fileURL: unlistedRel.deltaURL,
                displayVersion: "0.11.8",
                build: "1658",
                deltaFilename: "Cloak1658-1657.delta",
                publicKeyBase64: unlistedRel.kp.publicKeyBase64,
                fetch: { unlistedRel.files[$0.lastPathComponent]! }
            )
        }

        // Stage 2: verifies valid .delta, supports full-DMG fallback, and blocks tampered .delta.
        let cache = FileManager.default.temporaryDirectory.appending(path: "spq-d2-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: cache) }
        let dl = cache.appending(path: "PersistentDownloads/t")
        try FileManager.default.createDirectory(at: dl, withIntermediateDirectories: true)

        // Fallback case: Sparkle fell back to downloading the full DMG instead of the delta.
        try dmg.write(to: dl.appending(path: m.checksums.dmgFilename))
        let fallbackVerified = try SparklePQVerifier.verifyDownloadedArchive(
            filenames: ["Cloak1658-1657.delta", m.checksums.dmgFilename],
            manifest: m,
            sparkleCacheRoot: cache
        )
        #expect(fallbackVerified.lastPathComponent == m.checksums.dmgFilename)

        // Delta case: valid .delta passes.
        try delta.write(to: dl.appending(path: "Cloak1658-1657.delta"))
        let deltaVerified = try SparklePQVerifier.verifyDownloadedArchive(
            filenames: ["Cloak1658-1657.delta", m.checksums.dmgFilename],
            manifest: m,
            sparkleCacheRoot: cache
        )
        #expect(deltaVerified.lastPathComponent == "Cloak1658-1657.delta")

        // Tampered .delta MUST fail (never silently fall through to DMG!).
        try Data("tampered-delta-payload".utf8).write(to: dl.appending(path: "Cloak1658-1657.delta"))
        #expect(throws: SparklePQVerifier.VerificationError.self) {
            _ = try SparklePQVerifier.verifyDownloadedArchive(
                filenames: ["Cloak1658-1657.delta", m.checksums.dmgFilename],
                manifest: m,
                sparkleCacheRoot: cache
            )
        }
    }
}
