import CCloakFFI
import Foundation
import Synchronization

public struct CloakFFIError: LocalizedError, Equatable, Sendable {
    public let code, message: String
    public init(code: String, message: String) { self.code = code; self.message = message }
    public var errorDescription: String? { message }
}

private struct EmptyParams: Encodable {}
private struct InvokeEnvelope<P: Encodable>: Encodable { let op: String; let params: P }
private struct ResponseEnvelope<R: Decodable>: Decodable {
    struct ErrBody: Decodable { let code, message: String }
    let ok: Bool; let result: R?; let error: ErrBody?
}
private struct AnyCodableNull: Decodable {}

public struct CloakFFIRawValue: Encodable, Sendable {
    public let json: String
    public init(_ json: String) { self.json = json }
    public func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        try c.encode(AnyEncodableJSON(try JSONSerialization.jsonObject(with: Data(json.utf8), options: [.fragmentsAllowed])))
    }
}

private struct AnyEncodableJSON: Encodable {
    let value: Any
    init(_ value: Any) { self.value = value }
    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch value {
        case is NSNull: try c.encodeNil()
        case let n as NSNumber:
            if CFGetTypeID(n) == CFBooleanGetTypeID() { try c.encode(n.boolValue) }
            else if n.doubleValue.rounded(.towardZero) == n.doubleValue, let i = Int64(exactly: n) { try c.encode(i) }
            else { try c.encode(n.doubleValue) }
        case let b as Bool: try c.encode(b)
        case let s as String: try c.encode(s)
        case let arr as [Any]: try c.encode(arr.map(AnyEncodableJSON.init))
        case let dict as [String: Any]: try c.encode(dict.mapValues(AnyEncodableJSON.init))
        default: try c.encodeNil()
        }
    }
}

public enum CloakFFI {
    private final class CodecBox: @unchecked Sendable {
        let encoder: JSONEncoder, decoder: JSONDecoder
        init() {
            let e = JSONEncoder(); e.dateEncodingStrategy = .iso8601; encoder = e
            let d = JSONDecoder()
            d.dateDecodingStrategy = .custom { dec in
                let s = try dec.singleValueContainer().decode(String.self)
                if let dt = try? Date(s, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)) { return dt }
                if let dt = try? Date(s, strategy: Date.ISO8601FormatStyle()) { return dt }
                throw DecodingError.dataCorrupted(.init(codingPath: dec.codingPath, debugDescription: "Invalid ISO8601 date: \(s)"))
            }
            decoder = d
        }
    }
    private static let codec = Mutex(CodecBox())
    public static var abiVersion: String { takeString(cloak_ffi_version()) ?? "unknown" }

    public static func invoke<P: Encodable, R: Decodable>(_ op: String, params: P) throws -> R {
        let reqStr = try encodeJSON(InvokeEnvelope(op: op, params: params))
        return try decodeResponse(reqStr.withCString { takeString(cloak_ffi_invoke($0)) })
    }
    public static func invokeRaw<R: Decodable>(_ op: String, rawParamsJSON: String = "{}") throws -> R {
        let reqStr = "{\"op\":\(try encodeJSON(op)),\"params\":\(rawParamsJSON)}"
        return try decodeResponse(reqStr.withCString { takeString(cloak_ffi_invoke($0)) })
    }
    public static func invoke<R: Decodable>(_ op: String) throws -> R { try invoke(op, params: EmptyParams()) }
    public static func invokeVoid<P: Encodable>(_ op: String, params: P) throws { let _: AnyCodableNull? = try invoke(op, params: params) }

    public static func invokeRawJSONData(_ op: String, rawParamsJSON: String = "{}") throws -> Data {
        let reqStr = "{\"op\":\(try encodeJSON(op)),\"params\":\(rawParamsJSON)}"
        guard let raw = reqStr.withCString({ takeString(cloak_ffi_invoke($0)) }),
              let data = raw.data(using: .utf8),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw CloakFFIError(code: "null_response", message: "cloak-ffi returned invalid JSON")
        }
        if root["ok"] as? Bool == true, let result = root["result"] {
            return try JSONSerialization.data(withJSONObject: result, options: [.withoutEscapingSlashes])
        }
        if let err = root["error"] as? [String: Any] {
            throw CloakFFIError(code: (err["code"] as? String) ?? "ffi_error", message: (err["message"] as? String) ?? "cloak-ffi error")
        }
        throw CloakFFIError(code: "decode", message: "Missing result in cloak-ffi response")
    }

    fileprivate static func takeString(_ ptr: UnsafeMutablePointer<CChar>?) -> String? {
        guard let ptr else { return nil }; defer { cloak_ffi_free_string(ptr) }; return String(cString: ptr)
    }
    fileprivate static func encodeJSON<T: Encodable>(_ value: T) throws -> String {
        let data = try codec.withLock { try $0.encoder.encode(value) }
        guard let s = String(data: data, encoding: .utf8) else { throw CloakFFIError(code: "encode", message: "JSON not UTF-8") }
        return s
    }
    fileprivate static func decodeResponse<R: Decodable>(_ raw: String?) throws -> R {
        guard let raw, let data = raw.data(using: .utf8) else { throw CloakFFIError(code: "null_response", message: "cloak-ffi returned null response") }
        let env = try codec.withLock { try $0.decoder.decode(ResponseEnvelope<R>.self, from: data) }
        if env.ok, let result = env.result { return result }
        if env.ok, R.self == AnyCodableNull?.self, let nilVal = (nil as AnyCodableNull?) as? R { return nilVal }
        if let err = env.error { throw CloakFFIError(code: err.code, message: err.message) }
        throw CloakFFIError(code: "decode", message: "Missing result in cloak-ffi response")
    }
}

