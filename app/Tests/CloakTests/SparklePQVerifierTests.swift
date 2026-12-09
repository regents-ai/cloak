import CloakControl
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
}