public final class CloakFFIHandle: Sendable {
    private let id: Mutex<UInt64>
    public init<C: Encodable>(kind: String, config: C) throws {
        let cfgStr = try CloakFFI.encodeJSON(config); var errPtr: UnsafeMutablePointer<CChar>?
        let opened = kind.withCString { k in cfgStr.withCString { c in cloak_ffi_handle_open(k, c, &errPtr) } }
        if opened == 0 {
            let _: AnyCodableNull = try CloakFFI.decodeResponse(CloakFFI.takeString(errPtr))
            throw CloakFFIError(code: "open_failed", message: "Failed to open \(kind)")
        }
        self.id = Mutex(opened)
    }
    public convenience init(kind: String) throws { try self.init(kind: kind, config: EmptyParams()) }
    public init(rawHandle: UInt64) { self.id = Mutex(rawHandle) }
    public func call<P: Encodable, R: Decodable>(_ op: String, params: P) throws -> R {
        let current = id.withLock { $0 }; guard current != 0 else { throw CloakFFIError(code: "closed_handle", message: "Handle already closed") }
        let pStr = try CloakFFI.encodeJSON(params)
        return try CloakFFI.decodeResponse(op.withCString { o in pStr.withCString { p in CloakFFI.takeString(cloak_ffi_handle_invoke(current, o, p)) } })
    }
    public func call<R: Decodable>(_ op: String) throws -> R { try call(op, params: EmptyParams()) }
    public func close() { let old = id.withLock { v -> UInt64 in defer { v = 0 }; return v }; if old != 0 { _ = cloak_ffi_handle_close(old) } }
    deinit { close() }
}

// MARK: - Shared 10x Local-AI FFI Models & Helpers

public struct GGUFMetadata: Codable, Equatable, Sendable {
    public let version: UInt32; public let tensorCount, kvCount: UInt64; public let architecture, name, decisionModelType: String?
    public let contextLength, blockCount, embeddingLength, headCountKv, expertCount, expertUsedCount, fileType, poolingType: UInt32?
    public let hasMtpHead, hasVisionProjector, hasAudioProjector: Bool; public let capabilities: [String]
    public var displayBadges: [String] {
        capabilities.map { switch $0.lowercased() {
        case "vision": "Vision"; case "audio": "Audio"; case "embeddings": "Embeddings"; case "decision": "Decision"; case "speculative": "Speculative"; case "moe": "MoE"; default: $0.capitalized
        } }
    }
}
public struct UserModelOverride: Codable, Equatable, Sendable {
    public let id: String; public let displayName, ggufPath, cacheTypeK, cacheTypeV, specDraftModel: String?
    public let ctxSize: UInt32?; public let temp, moeResidentRatio: Float?; public let pinned: Bool
}
public struct UserOverrideDiagnostic: Codable, Equatable, Sendable { public let line: Int; public let key, severity, message: String }
public struct UserModelOverridesReport: Codable, Equatable, Sendable { public let path: String?; public let overrides: [UserModelOverride]; public let diagnostics: [UserOverrideDiagnostic] }
public struct ModelUpdateInfo: Codable, Equatable, Sendable { public let modelId, repo, filePath, installedSha256, upstreamSha256: String; public let updateAvailable: Bool; public let deltaBytes: UInt64 }
public struct CatalogModelPick: Codable, Equatable, Sendable {
    public let id, manifestName, displayName, role, roleTitle, summary: String; public let totalBytes: UInt64; public let memoryGib: Double; public let hasMmproj: Bool; public let minEngineBuild: UInt32?
}
public struct EncryptedKVCacheStatus: Codable, Equatable, Sendable { public let directory, mode: String; public let entryCount: Int; public let usedBytes, maxBytes: UInt64 }

public struct CompatibilityVerdictDTO: Codable, Equatable, Sendable {
    public let status: String
    public let reason: String?
    public var label: String {
        switch status {
        case "supported": "Supported"
        case "experimental": "Experimental"
        case "unsupported": "Unsupported"
        case "metadataIncomplete": "Metadata incomplete"
        default: status
        }
    }
    public var isInstallable: Bool { status != "unsupported" }
}
public struct ArtifactFileEntryDTO: Codable, Equatable, Sendable, Identifiable {
    public let path: String; public let sizeBytes: UInt64?; public let sha256: String?; public let role: String
    public var id: String { path }
}
public struct ArtifactProvenanceDTO: Codable, Equatable, Sendable {
    public let kind: String
    public let path: String?
    public let repoId, revision, browserUrl: String?
    public let gated: Bool?
}
public struct EstimatedMemoryRangeDTO: Codable, Equatable, Sendable {
    public let downloadBytesKnown: UInt64?; public let hasMissingFileSizes: Bool
    public let minRamBytes, maxRamBytes: UInt64; public let assumedContextTokens: UInt32
    public let assumedKvQuant, assumedBackend: String; public let assumedConcurrency: UInt32
    public let hostRamBytes: UInt64; public let hostFreeDiskBytes: UInt64?
    public let fitsRamConservatively: Bool; public let fitsDisk: Bool?
    public let fitSummary, performanceStatus: String
}
public struct ModelArtifactDTO: Codable, Equatable, Sendable, Identifiable {
    public let artifactId, displayName, format: String
    public let provenance: ArtifactProvenanceDTO
    public let files: [ArtifactFileEntryDTO]
    public let ggufMetadata: GGUFMetadata?
    public let splitShardCount: UInt32
    public let hasMmprojSibling: Bool
    public let compatibility: CompatibilityVerdictDTO
    public let resourceEstimate: EstimatedMemoryRangeDTO
    public let localDir: String?
    public let filesVerified: Bool
    public let installedAt: String?
    public let badgeText: String
    public var id: String { artifactId }
    public func markedInstalled(localDir: String, installedAt: String) -> ModelArtifactDTO {
        ModelArtifactDTO(
            artifactId: artifactId, displayName: displayName, format: format, provenance: provenance,
            files: files, ggufMetadata: ggufMetadata, splitShardCount: splitShardCount,
            hasMmprojSibling: hasMmprojSibling, compatibility: compatibility, resourceEstimate: resourceEstimate,
            localDir: localDir, filesVerified: true, installedAt: installedAt,
            badgeText: "Pinned model version · Files verified · Installed for offline use"
        )
    }
}
public struct ExecutionProfileDTO: Codable, Equatable, Sendable, Identifiable {
    public let profileId, artifactId, engineName, engineBuild, backend: String
    public let contextLength: UInt32; public let kvCacheTypeK, kvCacheTypeV: String
    public let gpuOffloadLayers: Int32?; public let parallelSlots: UInt32
    public let adapterPaths: [String]; public let speculativeDraftId, chatTemplateHash: String?
    public let temperature, topP: Float?; public let seed: UInt64?; public let fingerprint: String
    public var id: String { profileId }
}
public struct EvaluationCheckResultDTO: Codable, Equatable, Sendable, Identifiable {
    public let id, title, outcome: String; public let durationMs: UInt64; public let detail: String; public let capabilityTag: String?
}
public struct EvaluationRunDTO: Codable, Equatable, Sendable, Identifiable {
    public let runId, artifactId, profileId, profileFingerprint, suiteVersion, hardwareSummary: String
    public let coldLoad: Bool; public let recordedAt: String
    public let loadMs, ttftMs: UInt64?; public let tokPerSec: Double?
    public let checks: [EvaluationCheckResultDTO]
    public var id: String { runId }
}
public struct ConnectedAppModelSpecDTO: Codable, Equatable, Sendable {
    public let modelId, displayName, artifactId: String; public let sourceRevision: String?
    public let contextWindow, maxOutputTokens: UInt32; public let inputModalities: [String]
    public let supportsToolUse, supportsJsonSchema: Bool; public let verifiedChecks: [String]; public let evidenceNote: String
}
public struct PinnedArtifactStoreDTO: Codable, Equatable, Sendable {
    public let artifacts: [ModelArtifactDTO]; public let profiles: [ExecutionProfileDTO]
    public let evaluations: [EvaluationRunDTO]; public let activeArtifactId: String?
}
public struct RangeInspectStatsDTO: Codable, Equatable, Sendable {
    public let requestsUsed: Int; public let bytesFetched: UInt64; public let totalFileSize: UInt64?
}
public struct ModelFileSpecDTO: Codable, Equatable, Sendable {
    public let path, remotePath, sourceRepo, sourceRevision: String; public let size: UInt64; public let sha256: String
}
public struct HfGgufCandidateDTO: Codable, Equatable, Sendable, Identifiable {
    public let id, filename, quantLabel: String; public let files: [ArtifactFileEntryDTO]
    public let totalBytesKnown: UInt64?; public let hasMissingSizes: Bool
    public let splitShardCount: UInt32; public let hasMmprojSibling: Bool
    public let downloadSpecs: [ModelFileSpecDTO]
}
public struct HfRepoInspectionDTO: Codable, Equatable, Sendable {
    public let repoId, commitSha, browserUrl: String; public let gated: Bool; public let gatedNotice, license: String?
    public let candidates: [HfGgufCandidateDTO]; public let selectedCandidateId: String?
    public let selectedArtifact: ModelArtifactDTO?; public let inspectStats: RangeInspectStatsDTO?
    public let compatibility: CompatibilityVerdictDTO; public let privacyNotice: String
}
public struct HfSearchHitDTO: Codable, Equatable, Sendable, Identifiable {
    public let repoId, author: String; public let downloads, likes: UInt64; public let gated: Bool
    public let lastModified: String?; public let tags: [String]; public let browserUrl: String
    public var id: String { repoId }
}
public struct HfSearchResponseDTO: Codable, Equatable, Sendable {
    public let query: String; public let hits: [HfSearchHitDTO]; public let privacyNotice: String
}
public struct SmokeCheckResponseDTO: Codable, Equatable, Sendable {
    public let run: EvaluationRunDTO; public let connectedAppSpec: ConnectedAppModelSpecDTO?
}
public struct ModelDownloadStartDTO: Codable, Equatable, Sendable {
    public let taskId, modelId: String; public let totalBytes: UInt64
}
public struct ModelDownloadProgressDetailDTO: Codable, Equatable, Sendable {
    public let modelId, filePath: String; public let fileIndex, totalFiles: Int
    public let fileBytesDownloaded, fileTotalBytes, overallBytesDownloaded, overallTotalBytes: UInt64; public let reused: Bool
}
public struct ModelDownloadTaskSnapshotDTO: Codable, Equatable, Sendable {
    public let taskId, modelId, status: String; public let progress: ModelDownloadProgressDetailDTO?; public let error: String?
}

public extension CloakFFI {
    static func inspectGGUF(at path: String) throws -> GGUFMetadata {
        struct R: Encodable { let path: String }; return try invoke("gguf.inspect", params: R(path: path))
    }
    static func inspectLocalGGUF(at path: String, hostRamBytes: UInt64, hostFreeDiskBytes: UInt64? = nil) throws -> ModelArtifactDTO {
        struct R: Encodable { let path: String; let hostRamBytes: UInt64; let hostFreeDiskBytes: UInt64? }
        return try invoke("models.inspect_local_gguf", params: R(path: path, hostRamBytes: hostRamBytes, hostFreeDiskBytes: hostFreeDiskBytes))
    }
    static func inspectHFRepo(
        repoRef: String, preferredFile: String? = nil, securityProfile: String,
        offlineSessionEnforced: Bool, bearerToken: String? = nil, hostRamBytes: UInt64, hostFreeDiskBytes: UInt64? = nil
    ) throws -> HfRepoInspectionDTO {
        struct R: Encodable {
            let repoRef: String; let preferredFile: String?; let securityProfile: String
            let offlineSessionEnforced: Bool; let bearerToken: String?; let hostRamBytes: UInt64; let hostFreeDiskBytes: UInt64?
        }
        return try invoke("models.inspect_hf_repo", params: R(
            repoRef: repoRef, preferredFile: preferredFile, securityProfile: securityProfile,
            offlineSessionEnforced: offlineSessionEnforced, bearerToken: bearerToken,
            hostRamBytes: hostRamBytes, hostFreeDiskBytes: hostFreeDiskBytes
        ))
    }
    static func searchHFGGUF(query: String, limit: Int = 10, securityProfile: String, offlineSessionEnforced: Bool) throws -> HfSearchResponseDTO {
        struct R: Encodable { let query: String; let limit: Int; let securityProfile: String; let offlineSessionEnforced: Bool }
        return try invoke("models.search_hf_gguf", params: R(query: query, limit: limit, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced))
    }
    static func listPinnedArtifacts(dataDir: String? = nil) throws -> PinnedArtifactStoreDTO {
        struct R: Encodable { let dataDir: String? }; return try invoke("models.list_pinned_artifacts", params: R(dataDir: dataDir))
    }
    static func pinArtifact(_ artifact: ModelArtifactDTO, dataDir: String? = nil) throws -> PinnedArtifactStoreDTO {
        struct R: Encodable { let dataDir: String?; let artifact: ModelArtifactDTO }
        struct O: Decodable { let addedSideBySide: Bool; let store: PinnedArtifactStoreDTO }
        return try (invoke("models.pin_artifact", params: R(dataDir: dataDir, artifact: artifact)) as O).store
    }
    static func removePinnedArtifact(id: String, dataDir: String? = nil) throws -> PinnedArtifactStoreDTO {
        struct R: Encodable { let dataDir: String?; let artifactId: String }
        struct O: Decodable { let removed: Bool; let store: PinnedArtifactStoreDTO }
        return try (invoke("models.remove_pinned_artifact", params: R(dataDir: dataDir, artifactId: id)) as O).store
    }
    static func setActivePinnedArtifact(id: String?, dataDir: String? = nil) throws -> PinnedArtifactStoreDTO {
        struct R: Encodable { let dataDir: String?; let artifactId: String? }
        return try invoke("models.set_active_pinned_artifact", params: R(dataDir: dataDir, artifactId: id))
    }
    static func smokeCheckLoopback(
        baseURL: String, modelID: String, artifactID: String, hardwareSummary: String,
        runJSONFixture: Bool = true, dataDir: String? = nil
    ) throws -> SmokeCheckResponseDTO {
        struct R: Encodable { let dataDir: String?; let baseUrl, modelId, artifactId, hardwareSummary: String; let runJsonFixture: Bool }
        return try invoke("models.smoke_check_loopback", params: R(
            dataDir: dataDir, baseUrl: baseURL, modelId: modelID, artifactId: artifactID,
            hardwareSummary: hardwareSummary, runJsonFixture: runJSONFixture
        ))
    }
    static func startCustomModelDownload(modelsDir: String, modelID: String, files: [ModelFileSpecDTO]) throws -> ModelDownloadStartDTO {
        struct R: Encodable { let modelsDir, modelId: String; let files: [ModelFileSpecDTO] }
        return try invoke("models.download_start", params: R(modelsDir: modelsDir, modelId: modelID, files: files))
    }
    static func pollCustomModelDownload(taskID: String) throws -> ModelDownloadTaskSnapshotDTO {
        struct R: Encodable { let taskId: String }; return try invoke("models.download_progress", params: R(taskId: taskID))
    }
    static func cancelCustomModelDownload(taskID: String) throws -> Bool {
        struct R: Encodable { let taskId: String }; struct O: Decodable { let cancelled: Bool }
        return try (invoke("models.download_cancel", params: R(taskId: taskID)) as O).cancelled
    }
    static func recommendedModels(ramBytes: UInt64, engineBuild: UInt32? = nil) throws -> [CatalogModelPick] {
        struct R: Encodable { let ramBytes: UInt64; let engineBuild: UInt32? }; return try invoke("models.recommended", params: R(ramBytes: ramBytes, engineBuild: engineBuild))
    }
    static func loadUserModelOverrides(path: String? = nil) throws -> UserModelOverridesReport {
        struct R: Encodable { let path: String? }; return try invoke("models.user_overrides", params: R(path: path))
    }
    static func checkModelUpdates(profile: String, modelsDir: String, baseURL: String? = nil) throws -> [ModelUpdateInfo] {
        struct R: Encodable { let profile, modelsDir: String; let baseUrl: String? }; return try invoke("models.check_updates", params: R(profile: profile, modelsDir: modelsDir, baseUrl: baseURL))
    }
    static func kvCacheStatus(dir: String? = nil, maxBytes: UInt64? = nil) throws -> EncryptedKVCacheStatus {
        struct R: Encodable { let dir: String?; let maxBytes: UInt64? }; return try invoke("kv_cache.status", params: R(dir: dir, maxBytes: maxBytes))
    }
    @discardableResult
    static func shredKVCache(dir: String? = nil) throws -> Int {
        struct R: Encodable { let dir: String? }; struct O: Decodable { let shredded: Int }; return try (invoke("kv_cache.shred_all", params: R(dir: dir)) as O).shredded
    }
}
