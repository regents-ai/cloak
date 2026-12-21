import CCloakFFI; import Foundation; import Synchronization

public struct CloakFFIError: LocalizedError, Equatable, Sendable {
    public let code, message: String; public init(code: String, message: String) { self.code = code; self.message = message }; public var errorDescription: String? { message }
}
private struct EmptyParams: Encodable {}
private struct InvokeEnvelope<P: Encodable>: Encodable { let op: String; let params: P }
private struct ResponseEnvelope<R: Decodable>: Decodable { struct ErrBody: Decodable { let code, message: String }; let ok: Bool; let result: R?; let error: ErrBody? }
private struct AnyCodableNull: Decodable {}
public struct CloakFFIRawValue: Encodable, Sendable {
    public let json: String; public init(_ json: String) { self.json = json }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(AnyEncodableJSON(try JSONSerialization.jsonObject(with: Data(json.utf8), options: [.fragmentsAllowed]))) }
}
private struct AnyEncodableJSON: Encodable {
    let value: Any; init(_ value: Any) { self.value = value }
    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch value {
        case is NSNull: try c.encodeNil()
        case let n as NSNumber:
            if CFGetTypeID(n) == CFBooleanGetTypeID() { try c.encode(n.boolValue) }
            else if n.doubleValue.rounded(.towardZero) == n.doubleValue, let i = Int64(exactly: n) { try c.encode(i) }
            else { try c.encode(n.doubleValue) }
        case let b as Bool: try c.encode(b); case let s as String: try c.encode(s)
        case let arr as [Any]: try c.encode(arr.map(AnyEncodableJSON.init))
        case let dict as [String: Any]: try c.encode(dict.mapValues(AnyEncodableJSON.init))
        default: try c.encodeNil()
        }
    }
}
public struct CloakFFIDataDirParams: Encodable, Sendable { public let dataDir: String; public init(dataDir: String) { self.dataDir = dataDir } }
public enum CloakFFI {
    private static func makeEncoder() -> JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }

    private static func makeDecoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { dec in
            let s = try dec.singleValueContainer().decode(String.self)
            if let dt = try? Date(s, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)) { return dt }
            if let dt = try? Date(s, strategy: Date.ISO8601FormatStyle()) { return dt }
            throw DecodingError.dataCorrupted(.init(codingPath: dec.codingPath, debugDescription: "Invalid ISO8601 date: \(s)"))
        }
        return decoder
    }
    public static var abiVersion: String { takeString(cloak_ffi_version()) ?? "unknown" }
    public static func invoke<P: Encodable, R: Decodable>(_ op: String, params: P) throws -> R { let reqStr = try encodeJSON(InvokeEnvelope(op: op, params: params)); return try decodeResponse(reqStr.withCString { takeString(cloak_ffi_invoke($0)) }) }
    public static func invoke<R: Decodable>(_ op: String) throws -> R { try invoke(op, params: EmptyParams()) }
    public static func invokeVoid<P: Encodable>(_ op: String, params: P) throws { let _: AnyCodableNull? = try invoke(op, params: params) }
    public static func signBoundless<P: Encodable>(_ approved: P, key: Data) throws -> String {
        let json = try encodeJSON(approved)
        let header = key.withUnsafeBytes { bytes in
            json.withCString { takeString(cloak_ffi_boundless_sign($0, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)) }
        }
        guard let header, !header.isEmpty else {
            throw CloakFFIError(code: "boundless_sign", message: "This payment could not be signed. Review a fresh quote.")
        }
        return header
    }
    public static func invokeDetached<P: Encodable & Sendable, R: Decodable & Sendable>(_ op: String, params: P) async throws -> R {
        try await Task.detached(priority: .userInitiated) { try invoke(op, params: params) }.value
    }
    public static func invokeDetached<R: Decodable & Sendable>(_ op: String) async throws -> R {
        try await Task.detached(priority: .userInitiated) { try invoke(op) }.value
    }
    public static func invokeRawJSONData<P: Encodable>(_ op: String, params: P) throws -> Data {
        try invokeRawJSONData(op, rawParamsJSON: try encodeJSON(params))
    }
    public static func invokeRawJSONData(_ op: String, rawParamsJSON: String = "{}") throws -> Data {
        let reqStr = "{\"op\":\(try encodeJSON(op)),\"params\":\(rawParamsJSON)}"
        guard let raw = reqStr.withCString({ takeString(cloak_ffi_invoke($0)) }), let data = raw.data(using: .utf8), let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw CloakFFIError(code: "null_response", message: "cloak-ffi returned invalid JSON") }
        if root["ok"] as? Bool == true, let result = root["result"] { return try JSONSerialization.data(withJSONObject: result, options: [.withoutEscapingSlashes]) }
        if let err = root["error"] as? [String: Any] { throw CloakFFIError(code: (err["code"] as? String) ?? "ffi_error", message: (err["message"] as? String) ?? "cloak-ffi error") }
        throw CloakFFIError(code: "decode", message: "Missing result in cloak-ffi response")
    }
    fileprivate static func takeString(_ ptr: UnsafeMutablePointer<CChar>?) -> String? { guard let ptr else { return nil }; defer { cloak_ffi_free_string(ptr) }; return String(cString: ptr) }
    fileprivate static func encodeJSON<T: Encodable>(_ value: T) throws -> String {
        let data = try makeEncoder().encode(value)
        guard let s = String(data: data, encoding: .utf8) else {
            throw CloakFFIError(code: "encode", message: "JSON not UTF-8")
        }
        return s
    }
    fileprivate static func decodeResponse<R: Decodable>(_ raw: String?) throws -> R {
        guard let raw, let data = raw.data(using: .utf8) else { throw CloakFFIError(code: "null_response", message: "cloak-ffi returned null response") }
        let env = try makeDecoder().decode(ResponseEnvelope<R>.self, from: data)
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
        if opened == 0 { let _: AnyCodableNull = try CloakFFI.decodeResponse(CloakFFI.takeString(errPtr)); throw CloakFFIError(code: "open_failed", message: "Failed to open \(kind)") }
        self.id = Mutex(opened)
    }
    public convenience init(kind: String) throws { try self.init(kind: kind, config: EmptyParams()) }
    public init(rawHandle: UInt64) { self.id = Mutex(rawHandle) }
    public func call<P: Encodable, R: Decodable>(_ op: String, params: P) throws -> R {
        let current = id.withLock { $0 }; guard current != 0 else { throw CloakFFIError(code: "closed_handle", message: "Handle already closed") }
        let pStr = try CloakFFI.encodeJSON(params); return try CloakFFI.decodeResponse(op.withCString { o in pStr.withCString { p in CloakFFI.takeString(cloak_ffi_handle_invoke(current, o, p)) } })
    }
    public func call<R: Decodable>(_ op: String) throws -> R { try call(op, params: EmptyParams()) }
    public func close() { let old = id.withLock { v -> UInt64 in defer { v = 0 }; return v }; if old != 0 { _ = cloak_ffi_handle_close(old) } }
    deinit { close() }
}
public struct GGUFMetadata: Codable, Equatable, Sendable {
    public let version: UInt32; public let tensorCount, kvCount: UInt64; public let architecture, name, decisionModelType: String?
    public let contextLength, blockCount, embeddingLength, headCountKv, expertCount, expertUsedCount, fileType, poolingType: UInt32?
    public let hasMtpHead, hasVisionProjector, hasAudioProjector: Bool; public let capabilities: [String]
    public var displayBadges: [String] { capabilities.map { switch $0.lowercased() { case "vision": "Vision"; case "audio": "Audio"; case "embeddings": "Embeddings"; case "decision": "Decision"; case "speculative": "Speculative"; case "moe": "MoE"; default: $0.capitalized } } }
}
public struct UserModelOverride: Codable, Equatable, Sendable { public let id: String; public let displayName, ggufPath, cacheTypeK, cacheTypeV, specDraftModel: String?; public let ctxSize: UInt32?; public let temp, moeResidentRatio: Float?; public let pinned: Bool }
public struct UserOverrideDiagnostic: Codable, Equatable, Sendable { public let line: Int; public let key, severity, message: String }
public struct UserModelOverridesReport: Codable, Equatable, Sendable { public let path: String?; public let overrides: [UserModelOverride]; public let diagnostics: [UserOverrideDiagnostic] }
public struct ModelUpdateInfo: Codable, Equatable, Sendable { public let modelId, repo, filePath, installedSha256, upstreamSha256: String; public let updateAvailable: Bool; public let deltaBytes: UInt64 }
public struct CatalogModelPick: Codable, Equatable, Sendable { public let id, manifestName, displayName, role, roleTitle, summary: String; public let totalBytes: UInt64; public let memoryGib: Double; public let hasMmproj: Bool; public let minEngineBuild: UInt32? }
public struct EncryptedKVCacheStatus: Codable, Equatable, Sendable { public let directory, mode: String; public let entryCount: Int; public let usedBytes, maxBytes: UInt64 }

public struct CompatibilityVerdictDTO: Codable, Equatable, Sendable {
    public let status: String; public let reason: String?
    public var label: String { switch status { case "supported": "Supported"; case "experimental": "Experimental"; case "unsupported": "Unsupported"; case "metadataIncomplete": "Metadata incomplete"; default: status } }
    public var isInstallable: Bool { status != "unsupported" }
}
public struct ArtifactFileEntryDTO: Codable, Equatable, Sendable, Identifiable { public let path: String; public let sizeBytes: UInt64?; public let sha256: String?; public let role: String; public var id: String { path } }
public struct ArtifactProvenanceDTO: Codable, Equatable, Sendable {
    public let kind: String
    public let path, repoId, revision, browserUrl: String?
    public let gated: Bool?

    private enum CodingKeys: String, CodingKey {
        case kind, path, revision, gated
        case repoId = "repo_id"
        case browserUrl = "browser_url"
    }
}
public struct EstimatedMemoryRangeDTO: Codable, Equatable, Sendable {
    public let downloadBytesKnown: UInt64?; public let hasMissingFileSizes: Bool; public let minRamBytes, maxRamBytes: UInt64; public let assumedContextTokens: UInt32
    public let assumedKvQuant, assumedBackend: String; public let assumedConcurrency: UInt32; public let hostRamBytes: UInt64; public let hostFreeDiskBytes: UInt64?
    public let fitsRamConservatively: Bool; public let fitsDisk: Bool?; public let fitSummary, performanceStatus: String
}
public struct MlxSnapshotMetadataDTO: Codable, Equatable, Sendable {
    public let modelType: String?; public let architectures: [String]
    public let maxPositionEmbeddings, hiddenSize, numHiddenLayers, numKeyValueHeads, quantizationBits, quantizationGroupSize: UInt32?
    public let shardCount: UInt32; public let hasTokenizer, hasChatTemplate, hasVisionConfig, hasVisionProcessor, requiresVlmFactory: Bool
}
public struct TensorEncodingDTO: Codable, Equatable, Sendable {
    public let kind: String
    public let quantLabel, variant, overlaySha256: String?
    public let bits, groupSize, avgBitsX100, hadamardBlock, trellisBits, avgBpwX100, overlayTensorCount, totalTensorCount: UInt32?

    public var displayBadge: String? {
        switch kind {
        case "ggufQuant": quantLabel.map { "GGUF \($0)" }
        case "mlxAffine": bits.map { "MLX \($0)-bit\(groupSize.map { " g\($0)" } ?? "")" }
        case "oqhHadamardV1": avgBitsX100.map { String(format: "oQh v1 (%.2f bpw)", Double($0) / 100.0) } ?? "oQh v1"
        case "oqhTrellisV2": variant.map { "oQh v2 (\($0))" } ?? "oQh v2"
        case "exl3": avgBpwX100.map { String(format: "EXL3 (%.2f bpw)", Double($0) / 100.0) } ?? "EXL3"
        case "exl3MlxQ6Overlay":
            if let ov = overlayTensorCount, let tot = totalTensorCount, tot > 0 {
                "EXL3 V2 · Q6 \(ov)/\(tot)"
            } else { "EXL3 V2 · Q6 Overlay" }
        case "bf16OrFp16": "BF16/FP16"
        default: nil
        }
    }
}
public struct ModelArtifactDTO: Codable, Equatable, Sendable, Identifiable {
    public let artifactId, displayName, format: String; public let containerFormat: String?; public let tensorEncoding: TensorEncodingDTO?
    public let provenance: ArtifactProvenanceDTO; public let files: [ArtifactFileEntryDTO]
    public let ggufMetadata: GGUFMetadata?; public let mlxMetadata: MlxSnapshotMetadataDTO?; public let splitShardCount: UInt32; public let hasMmprojSibling: Bool
    public let compatibility: CompatibilityVerdictDTO; public let resourceEstimate: EstimatedMemoryRangeDTO
    public let localDir, installedAt: String?; public let filesVerified: Bool; public let badgeText: String; public var id: String { artifactId }
    public func markedInstalled(localDir: String, installedAt: String) -> ModelArtifactDTO {
        ModelArtifactDTO(artifactId: artifactId, displayName: displayName, format: format, containerFormat: containerFormat, tensorEncoding: tensorEncoding, provenance: provenance, files: files, ggufMetadata: ggufMetadata, mlxMetadata: mlxMetadata, splitShardCount: splitShardCount, hasMmprojSibling: hasMmprojSibling, compatibility: compatibility, resourceEstimate: resourceEstimate, localDir: localDir, installedAt: installedAt, filesVerified: true, badgeText: "Pinned model version · Files verified · Installed for offline use")
    }
}
public struct ExecutionProfileDTO: Codable, Equatable, Sendable, Identifiable {
    public let profileId, artifactId, engineName, engineBuild, backend: String; public let contextLength: UInt32; public let kvCacheTypeK, kvCacheTypeV: String
    public let gpuOffloadLayers: Int32?; public let parallelSlots: UInt32; public let adapterPaths: [String]; public let speculativeDraftId, chatTemplateHash: String?
    public let speculativeMode, prefixCacheMode, verifierPolicy, containerFormat, residentPolicy: String?
    public let speculativeDepth, prefillChunkSize: UInt32?
    public let temperature, topP: Float?; public let seed: UInt64?; public let fingerprint: String; public var id: String { profileId }
}
public struct EvaluationCheckResultDTO: Codable, Equatable, Sendable, Identifiable { public let id, title, outcome: String; public let durationMs: UInt64; public let detail: String; public let capabilityTag: String? }
public struct PhaseTimestampSummaryDTO: Codable, Equatable, Sendable {
    public let firstGenTokenMs, firstVisibleTokenMs, prefillMs, decodeMsExclPrefill, promptTokens, completionTokens: UInt64?
    public let usageEstimatedFromChunks: Bool?
}
public struct EvaluationRunDTO: Codable, Equatable, Sendable, Identifiable {
    public let runId, artifactId, profileId, profileFingerprint, suiteVersion, hardwareSummary: String; public let coldLoad: Bool; public let recordedAt: String
    public let loadMs, ttftMs: UInt64?; public let tokPerSec: Double?
    public let measurementVersion: String?; public let firstGenTokenMs, firstVisibleTokenMs, decodeMsExclPrefill, promptTokens, completionTokens: UInt64?
    public let phaseTrace: PhaseTimestampSummaryDTO?
    public let checks: [EvaluationCheckResultDTO]; public var id: String { runId }
    public var isLegacyWallClockV1: Bool {
        measurementVersion == "legacyWallClockNonStreaming" || (measurementVersion == nil && suiteVersion.hasSuffix("-v1"))
    }
}
public struct ConnectedAppModelSpecDTO: Codable, Equatable, Sendable {
    public let modelId, displayName, artifactId: String; public let sourceRevision: String?; public let contextWindow, maxOutputTokens: UInt32
    public let inputModalities: [String]; public let supportsToolUse, supportsJsonSchema: Bool; public let verifiedChecks: [String]; public let evidenceNote: String
}
public struct PinnedArtifactStoreDTO: Codable, Equatable, Sendable { public let artifacts: [ModelArtifactDTO]; public let profiles: [ExecutionProfileDTO]; public let evaluations: [EvaluationRunDTO]; public let activeArtifactId: String? }
public struct RangeInspectStatsDTO: Codable, Equatable, Sendable { public let requestsUsed: Int; public let bytesFetched: UInt64; public let totalFileSize: UInt64? }
public struct ModelFileSpecDTO: Codable, Equatable, Sendable { public let path, remotePath, sourceRepo, sourceRevision: String; public let size: UInt64; public let sha256: String }
public struct HfGgufCandidateDTO: Codable, Equatable, Sendable, Identifiable {
    public let id, filename, quantLabel: String; public let files: [ArtifactFileEntryDTO]; public let totalBytesKnown: UInt64?; public let hasMissingSizes: Bool
    public let splitShardCount: UInt32; public let hasMmprojSibling: Bool; public let downloadSpecs: [ModelFileSpecDTO]
}
public struct HfRepoInspectionDTO: Codable, Equatable, Sendable {
    public let repoId, commitSha, browserUrl: String
    public let gated: Bool
    public let gatedNotice, license: String?
    public let candidates: [HfGgufCandidateDTO]
    public let selectedCandidateId: String?
    public let selectedArtifact: ModelArtifactDTO?
    public let inspectStats: RangeInspectStatsDTO?
    public let compatibility: CompatibilityVerdictDTO
    public let privacyNotice: String
    public let filteredAuxiliaryGgufCount: Int?
}
public struct HfSearchHitDTO: Codable, Equatable, Sendable, Identifiable {
    public let repoId, author: String; public let downloads, likes: UInt64; public let gated: Bool; public let lastModified: String?; public let tags: [String]; public let browserUrl: String; public var id: String { repoId }
}
public struct HfSearchResponseDTO: Codable, Equatable, Sendable { public let query: String; public let hits: [HfSearchHitDTO]; public let privacyNotice: String }
public struct SmokeCheckResponseDTO: Codable, Equatable, Sendable { public let run: EvaluationRunDTO; public let connectedAppSpec: ConnectedAppModelSpecDTO? }
public struct ModelDownloadStartDTO: Codable, Equatable, Sendable { public let taskId, modelId: String; public let totalBytes: UInt64 }
public struct ModelDownloadProgressDetailDTO: Codable, Equatable, Sendable { public let modelId, filePath: String; public let fileIndex, totalFiles: Int; public let fileBytesDownloaded, fileTotalBytes, overallBytesDownloaded, overallTotalBytes: UInt64; public let reused: Bool }
public struct ModelDownloadTaskSnapshotDTO: Codable, Equatable, Sendable { public let taskId, modelId, status: String; public let progress: ModelDownloadProgressDetailDTO?; public let error: String? }
public struct CuratedModelDiskStatusDTO: Codable, Equatable, Sendable {
    public let modelId: String
    public let installed: Bool
    public let verified: Bool
    public let mismatch: Bool
    public let installedBytes: UInt64
    public let partialBytes: UInt64
    public let totalBytes: UInt64
    public let hasPartials: Bool
    public let activeTask: ModelDownloadTaskSnapshotDTO?
}
public struct HfMlxInspectionDTO: Codable, Equatable, Sendable {
    public let repoId, commitSha, browserUrl: String; public let gated: Bool; public let gatedNotice, license: String?; public let mlxMetadata: MlxSnapshotMetadataDTO?
    public let artifact: ModelArtifactDTO?; public let downloadSpecs: [ModelFileSpecDTO]; public let missingIndexedShards: [String]; public let compatibility: CompatibilityVerdictDTO; public let privacyNotice: String
}
public struct ExtendedEvalSummaryDTO: Codable, Equatable, Sendable { public let run: EvaluationRunDTO; public let warmupRuns, samplesCollected: UInt32; public let warmTtftMedianMs, p50Ms, p95Ms: UInt64?; public let decodeTokPerSecMedian: Double? }
public struct CompareSideResultDTO: Codable, Equatable, Sendable { public let label, artifactId, profileFingerprint, outcome, reply: String; public let latencyMs: UInt64; public let outputTokens: UInt64?; public let tokPerSec: Double?; public let error: String? }
public struct ProfileComparisonReportDTO: Codable, Equatable, Sendable { public let comparisonId, comparedAt, prompt: String; public let baseline, candidate: CompareSideResultDTO; public let localApiFeesUsd: Double; public let costNote: String; public let referenceRateNote: String?; public let baselinePreservedNote: String }
public struct ReadinessCheckItemDTO: Codable, Equatable, Sendable, Identifiable { public let id, label, detail: String; public let ready: Bool }
public struct OfflineReadinessReportDTO: Codable, Equatable, Sendable { public let workflowName: String; public let readyOffline: Bool; public let items: [ReadinessCheckItemDTO]; public let summary: String }
public struct PlatformIsolationPostureDTO: Codable, Equatable, Sendable { public let platform, level, mechanism, note: String }
public struct MobileMeshPinnedModelDTO: Codable, Equatable, Sendable, Identifiable {
    public let id, name, family, format: String; public let commitSha: String?; public let sizeBytes: UInt64
    public let loaded, pinned, activeForConnectedApps, appleSiliconMlx: Bool; public let contextWindow: UInt32; public let capabilities, verifiedChecks: [String]; public let measuredTokPerSec: Double?
}
public struct HermesProfileStatusDTO: Codable, Equatable, Sendable, Identifiable { public let name, homeDir, configPath: String; public let isActive, providerWired, activeModelRouted, localAuxEnabled, contextMcpWired, pluginInstalled, hasMemories: Bool; public var id: String { name } }
public struct HermesInstallationStatusDTO: Codable, Equatable, Sendable { public let detected, hasDesktopApp: Bool; public let desktopAppPath, desktopVariant: String?; public let hasCli: Bool; public let cliPath: String?; public let activeProfile: String; public let profiles: [HermesProfileStatusDTO] }
public struct HermesWireOptionsDTO: Codable, Equatable, Sendable {
    public let profileName: String?; public let switchActiveModel, wireContextMcp, localAuxEnabled, installPlugin: Bool
    public init(profileName: String? = nil, switchActiveModel: Bool = true, wireContextMcp: Bool = true, localAuxEnabled: Bool = false, installPlugin: Bool = true) { self.profileName = profileName; self.switchActiveModel = switchActiveModel; self.wireContextMcp = wireContextMcp; self.localAuxEnabled = localAuxEnabled; self.installPlugin = installPlugin }
}
public struct HermesWireOutcomeDTO: Codable, Equatable, Sendable { public let profileName, configPath: String; public let pluginPath: String?; public let activeModelSwitched, localAuxEnabled: Bool }
public struct HermesCloudFindingDTO: Codable, Equatable, Sendable, Identifiable { public let relativePath, severity, category, detail: String; public var id: String { "\(relativePath):\(category):\(detail)" } }
public struct HermesCloudAuditReportDTO: Codable, Equatable, Sendable { public let profileName: String; public let scannedFiles, secretFindingCount, piiFindingCount: Int; public let clean: Bool; public let findings: [HermesCloudFindingDTO]; public let summary: String }
public struct HermesCloudBundleFileDTO: Codable, Equatable, Sendable, Identifiable { public let relativePath, sha256: String; public let byteLen, secretsRedacted, piiMasked: Int; public var id: String { relativePath } }
public struct HermesCloudBundleExportDTO: Codable, Equatable, Sendable { public let profileName, outputDir, exportedAt, bundleSha256, summary: String; public let files: [HermesCloudBundleFileDTO]; public let excludedFiles: [String]; public let totalSecretsRedacted, totalPiiMasked: Int }
public struct RemoteMCPDomainGrantDTO: Codable, Equatable, Sendable {
    public var read: Bool
    public var propose: Bool
    public init(read: Bool = false, propose: Bool = false) {
        self.read = read
        self.propose = propose
    }
}
public struct DomainMcpDescriptorDTO: Codable, Equatable, Sendable, Identifiable {
    public let domainId, displayName, sphere, tabId, postureSupport: String
    public let toolCount, readToolCount, proposeToolCount: Int
    public let remoteSafe: Bool
    public let remoteProposeSafe: Bool?
    public var id: String { domainId }
    public var allowsRemotePropose: Bool { remoteSafe && (remoteProposeSafe ?? false) && proposeToolCount > 0 }
}
public struct DomainCatalogDTO: Codable, Equatable, Sendable {
    public let domains: [DomainMcpDescriptorDTO]
}
public struct HermesRemoteMcpLeaseSummaryDTO: Codable, Equatable, Sendable, Identifiable { public let id, label, tokenPrefix, createdAt, expiresAt: String; public let remainingMinutes: Int64; public let allowedTools: [String]; public let callCount, secretsRedactedCount: UInt64 }
public struct HermesRemoteMcpStatusDTO: Codable, Equatable, Sendable { public let allowedByProfile: Bool; public let blockedReason: String?; public let activeLeases: [HermesRemoteMcpLeaseSummaryDTO] }
public struct HermesRemoteMcpCreateOutcomeDTO: Codable, Equatable, Sendable { public let lease: HermesRemoteMcpLeaseSummaryDTO; public let oneTimeToken, sshTunnelCommand, tailscaleServeCommand, remoteHermesYamlSnippet: String; public let remoteMcpJsonSnippet: String? }
public struct HarnessLaunchPlanDTO: Codable, Equatable, Sendable { public let toolId, toolName, mode, command, cwd, shellCommand: String; public let args: [String]; public let env: [String: String]; public let clipboardPrompt: String? }
public struct HermesRemoteMcpValidatedDTO: Codable, Equatable, Sendable { public let leaseId, label: String; public let allowedTools: [String] }
public struct SkillCatalogEntryDTO: Codable, Equatable, Sendable, Identifiable { public let name, description, source, path: String; public let userInvocable, disableModelInvocation: Bool; public let byteLen: Int; public var id: String { name } }
public struct LoadedSkillReceiptDTO: Codable, Equatable, Sendable, Identifiable { public let name, source, status, sha256Prefix: String; public let byteLen: Int; public let detail: String; public var id: String { "\(name):\(status):\(sha256Prefix)" } }
public struct LoadedAgentsFileDTO: Codable, Equatable, Sendable, Identifiable { public let label, sha256Prefix: String; public let byteLen: Int; public let truncated: Bool; public let blockedSecrets: [String]; public var id: String { label } }
public struct LocalGroundingResultDTO: Codable, Equatable, Sendable { public let injectedSystemBlock: String; public let loadedSkills: [LoadedSkillReceiptDTO]; public let loadedAgentsFiles: [LoadedAgentsFileDTO]; public let estimatedTokens: Int }
public struct CompactionTurnInputDTO: Codable, Equatable, Sendable { public let user: String; public let assistant: String?; public init(user: String, assistant: String?) { self.user = user; self.assistant = assistant } }
public struct ContextBudgetReportDTO: Codable, Equatable, Sendable { public let systemTokens, compactedSummaryTokens, recentTurnsTokens, totalTokens, contextWindow, utilizationPct, recommendedCompactTurnCount: Int; public let shouldAutoCompact: Bool }
public struct ToolHealOutcomeDTO: Codable, Equatable, Sendable { public let dataUtf8: String; public let healedCount, strippedMarkupCount, blockedExecutionCount: Int; public let blockedSecretKinds: [String] }
public struct LeanLocalPruneOutcomeDTO: Codable, Equatable, Sendable { public let dataUtf8: String; public let originalToolCount, keptToolCount, estimatedTokensSaved: Int; public let droppedToolNames: [String] }
public struct RecipeTurnInputDTO: Codable, Equatable, Sendable { public let user: String; public let assistant, thinking, rejectedAssistant: String?; public init(user: String, assistant: String?, thinking: String? = nil, rejectedAssistant: String? = nil) { self.user = user; self.assistant = assistant; self.thinking = thinking; self.rejectedAssistant = rejectedAssistant } }
public struct RecipeConversationInputDTO: Codable, Equatable, Sendable { public let id, title: String; public let systemPrompt: String?; public let turns: [RecipeTurnInputDTO]; public init(id: String, title: String, systemPrompt: String? = nil, turns: [RecipeTurnInputDTO]) { self.id = id; self.title = title; self.systemPrompt = systemPrompt; self.turns = turns } }
public struct TraceWarningDTO: Codable, Equatable, Sendable, Identifiable { public let code, source, detail: String; public var id: String { "\(code):\(source):\(detail)" } }
public struct DataRecipeBuildReportDTO: Codable, Equatable, Sendable { public let format: String; public let rowCount, duplicateRowsDropped, secretsRedactedCount, piiEntitiesMaskedCount, totalTokens, p50Tokens, p95Tokens: Int; public let datasetSha256: String; public let outputPath: String?; public let previewLines: [String]; public let warnings: [TraceWarningDTO]; public let mlxLoraCommand: String }
public struct QuantParetoRankDTO: Codable, Equatable, Sendable, Identifiable { public let candidateId, quantLabel, badge, rationale: String; public let isUnslothDynamic, isImatrix, fitsRam, fitsDisk, recommended: Bool; public let paretoScore: UInt32; public var id: String { candidateId } }
public struct AppleSiliconLoraPlanDTO: Codable, Equatable, Sendable { public let baseWeightsBytes, loraAdaptersBytes, optimizerStatesBytes, activationsKvBytes, totalRequiredBytes, usableGpuMemoryBytes: UInt64; public let fits, evictResidentChatFirst: Bool; public let recommendedRank, recommendedLoraLayers, recommendedBatchSize, recommendedMaxSeqLen: UInt32; public let summary, mlxCommand: String }
public struct MatrixCapabilitiesDTO: Codable, Equatable, Sendable { public let images, tools, streaming, reasoningEffort: Bool }
public struct MatrixModelEntryDTO: Codable, Equatable, Sendable, Identifiable { public let id, displayName, family, role, status, runtime, format, repo, revision, primaryFile, license, summary: String; public let builtInModelName, sha256: String?; public let platforms, backends: [String]; public let downloadGB, workingMemoryGB: Double; public let minRamGiB, minVramGiB, minFreeDiskGiB, contextTokens: UInt32; public let minChipTier: UInt8; public let capabilities: MatrixCapabilitiesDTO }
public struct EvaluatedMatrixModelDTO: Codable, Equatable, Sendable, Identifiable { public let model: MatrixModelEntryDTO; public let recommended: Bool; public let recommendedRoles: [String]; public let fitsRam, fitsVram, fitsDisk: Bool; public let fitNote: String; public var id: String { model.id } }
public struct MachineMatrixResolutionDTO: Codable, Equatable, Sendable { public let matrixRevision, matchedTierId, matchedTierLabel, platform, guidance: String; public let defaultModelId: String?; public let recommendedByRole: [String: String]; public let recommendedModels, allowedModels: [EvaluatedMatrixModelDTO]; public let diskConstrainedIds: [String] }
public struct ModelMatrixRefreshResultDTO: Codable, Equatable, Sendable { public let status, matrixRevision: String; public let addedModelIds: [String]; public let resolution: MachineMatrixResolutionDTO }
public struct RepetitionGuardResultDTO: Codable, Equatable, Sendable { public let loopDetected: Bool; public let cleanedText: String; public let trimmedTokens: Int; public let reason: String?; public let suggestedPresencePenalty: Float? }
public struct AdoptableWeightCandidateDTO: Codable, Equatable, Sendable, Identifiable { public let id, source, displayName, format, path: String; public let sizeBytes: UInt64; public let alreadyPinned, fitsRam: Bool }
public struct AgentSessionImportReportDTO: Codable, Equatable, Sendable { public let conversations: [RecipeConversationInputDTO]; public let sourcesScanned: [String]; public let filesScanned, secretsRedacted, piiMasked: Int }
public struct LoraMetricsPointDTO: Codable, Equatable, Sendable, Identifiable { public let iter: UInt32; public let trainLoss, valLoss, tokensPerSec: Double?; public let etaSeconds: UInt64?; public var id: UInt32 { iter } }
public struct SpeculativeQualificationReportDTO: Codable, Equatable, Sendable { public let keepEnabled: Bool; public let baselineTokPerSec, draftTokPerSec, speedupRatio: Double; public let summary: String }
public struct LocalRoutineSpecDTO: Codable, Equatable, Sendable, Identifiable {
    public let id, title, scheduleCron, prompt: String; public let allowWebResearch, enabled: Bool; public let lastRunAt, lastSummary: String?
    public init(id: String = UUID().uuidString, title: String, scheduleCron: String, prompt: String, allowWebResearch: Bool, enabled: Bool = true, lastRunAt: String? = nil, lastSummary: String? = nil) { self.id = id; self.title = title; self.scheduleCron = scheduleCron; self.prompt = prompt; self.allowWebResearch = allowWebResearch; self.enabled = enabled; self.lastRunAt = lastRunAt; self.lastSummary = lastSummary }
}
public struct RoutineExecutionPlanDTO: Codable, Equatable, Sendable { public let routineId, networkMode, redactedQuery, note: String; public let webSearchAllowed, routeViaTor: Bool; public let redactedEntities: Int }

public extension CloakFFI {
    static func inspectGGUF(at path: String) throws -> GGUFMetadata { struct R: Encodable { let path: String }; return try invoke("gguf.inspect", params: R(path: path)) }
    static func inspectLocalGGUF(at path: String, hostRamBytes: UInt64, hostFreeDiskBytes: UInt64? = nil) throws -> ModelArtifactDTO { struct R: Encodable { let path: String; let hostRamBytes: UInt64; let hostFreeDiskBytes: UInt64? }; return try invoke("models.inspect_local_gguf", params: R(path: path, hostRamBytes: hostRamBytes, hostFreeDiskBytes: hostFreeDiskBytes)) }
    static func inspectHFRepo(repoRef: String, preferredFile: String? = nil, securityProfile: String, offlineSessionEnforced: Bool, bearerToken: String? = nil, hostRamBytes: UInt64, hostFreeDiskBytes: UInt64? = nil) throws -> HfRepoInspectionDTO {
        struct R: Encodable { let repoRef: String; let preferredFile: String?; let securityProfile: String; let offlineSessionEnforced: Bool; let bearerToken: String?; let hostRamBytes: UInt64; let hostFreeDiskBytes: UInt64? }
        return try invoke("models.inspect_hf_repo", params: R(repoRef: repoRef, preferredFile: preferredFile, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced, bearerToken: bearerToken, hostRamBytes: hostRamBytes, hostFreeDiskBytes: hostFreeDiskBytes))
    }
    static func searchHFGGUF(query: String, limit: Int = 10, securityProfile: String, offlineSessionEnforced: Bool) throws -> HfSearchResponseDTO { struct R: Encodable { let query: String; let limit: Int; let securityProfile: String; let offlineSessionEnforced: Bool }; return try invoke("models.search_hf_gguf", params: R(query: query, limit: limit, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced)) }
    static func listPinnedArtifacts(dataDir: String? = nil) throws -> PinnedArtifactStoreDTO { struct R: Encodable { let dataDir: String? }; return try invoke("models.list_pinned_artifacts", params: R(dataDir: dataDir)) }
    static func pinArtifact(_ artifact: ModelArtifactDTO, dataDir: String? = nil) throws -> PinnedArtifactStoreDTO { struct R: Encodable { let dataDir: String?; let artifact: ModelArtifactDTO }; struct O: Decodable { let addedSideBySide: Bool; let store: PinnedArtifactStoreDTO }; return try (invoke("models.pin_artifact", params: R(dataDir: dataDir, artifact: artifact)) as O).store }
    static func removePinnedArtifact(id: String, dataDir: String? = nil) throws -> PinnedArtifactStoreDTO { struct R: Encodable { let dataDir: String?; let artifactId: String }; struct O: Decodable { let removed: Bool; let store: PinnedArtifactStoreDTO }; return try (invoke("models.remove_pinned_artifact", params: R(dataDir: dataDir, artifactId: id)) as O).store }
    static func setActivePinnedArtifact(id: String?, dataDir: String? = nil) throws -> PinnedArtifactStoreDTO { struct R: Encodable { let dataDir: String?; let artifactId: String? }; return try invoke("models.set_active_pinned_artifact", params: R(dataDir: dataDir, artifactId: id)) }
    static func smokeCheckLoopback(baseURL: String, modelID: String, artifactID: String, hardwareSummary: String, runJSONFixture: Bool = true, dataDir: String? = nil, persist: Bool = true) throws -> SmokeCheckResponseDTO {
        struct R: Encodable { let dataDir: String?; let baseUrl, modelId, artifactId, hardwareSummary: String; let runJsonFixture, persist: Bool }
        return try invoke("models.smoke_check_loopback", params: R(dataDir: dataDir, baseUrl: baseURL, modelId: modelID, artifactId: artifactID, hardwareSummary: hardwareSummary, runJsonFixture: runJSONFixture, persist: persist))
    }
    static func startCustomModelDownload(modelsDir: String, modelID: String, files: [ModelFileSpecDTO], securityProfile: String? = nil, offlineSessionEnforced: Bool = false) throws -> ModelDownloadStartDTO { struct R: Encodable { let modelsDir, modelId: String; let files: [ModelFileSpecDTO]; let securityProfile: String?; let offlineSessionEnforced: Bool }; return try invoke("models.download_start", params: R(modelsDir: modelsDir, modelId: modelID, files: files, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced)) }
    static func startCuratedModelDownload(
        modelsDir: String,
        modelID: String,
        securityProfile: String? = nil,
        offlineSessionEnforced: Bool = false
    ) throws -> ModelDownloadStartDTO {
        struct Req: Encodable {
            let modelsDir: String
            let modelId: String
            let securityProfile: String?
            let offlineSessionEnforced: Bool
        }
        return try invoke(
            "models.download_start",
            params: Req(
                modelsDir: modelsDir,
                modelId: modelID,
                securityProfile: securityProfile,
                offlineSessionEnforced: offlineSessionEnforced
            )
        )
    }
    static func inspectCuratedModelStatus(
        modelsDir: String,
        modelID: String,
        verifySha256: Bool = true
    ) throws -> CuratedModelDiskStatusDTO {
        struct Req: Encodable {
            let modelsDir: String
            let modelId: String
            let verifySha256: Bool
        }
        return try invoke(
            "models.inspect_curated_status",
            params: Req(modelsDir: modelsDir, modelId: modelID, verifySha256: verifySha256)
        )
    }
    static func deleteCuratedModel(modelsDir: String, modelID: String) throws {
        struct Req: Encodable {
            let modelsDir: String
            let modelId: String
        }
        try invokeVoid(
            "models.delete_preserving_shared",
            params: Req(modelsDir: modelsDir, modelId: modelID)
        )
    }
    static func pollCustomModelDownload(taskID: String) throws -> ModelDownloadTaskSnapshotDTO { struct R: Encodable { let taskId: String }; return try invoke("models.download_progress", params: R(taskId: taskID)) }
    static func cancelCustomModelDownload(taskID: String) throws -> Bool { struct R: Encodable { let taskId: String }; struct O: Decodable { let cancelled: Bool }; return try (invoke("models.download_cancel", params: R(taskId: taskID)) as O).cancelled }
    static func inspectLocalMLX(dir: String, hostRamBytes: UInt64, hostFreeDiskBytes: UInt64? = nil) throws -> ModelArtifactDTO { struct R: Encodable { let dir: String; let hostRamBytes: UInt64; let hostFreeDiskBytes: UInt64? }; return try invoke("models.inspect_local_mlx", params: R(dir: dir, hostRamBytes: hostRamBytes, hostFreeDiskBytes: hostFreeDiskBytes)) }
    static func inspectHFMLXRepo(repoRef: String, securityProfile: String, offlineSessionEnforced: Bool, hostRamBytes: UInt64, hostFreeDiskBytes: UInt64? = nil) throws -> HfMlxInspectionDTO { struct R: Encodable { let repoRef, securityProfile: String; let offlineSessionEnforced: Bool; let hostRamBytes: UInt64; let hostFreeDiskBytes: UInt64? }; return try invoke("models.inspect_hf_mlx_repo", params: R(repoRef: repoRef, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced, hostRamBytes: hostRamBytes, hostFreeDiskBytes: hostFreeDiskBytes)) }
    static func searchHFMLX(query: String, limit: Int = 8, securityProfile: String, offlineSessionEnforced: Bool) throws -> HfSearchResponseDTO { struct R: Encodable { let query: String; let limit: Int; let securityProfile: String; let offlineSessionEnforced: Bool }; return try invoke("models.search_hf_mlx", params: R(query: query, limit: limit, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced)) }
    static func runExtendedEval(baseURL: String, modelID: String, artifactID: String, profile: ExecutionProfileDTO, hardwareSummary: String, dataDir: String? = nil, persist: Bool = true) throws -> ExtendedEvalSummaryDTO {
        struct R: Encodable { let dataDir: String?; let baseUrl, modelId, artifactId, hardwareSummary: String; let profile: ExecutionProfileDTO; let warmupRuns, sampleRuns: UInt32; let runJsonFixture, runToolFixture, persist: Bool }
        return try invoke("models.extended_eval", params: R(dataDir: dataDir, baseUrl: baseURL, modelId: modelID, artifactId: artifactID, hardwareSummary: hardwareSummary, profile: profile, warmupRuns: 1, sampleRuns: 3, runJsonFixture: true, runToolFixture: true, persist: persist))
    }
    static func compareProfiles(prompt: String, baselineLabel: String, baselineArtifactID: String, baselineBaseURL: String, baselineModelID: String, baselineFingerprint: String, candidateLabel: String, candidateArtifactID: String, candidateBaseURL: String, candidateModelID: String, candidateFingerprint: String) throws -> ProfileComparisonReportDTO {
        struct T: Encodable { let label, artifactId, baseUrl, modelId, profileFingerprint: String }; struct R: Encodable { let prompt: String; let baseline, candidate: T; let maxTokens: UInt32; let referenceUsdPerMillionTokens: Double }
        return try invoke("models.compare_profiles", params: R(prompt: prompt, baseline: T(label: baselineLabel, artifactId: baselineArtifactID, baseUrl: baselineBaseURL, modelId: baselineModelID, profileFingerprint: baselineFingerprint), candidate: T(label: candidateLabel, artifactId: candidateArtifactID, baseUrl: candidateBaseURL, modelId: candidateModelID, profileFingerprint: candidateFingerprint), maxTokens: 192, referenceUsdPerMillionTokens: 3.0))
    }
    static func checkOfflineReadiness(workflowName: String, securityProfile: String, offlineSessionEnforced: Bool, hasVerifiedLocalModel: Bool, activeModelLabel: String?, localEngineAvailable: Bool, ragFolderCount: Int, requiresRagFolders: Bool, offlineDatasetCount: Int, requiresOfflineDataset: Bool) throws -> OfflineReadinessReportDTO {
        struct R: Encodable { let workflowName, securityProfile: String; let offlineSessionEnforced, hasVerifiedLocalModel: Bool; let activeModelLabel: String?; let localEngineAvailable: Bool; let ragFolderCount: Int; let requiresRagFolders: Bool; let offlineDatasetCount: Int; let requiresOfflineDataset: Bool }
        return try invoke("models.offline_readiness", params: R(workflowName: workflowName, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced, hasVerifiedLocalModel: hasVerifiedLocalModel, activeModelLabel: activeModelLabel, localEngineAvailable: localEngineAvailable, ragFolderCount: ragFolderCount, requiresRagFolders: requiresRagFolders, offlineDatasetCount: offlineDatasetCount, requiresOfflineDataset: requiresOfflineDataset))
    }
    static func platformIsolationPosture() throws -> PlatformIsolationPostureDTO { try invoke("models.platform_isolation_posture") }
    static func mobileCompanionPinnedModels(dataDir: String? = nil) throws -> [MobileMeshPinnedModelDTO] { struct R: Encodable { let dataDir: String? }; return try invoke("models.export_mobile_mesh_models", params: R(dataDir: dataDir)) }
    static func exportModelRecipeJSON(artifactID: String, sourceDeviceLabel: String, dataDir: String? = nil) throws -> String {
        struct R: Encodable { let dataDir: String?; let artifactId, sourceDeviceLabel: String }
        return String(data: try invokeRawJSONData("models.export_recipe_bundle", params: R(dataDir: dataDir, artifactId: artifactID, sourceDeviceLabel: sourceDeviceLabel)), encoding: .utf8) ?? "{}"
    }
    static func importModelRecipeJSON(_ recipeJSON: String, dataDir: String? = nil) throws -> PinnedArtifactStoreDTO { struct R: Encodable { let dataDir: String?; let recipeJson: String }; struct O: Decodable { let store: PinnedArtifactStoreDTO }; return try (invoke("models.import_recipe_bundle", params: R(dataDir: dataDir, recipeJson: recipeJSON)) as O).store }
    static func recommendedModels(ramBytes: UInt64, engineBuild: UInt32? = nil) throws -> [CatalogModelPick] { struct R: Encodable { let ramBytes: UInt64; let engineBuild: UInt32? }; return try invoke("models.recommended", params: R(ramBytes: ramBytes, engineBuild: engineBuild)) }
    static func loadUserModelOverrides(path: String? = nil) throws -> UserModelOverridesReport { struct R: Encodable { let path: String? }; return try invoke("models.user_overrides", params: R(path: path)) }
    static func checkModelUpdates(profile: String, modelsDir: String, baseURL: String? = nil) throws -> [ModelUpdateInfo] { struct R: Encodable { let profile, modelsDir: String; let baseUrl: String? }; return try invoke("models.check_updates", params: R(profile: profile, modelsDir: modelsDir, baseUrl: baseURL)) }
    static func kvCacheStatus(dir: String? = nil, maxBytes: UInt64? = nil) throws -> EncryptedKVCacheStatus { struct R: Encodable { let dir: String?; let maxBytes: UInt64? }; return try invoke("kv_cache.status", params: R(dir: dir, maxBytes: maxBytes)) }
    @discardableResult static func shredKVCache(dir: String? = nil) throws -> Int { struct R: Encodable { let dir: String? }; struct O: Decodable { let shredded: Int }; return try (invoke("kv_cache.shred_all", params: R(dir: dir)) as O).shredded }
    static func hermesStatus(home: String, openAIBaseURL: String, contextMCPURL: String, searchDirs: [String]? = nil, checkAppBundles: Bool = true) throws -> HermesInstallationStatusDTO { struct R: Encodable { let home, openaiBaseUrl, contextMcpUrl: String; let searchDirs: [String]?; let checkAppBundles: Bool }; return try invoke("agents.hermes_status", params: R(home: home, openaiBaseUrl: openAIBaseURL, contextMcpUrl: contextMCPURL, searchDirs: searchDirs, checkAppBundles: checkAppBundles)) }
    static func wireHermes(options: HermesWireOptionsDTO, apiKey: String, baseURL: String, openAIBaseURL: String, contextMCPURL: String, home: String, backupDir: String? = nil) throws -> HermesWireOutcomeDTO { struct R: Encodable { let options: HermesWireOptionsDTO; let apiKey, baseUrl, openaiBaseUrl, contextMcpUrl, home: String; let backupDir: String? }; return try invoke("agents.wire_hermes", params: R(options: options, apiKey: apiKey, baseUrl: baseURL, openaiBaseUrl: openAIBaseURL, contextMcpUrl: contextMCPURL, home: home, backupDir: backupDir)) }
    @discardableResult static func unwireHermes(profileName: String? = nil, home: String, backupDir: String? = nil) throws -> Bool { struct R: Encodable { let profileName: String?; let home: String; let backupDir: String? }; struct O: Decodable { let changed: Bool }; return try (invoke("agents.unwire_hermes", params: R(profileName: profileName, home: home, backupDir: backupDir)) as O).changed }
    static func auditHermesCloudMigration(profileName: String? = nil, home: String) throws -> HermesCloudAuditReportDTO { struct R: Encodable { let profileName: String?; let home: String }; return try invoke("agents.audit_hermes_cloud_migration", params: R(profileName: profileName, home: home)) }
    static func exportHermesCloudBundle(profileName: String? = nil, home: String, outputDir: String, maskPII: Bool = true, privateWords: [String] = []) throws -> HermesCloudBundleExportDTO { struct R: Encodable { let profileName: String?; let home, outputDir: String; let maskPii: Bool; let privateWords: [String] }; return try invoke("agents.export_hermes_cloud_bundle", params: R(profileName: profileName, home: home, outputDir: outputDir, maskPii: maskPII, privateWords: privateWords)) }
    static func hermesRemoteMCPStatus(dataDir: String? = nil, securityProfile: String, offlineSessionEnforced: Bool) throws -> HermesRemoteMcpStatusDTO { struct R: Encodable { let dataDir: String?; let securityProfile: String; let offlineSessionEnforced: Bool }; return try invoke("agents.hermes_remote_mcp_status", params: R(dataDir: dataDir, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced)) }
    static func createHermesRemoteMCPLease(dataDir: String? = nil, doorPort: UInt16, label: String, ttlMinutes: UInt32 = 60, allowMemory: Bool = false, allowWriteDraft: Bool = false, securityProfile: String, offlineSessionEnforced: Bool) throws -> HermesRemoteMcpCreateOutcomeDTO { struct R: Encodable { let dataDir: String?; let doorPort: UInt16; let label: String; let ttlMinutes: UInt32; let allowMemory, allowWriteDraft: Bool; let securityProfile: String; let offlineSessionEnforced: Bool }; return try invoke("agents.hermes_remote_mcp_create", params: R(dataDir: dataDir, doorPort: doorPort, label: label, ttlMinutes: ttlMinutes, allowMemory: allowMemory, allowWriteDraft: allowWriteDraft, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced)) }
    static func appPlatformDomainCatalog() throws -> DomainCatalogDTO {
        struct EmptyParams: Encodable {}
        return try invoke("app_platform.domain_catalog", params: EmptyParams())
    }
    static func createRemoteMCPLease(
        dataDir: String? = nil, doorPort: UInt16, label: String, ttlMinutes: UInt32 = 60,
        allowContextRead: Bool = true, allowMemory: Bool = false, allowWriteDraft: Bool = false,
        allowTaskmarketRead: Bool = false, allowTaskmarketPropose: Bool = false,
        domainGrants: [String: RemoteMCPDomainGrantDTO] = [:],
        securityProfile: String, offlineSessionEnforced: Bool
    ) throws -> HermesRemoteMcpCreateOutcomeDTO {
        struct R: Encodable {
            let dataDir: String?
            let doorPort: UInt16
            let label: String
            let ttlMinutes: UInt32
            let allowContextRead, allowMemory, allowWriteDraft, allowTaskmarketRead, allowTaskmarketPropose: Bool
            let domainGrants: [String: RemoteMCPDomainGrantDTO]
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        return try invoke("agents.remote_mcp_create", params: R(
            dataDir: dataDir, doorPort: doorPort, label: label, ttlMinutes: ttlMinutes,
            allowContextRead: allowContextRead, allowMemory: allowMemory, allowWriteDraft: allowWriteDraft,
            allowTaskmarketRead: allowTaskmarketRead, allowTaskmarketPropose: allowTaskmarketPropose,
            domainGrants: domainGrants, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced
        ))
    }
    static func buildHarnessLaunchPlan(toolID: String, toolName: String, toolPath: String, workspacePath: String, promptSeed: String, taskID: String, doorPort: UInt16, customTemplate: String? = nil) throws -> HarnessLaunchPlanDTO { struct T: Encodable { let id, name, path: String; let wired, wsl: Bool }; struct R: Encodable { let tool: T; let workspacePath, promptSeed, taskId: String; let doorPort: UInt16; let customTemplate: String? }; return try invoke("agents.build_harness_launch_plan", params: R(tool: T(id: toolID, name: toolName, path: toolPath, wired: false, wsl: false), workspacePath: workspacePath, promptSeed: promptSeed, taskId: taskID, doorPort: doorPort, customTemplate: customTemplate)) }
    @discardableResult static func revokeHermesRemoteMCPLease(dataDir: String? = nil, leaseID: String? = nil) throws -> Int { struct R: Encodable { let dataDir, leaseId: String? }; struct O: Decodable { let revoked: Int }; return try (invoke("agents.hermes_remote_mcp_revoke", params: R(dataDir: dataDir, leaseId: leaseID)) as O).revoked }
    static func validateHermesRemoteMCPToken(dataDir: String? = nil, token: String, securityProfile: String, offlineSessionEnforced: Bool) throws -> HermesRemoteMcpValidatedDTO? { struct R: Encodable { let dataDir: String?; let token, securityProfile: String; let offlineSessionEnforced: Bool }; return try invoke("agents.hermes_remote_mcp_validate", params: R(dataDir: dataDir, token: token, securityProfile: securityProfile, offlineSessionEnforced: offlineSessionEnforced)) }
    static func scrubAndRecordHermesRemoteMCP(dataDir: String? = nil, leaseID: String, jsonUTF8: String) throws -> (jsonUTF8: String, secretsRedacted: Int) { struct R: Encodable { let dataDir: String?; let leaseId, jsonUtf8: String }; struct O: Decodable { let jsonUtf8: String; let secretsRedacted: Int }; let out: O = try invoke("agents.hermes_remote_mcp_scrub_and_record", params: R(dataDir: dataDir, leaseId: leaseID, jsonUtf8: jsonUTF8)); return (out.jsonUtf8, out.secretsRedacted) }
    static func listLocalSkills(homeDir: String, dataDir: String? = nil) throws -> [SkillCatalogEntryDTO] {
        struct R: Encodable { let homeDir: String; let dataDir: String? }; return try invoke("local_ai.list_skills", params: R(homeDir: homeDir, dataDir: dataDir))
    }
    static func resolveLocalGrounding(homeDir: String, dataDir: String, projectFolders: [String], threadUserMessages: [String], contextWindowTokens: UInt32, includeAgentsMd: Bool = true) throws -> LocalGroundingResultDTO {
        struct R: Encodable { let homeDir, dataDir: String; let projectFolders, threadUserMessages: [String]; let contextWindowTokens: UInt32; let includeAgentsMd: Bool }
        return try invoke("local_ai.resolve_grounding", params: R(homeDir: homeDir, dataDir: dataDir, projectFolders: projectFolders, threadUserMessages: threadUserMessages, contextWindowTokens: contextWindowTokens, includeAgentsMd: includeAgentsMd))
    }
    static func estimateLocalContextBudget(systemText: String, compactedSummary: String?, recentTurns: [CompactionTurnInputDTO], draftPrompt: String?, contextWindow: UInt32) throws -> ContextBudgetReportDTO {
        struct R: Encodable { let systemText: String; let compactedSummary: String?; let recentTurns: [CompactionTurnInputDTO]; let draftPrompt: String?; let contextWindow: UInt32 }
        return try invoke("local_ai.context_budget", params: R(systemText: systemText, compactedSummary: compactedSummary, recentTurns: recentTurns, draftPrompt: draftPrompt, contextWindow: contextWindow))
    }
    static func buildCompactionPrompt(turns: [CompactionTurnInputDTO], priorSummary: String?) throws -> String {
        struct R: Encodable { let turns: [CompactionTurnInputDTO]; let priorSummary: String? }; struct O: Decodable { let prompt: String }
        return try (invoke("local_ai.compaction_prompt", params: R(turns: turns, priorSummary: priorSummary)) as O).prompt
    }
    static func fallbackExtractiveCompaction(turns: [CompactionTurnInputDTO], priorSummary: String?, maxChars: Int = 1800) throws -> String {
        struct R: Encodable { let turns: [CompactionTurnInputDTO]; let priorSummary: String?; let maxChars: Int }; struct O: Decodable { let summary: String }
        return try (invoke("local_ai.fallback_compact", params: R(turns: turns, priorSummary: priorSummary, maxChars: maxChars)) as O).summary
    }
    static func healLocalToolCalls(completionJSON: String, declaredTools: [String], scanSecrets: Bool = true) throws -> ToolHealOutcomeDTO {
        struct R: Encodable { let completionJson: String; let declaredTools: [String]; let scanSecrets: Bool }; return try invoke("local_ai.heal_tool_calls", params: R(completionJson: completionJSON, declaredTools: declaredTools, scanSecrets: scanSecrets))
    }
    static func stripLeakedToolMarkup(_ text: String) throws -> (cleaned: String, strippedCount: Int) {
        struct R: Encodable { let text: String }; struct O: Decodable { let cleaned: String; let strippedCount: Int }; let out: O = try invoke("local_ai.strip_tool_markup", params: R(text: text)); return (out.cleaned, out.strippedCount)
    }
    static func pruneLeanLocalRequest(requestJSON: String, extraAllowed: [String] = []) throws -> LeanLocalPruneOutcomeDTO {
        struct R: Encodable { let requestJson: String; let extraAllowed: [String] }; return try invoke("local_ai.prune_lean_local", params: R(requestJson: requestJSON, extraAllowed: extraAllowed))
    }
    static func buildLocalDataRecipe(format: String, conversations: [RecipeConversationInputDTO], sourceFiles: [String], dataDir: String?, includeTaskmarketPlaybooks: Bool, scrubSecrets: Bool, maskPII: Bool, privateWords: [String], includeThinking: Bool, hostRamBytes: UInt64, outputPath: String?) throws -> DataRecipeBuildReportDTO {
        struct R: Encodable { let format: String; let conversations: [RecipeConversationInputDTO]; let sourceFiles: [String]; let dataDir: String?; let includeTaskmarketPlaybooks, scrubSecrets, maskPii: Bool; let privateWords: [String]; let includeThinking: Bool; let hostRamBytes: UInt64; let outputPath: String? }
        return try invoke("local_ai.build_data_recipe", params: R(format: format, conversations: conversations, sourceFiles: sourceFiles, dataDir: dataDir, includeTaskmarketPlaybooks: includeTaskmarketPlaybooks, scrubSecrets: scrubSecrets, maskPii: maskPII, privateWords: privateWords, includeThinking: includeThinking, hostRamBytes: hostRamBytes, outputPath: outputPath))
    }
    static func rankGGUFPareto(candidates: [HfGgufCandidateDTO], hostRamBytes: UInt64, hostFreeDiskBytes: UInt64?) throws -> [QuantParetoRankDTO] {
        struct R: Encodable { let candidates: [HfGgufCandidateDTO]; let hostRamBytes: UInt64; let hostFreeDiskBytes: UInt64? }; return try invoke("local_ai.rank_gguf_pareto", params: R(candidates: candidates, hostRamBytes: hostRamBytes, hostFreeDiskBytes: hostFreeDiskBytes))
    }
    static func estimateAppleSiliconLoraPlan(modelWeightBytes: UInt64, contextLength: UInt32, hostRamBytes: UInt64, residentChatBytes: UInt64 = 0, loraRank: UInt32 = 16, batchSize: UInt32 = 1, quantBits: UInt8 = 4) throws -> AppleSiliconLoraPlanDTO {
        struct R: Encodable { let modelWeightBytes: UInt64; let contextLength: UInt32; let hostRamBytes, residentChatBytes: UInt64; let loraRank, batchSize: UInt32; let quantBits: UInt8 }
        return try invoke("local_ai.estimate_lora_plan", params: R(modelWeightBytes: modelWeightBytes, contextLength: contextLength, hostRamBytes: hostRamBytes, residentChatBytes: residentChatBytes, loraRank: loraRank, batchSize: batchSize, quantBits: quantBits))
    }
    static func resolveModelMatrix(dataDir: String? = nil, platform: String? = nil, ramGiB: UInt32? = nil, vramGiB: UInt32? = nil, backend: String? = nil, chipTier: UInt8 = 0, freeDiskGiB: UInt32? = nil) throws -> MachineMatrixResolutionDTO {
        struct R: Encodable { let dataDir, platform, backend: String?; let ramGib, vramGib, freeDiskGib: UInt32?; let chipTier: UInt8 }
        return try invoke("local_ai.resolve_model_matrix", params: R(dataDir: dataDir, platform: platform, backend: backend, ramGib: ramGiB, vramGib: vramGiB, freeDiskGib: freeDiskGiB, chipTier: chipTier))
    }
    static func refreshModelMatrix(dataDir: String? = nil, profile: String, offlineSession: Bool = false, platform: String? = nil, ramGiB: UInt32? = nil, vramGiB: UInt32? = nil, backend: String? = nil, chipTier: UInt8 = 0, freeDiskGiB: UInt32? = nil, knownModelIds: [String] = [], baseURL: String? = nil) throws -> ModelMatrixRefreshResultDTO {
        struct R: Encodable { let dataDir, profile, platform, backend, baseUrl: String?; let offlineSession: Bool; let ramGib, vramGib, freeDiskGib: UInt32?; let chipTier: UInt8; let knownModelIds: [String] }
        return try invoke("local_ai.refresh_model_matrix", params: R(dataDir: dataDir, profile: profile, platform: platform, backend: backend, baseUrl: baseURL, offlineSession: offlineSession, ramGib: ramGiB, vramGib: vramGiB, freeDiskGib: freeDiskGiB, chipTier: chipTier, knownModelIds: knownModelIds))
    }
    static func applyThinkingBudget(requestJSON: String, budgetTokens: UInt32?) throws -> (dataUtf8: String, applied: Bool) {
        struct R: Encodable { let requestJson: String; let budgetTokens: UInt32? }; struct O: Decodable { let dataUtf8: String; let applied: Bool }; let o: O = try invoke("local_ai.apply_thinking_budget", params: R(requestJson: requestJSON, budgetTokens: budgetTokens)); return (o.dataUtf8, o.applied)
    }
    static func cutThoughtContinuation(partial: String) throws -> String {
        struct R: Encodable { let partial: String }; struct O: Decodable { let continuation: String }; return try (invoke("local_ai.cut_thought_continuation", params: R(partial: partial)) as O).continuation
    }
    static func guardRepetitionLoop(_ text: String) throws -> RepetitionGuardResultDTO {
        struct R: Encodable { let text: String }; return try invoke("local_ai.guard_repetition_loop", params: R(text: text))
    }
    static func guardCompletionLoops(completionJSON: String) throws -> (dataUtf8: String, trimmedTokens: Int) {
        struct R: Encodable { let completionJson: String }; struct O: Decodable { let dataUtf8: String; let trimmedTokens: Int }; let o: O = try invoke("local_ai.guard_completion_loops", params: R(completionJson: completionJSON)); return (o.dataUtf8, o.trimmedTokens)
    }
    static func scanAdoptableWeights(homeDir: String, dataDir: String? = nil, hostRamBytes: UInt64) throws -> [AdoptableWeightCandidateDTO] {
        struct R: Encodable { let homeDir: String; let dataDir: String?; let hostRamBytes: UInt64 }; return try invoke("local_ai.scan_adoptable_weights", params: R(homeDir: homeDir, dataDir: dataDir, hostRamBytes: hostRamBytes))
    }
    static func adoptWeightZeroCopy(sourcePath: String, dataDir: String? = nil, hostRamBytes: UInt64, freeDiskBytes: UInt64? = nil) throws -> ModelArtifactDTO {
        struct R: Encodable { let sourcePath: String; let dataDir: String?; let hostRamBytes: UInt64; let freeDiskBytes: UInt64? }; return try invoke("local_ai.adopt_weight_zero_copy", params: R(sourcePath: sourcePath, dataDir: dataDir, hostRamBytes: hostRamBytes, freeDiskBytes: freeDiskBytes))
    }
    static func importExternalAgentSessions(homeDir: String, sources: [String] = [], scrubSecrets: Bool = true, maskPII: Bool = true, privateWords: [String] = [], maxSessions: Int = 15) throws -> AgentSessionImportReportDTO {
        struct R: Encodable { let homeDir: String; let sources: [String]; let scrubSecrets, maskPii: Bool; let privateWords: [String]; let maxSessions: Int }; return try invoke("local_ai.import_agent_sessions", params: R(homeDir: homeDir, sources: sources, scrubSecrets: scrubSecrets, maskPii: maskPII, privateWords: privateWords, maxSessions: maxSessions))
    }
    static func parseLoraMetricLine(_ line: String, totalIters: UInt32, step1StartedMs: UInt64?, nowMs: UInt64) throws -> LoraMetricsPointDTO? {
        struct R: Encodable { let line: String; let totalIters: UInt32; let step1StartedMs: UInt64?; let nowMs: UInt64 }; return try invoke("local_ai.lora_parse_metric", params: R(line: line, totalIters: totalIters, step1StartedMs: step1StartedMs, nowMs: nowMs))
    }
    static func qualifySpeculativeLoopback(baseURL: String, targetModel: String, draftModel: String) throws -> SpeculativeQualificationReportDTO {
        struct R: Encodable { let baseUrl, targetModel, draftModel: String }; return try invoke("local_ai.speculative_qualify", params: R(baseUrl: baseURL, targetModel: targetModel, draftModel: draftModel))
    }
    static func localAIMcpToolDefsJSON() throws -> Data { try invokeRawJSONData("local_ai.mcp_tool_defs") }
    static func localAIMcpDispatch(dataDir: String?, homeDir: String?, name: String, argumentsJSON: Data, profile: String) throws -> Data {
        var obj: [String: Any] = ["name": name, "profile": profile]
        if let dataDir { obj["dataDir"] = dataDir }; if let homeDir { obj["homeDir"] = homeDir }
        if let argsObj = try? JSONSerialization.jsonObject(with: argumentsJSON) { obj["arguments"] = argsObj }
        return try invokeRawJSONData("local_ai.mcp_dispatch", rawParamsJSON: String(data: try JSONSerialization.data(withJSONObject: obj), encoding: .utf8) ?? "{}")
    }
    struct TaskMarginCheckDTO: Decodable, Sendable {
        public let taskId: String; public let allowed: Bool
        public let remainingMicroUsd, maxCloudSpendMicroUsd, spentCloudMicroUsd: UInt64; public let reason: String?
    }
    struct AdvisoryDisclosureReviewDTO: Decodable, Sendable {
        public let flagged: Bool; public let concerns: [String]; public let summary, modelId, advisoryDisclaimer: String
    }
    struct EconomyRouteDecisionDTO: Decodable, Sendable {
        public let decision: String; public let preferLocalFirst: Bool; public let complexityScore: Int; public let reason: String
        public var headerValue: String {
            switch decision {
            case "escalatePrivateCloud": "escalated"
            case "localFallbackCloudBlocked": "local-fallback"
            default: "local"
            }
        }
    }
    static func classifyEconomyRoute(requestJSON: String, securityProfile: String, offlineEnforced: Bool, appLocalOnly: Bool, localAvailable: Bool, cloudAvailable: Bool, priorLocalFailures: UInt32 = 0, taskMarginAllowsCloud: Bool = true) throws -> EconomyRouteDecisionDTO {
        struct R: Encodable {
            let requestJson, securityProfile: String; let offlineEnforced, appLocalOnly, localAvailable, cloudAvailable, taskMarginAllowsCloud: Bool; let priorLocalFailures: UInt32
        }
        return try invoke("taskmarket.classify_economy_route", params: R(requestJson: requestJSON, securityProfile: securityProfile, offlineEnforced: offlineEnforced, appLocalOnly: appLocalOnly, localAvailable: localAvailable, cloudAvailable: cloudAvailable, taskMarginAllowsCloud: taskMarginAllowsCloud, priorLocalFailures: priorLocalFailures))
    }
    static func registerTaskMarginBudget(dataDir: String, taskID: String, rewardMicroUSD: UInt64, marginCapBps: UInt16, harnessID: String? = nil) throws {
        struct R: Encodable { let dataDir, taskId: String; let rewardMicroUsd: UInt64; let marginCapBps: UInt16; let harnessId: String? }
        try invokeVoid("taskmarket.register_margin_budget", params: R(dataDir: dataDir, taskId: taskID, rewardMicroUsd: rewardMicroUSD, marginCapBps: marginCapBps, harnessId: harnessID))
    }
    static func checkTaskMarginBudget(dataDir: String, taskID: String, estimatedMicroUSD: UInt64) throws -> TaskMarginCheckDTO? {
        struct R: Encodable { let dataDir, taskId: String; let estimatedMicroUsd: UInt64 }
        struct O: Decodable { let check: TaskMarginCheckDTO? }
        return try (invoke("taskmarket.check_margin_budget", params: R(dataDir: dataDir, taskId: taskID, estimatedMicroUsd: estimatedMicroUSD)) as O).check
    }
    static func recordTaskCloudSpend(dataDir: String, taskID: String, spentMicroUSD: UInt64, harnessID: String? = nil) throws {
        struct R: Encodable { let dataDir, taskId: String; let spentMicroUsd: UInt64; let harnessId: String? }
        try invokeVoid("taskmarket.record_cloud_spend", params: R(dataDir: dataDir, taskId: taskID, spentMicroUsd: spentMicroUSD, harnessId: harnessID))
    }
    static func runLocalDisclosureReview(baseURL: String, modelID: String, draftText: String, userRule: String) throws -> AdvisoryDisclosureReviewDTO {
        struct R: Encodable { let baseUrl, modelId, draftText, userRule: String }
        return try invoke("taskmarket.run_local_disclosure_review", params: R(baseUrl: baseURL, modelId: modelID, draftText: draftText, userRule: userRule))
    }
    static func prepareTaskmarketCompanionApprovalData(dataDir: String, opID: String) throws -> Data? {
        struct R: Encodable { let dataDir, opId: String }
        let raw = try invokeRawJSONData("taskmarket.prepare_companion_approval", params: R(dataDir: dataDir, opId: opID))
        guard let obj = try JSONSerialization.jsonObject(with: raw) as? [String: Any], let appObj = obj["approval"], !(appObj is NSNull) else { return nil }
        return try JSONSerialization.data(withJSONObject: appObj)
    }

    // MARK: - Paranoid Mode (Shared Rust Policy & Disclosure Review)

    struct ParanoidStatusDTO: Codable, Equatable, Sendable {
        public let pill: String
        public let pillLabel: String
        public let selectedPosture: String
        public let liveReadiness: String
        public let decision: String
        public let reason: String
        public let externalCloudAgentCaveat: String
        public let localOnlyPreserved: Bool
        public let remoteConsultationReady: Bool
        public let callerCanWidenPermissions: Bool
        public let missingPrerequisite: String?
        public let allowedNextSteps: [String]
    }

    struct ParanoidDisclosedFactDTO: Codable, Equatable, Sendable, Identifiable {
        public let id: String
        public let category: String
        public let excerpt: String
        public let reason: String
        public let replacementHint: String
        public let isCombination: Bool
    }

    struct ParanoidQuoteDTO: Codable, Equatable, Sendable {
        public let model: String
        public let provider: String
        public let destination: String
        public let privacyBoundaryNote: String
        public let maxChargeMicroUsd: UInt64?
        public let remainingBudgetMicroUsd: UInt64?
        public let ceilingEnforceable: Bool
        public let stoppableNow: Bool

        public init(
            model: String,
            provider: String,
            destination: String,
            privacyBoundaryNote: String,
            maxChargeMicroUsd: UInt64?,
            remainingBudgetMicroUsd: UInt64?,
            ceilingEnforceable: Bool,
            stoppableNow: Bool
        ) {
            self.model = model
            self.provider = provider
            self.destination = destination
            self.privacyBoundaryNote = privacyBoundaryNote
            self.maxChargeMicroUsd = maxChargeMicroUsd
            self.remainingBudgetMicroUsd = remainingBudgetMicroUsd
            self.ceilingEnforceable = ceilingEnforceable
            self.stoppableNow = stoppableNow
        }
    }

    struct ParanoidReviewDTO: Codable, Equatable, Sendable {
        public let staysHere: [String]
        public let preservedConstraints: [String]
        public let questionSent: String
        public let recipient: String
        public let model: String
        public let questionSha256: String
        public let stillReveals: [ParanoidDisclosedFactDTO]
        public let viaTor: Bool
        public let blockedReason: String?
        public let quote: ParanoidQuoteDTO
    }

    struct ParanoidStatusParams: Encodable, Sendable {
        public let paranoidEnabled: Bool
        public let offlineSessionEnforced: Bool
        public let localModelReady: Bool
        public let torReady: Bool
        public let coverRequired: Bool
        public let zkapiReady: Bool
        public let rewriterReady: Bool
        public let budgetEnforceable: Bool
        public let pendingQuestionReview: Bool
        public let securityProfile: String
        public let platform: String
        public let remoteRoute: String
        public let coverState: String
        public let installedModelLabel: String?
        public let hostRamGb: UInt64
        public let remainingBudgetMicroUsd: UInt64?
        public let callerRequestedRemote: Bool

        public init(
            paranoidEnabled: Bool,
            offlineSessionEnforced: Bool,
            localModelReady: Bool,
            torReady: Bool,
            coverRequired: Bool,
            zkapiReady: Bool,
            rewriterReady: Bool,
            budgetEnforceable: Bool,
            pendingQuestionReview: Bool,
            securityProfile: String,
            platform: String,
            remoteRoute: String,
            coverState: String,
            installedModelLabel: String?,
            hostRamGb: UInt64,
            remainingBudgetMicroUsd: UInt64?,
            callerRequestedRemote: Bool = false
        ) {
            self.paranoidEnabled = paranoidEnabled
            self.offlineSessionEnforced = offlineSessionEnforced
            self.localModelReady = localModelReady
            self.torReady = torReady
            self.coverRequired = coverRequired
            self.zkapiReady = zkapiReady
            self.rewriterReady = rewriterReady
            self.budgetEnforceable = budgetEnforceable
            self.pendingQuestionReview = pendingQuestionReview
            self.securityProfile = securityProfile
            self.platform = platform
            self.remoteRoute = remoteRoute
            self.coverState = coverState
            self.installedModelLabel = installedModelLabel
            self.hostRamGb = hostRamGb
            self.remainingBudgetMicroUsd = remainingBudgetMicroUsd
            self.callerRequestedRemote = callerRequestedRemote
        }
    }

    static func paranoidStatus(_ params: ParanoidStatusParams) throws -> ParanoidStatusDTO {
        try invoke("paranoid.status", params: params)
    }

    private struct ParanoidPolicyPayload: Encodable {
        let blockSecrets: Bool
        let maskEntities: Bool
        let privateTerms: [String]
    }

    static func paranoidPrepareReview(
        question: String,
        staysHere: [String],
        quote: ParanoidQuoteDTO,
        viaTor: Bool,
        privateTerms: [String] = [],
        priorUserTurns: [String] = []
    ) throws -> ParanoidReviewDTO {
        struct RequestPayload: Encodable {
            let proposedQuestion: String
            let staysHere: [String]
            let policy: ParanoidPolicyPayload
            let priorUserTurns: [String]
            let quote: ParanoidQuoteDTO
            let viaTor: Bool
        }
        return try invoke(
            "paranoid.prepare_review",
            params: RequestPayload(
                proposedQuestion: question,
                staysHere: staysHere,
                policy: ParanoidPolicyPayload(blockSecrets: true, maskEntities: true, privateTerms: privateTerms),
                priorUserTurns: priorUserTurns,
                quote: quote,
                viaTor: viaTor
            )
        )
    }

    static func paranoidRemoveFact(
        review: ParanoidReviewDTO,
        factID: String,
        privateTerms: [String] = [],
        priorUserTurns: [String] = []
    ) throws -> ParanoidReviewDTO {
        struct RequestPayload: Encodable {
            let review: ParanoidReviewDTO
            let factId: String
            let policy: ParanoidPolicyPayload
            let priorUserTurns: [String]
        }
        return try invoke(
            "paranoid.remove_fact",
            params: RequestPayload(
                review: review,
                factId: factID,
                policy: ParanoidPolicyPayload(blockSecrets: true, maskEntities: true, privateTerms: privateTerms),
                priorUserTurns: priorUserTurns
            )
        )
    }

    struct LiveConsultationAttachmentDTO: Codable, Equatable, Sendable {
        public let name: String
        public let charCount: Int

        public init(name: String, charCount: Int) {
            self.name = name
            self.charCount = charCount
        }
    }

    struct LiveConsultationPreviewDTO: Codable, Equatable, Sendable {
        public let review: ParanoidReviewDTO
        public let whatStaysLocal: [String]
        public let fullContextTokens: Int
        public let outboundTokens: Int
        public let tokensSaved: Int
        public let tokenReductionPct: Int
        public let questionSha256: String
    }

    static func paranoidPrepareLiveConsultation(
        draftText: String,
        localAttachments: [LiveConsultationAttachmentDTO],
        localHistoryMessages: [String],
        localNotesCharCount: Int = 0,
        prohibitedLocalValues: [String] = [],
        privateTerms: [String] = [],
        priorRemoteTurns: [String] = [],
        viaTor: Bool = true,
        quote: ParanoidQuoteDTO
    ) throws -> LiveConsultationPreviewDTO {
        struct RequestPayload: Encodable {
            let draftText: String
            let localAttachments: [LiveConsultationAttachmentDTO]
            let localHistoryMessages: [String]
            let localNotesCharCount: Int
            let prohibitedLocalValues: [String]
            let priorRemoteTurns: [String]
            let policy: ParanoidPolicyPayload
            let viaTor: Bool
            let quote: ParanoidQuoteDTO
        }
        return try invoke(
            "paranoid.prepare_live_consultation",
            params: RequestPayload(
                draftText: draftText,
                localAttachments: localAttachments,
                localHistoryMessages: localHistoryMessages,
                localNotesCharCount: localNotesCharCount,
                prohibitedLocalValues: prohibitedLocalValues,
                priorRemoteTurns: priorRemoteTurns,
                policy: ParanoidPolicyPayload(blockSecrets: true, maskEntities: true, privateTerms: privateTerms),
                viaTor: viaTor,
                quote: quote
            )
        )
    }

    static func paranoidIncomingMatchesDigest(
        bodyJSON: String,
        expectedQuestionSha256: String
    ) throws -> Bool {
        struct RequestPayload: Encodable {
            let bodyJson: String
            let expectedQuestionSha256: String
        }
        struct ResponsePayload: Decodable {
            let matches: Bool
        }
        let res: ResponsePayload = try invoke(
            "paranoid.incoming_matches_digest",
            params: RequestPayload(bodyJson: bodyJSON, expectedQuestionSha256: expectedQuestionSha256)
        )
        return res.matches
    }

    static func paranoidVerifyOutbound(
        bodyJSON: String,
        expectedQuestionSha256: String,
        prohibitedValues: [String] = [],
        privateTerms: [String] = [],
        blockSecrets: Bool = true,
        maskEntities: Bool = true
    ) throws {
        struct RequestPayload: Encodable {
            let bodyJson: String
            let expectedQuestionSha256: String
            let prohibitedValues: [String]
            let policy: ParanoidPolicyPayload
        }
        struct ResponsePayload: Decodable {
            let verified: Bool
        }
        let _: ResponsePayload = try invoke(
            "paranoid.verify_outbound",
            params: RequestPayload(
                bodyJson: bodyJSON,
                expectedQuestionSha256: expectedQuestionSha256,
                prohibitedValues: prohibitedValues,
                policy: ParanoidPolicyPayload(blockSecrets: blockSecrets, maskEntities: maskEntities, privateTerms: privateTerms)
            )
        )
    }
}

// MARK: - Adaptive Inference (Phases 1–4A)

public struct AnthropicFeatureCheckDTO: Codable, Equatable, Sendable {
    public let allowed: Bool
    public let elevatedFeatures: [String]?
    public let statusCode: Int?
    public let code: String?
    public let feature: String?
    public let message: String?
}

public struct AdaptedRequestDTO: Codable, Equatable, Sendable {
    public let adaptedJson: String
    public let harnessKind: String
    public let turnKind: String
    public let effectiveEffort: String?
    public let leanTokensSaved: Int
    public let keptLeanTools: [String]?
    public let stickyRoute: String?
    public let stickyModel: String?
}

public struct AdaptiveTurnRecordDTO: Codable, Equatable, Sendable {
    public let sessionAction: String
    public let cachedPrefixTokens: Int
}

public struct HybridRouteSelectionDTO: Codable, Equatable, Sendable {
    public let winnerRoute: String?
    public let estimatedCachedTokens: Int
    public let offloadReason: String?
    public let effectiveCostMicroUsd: UInt64?
}

public struct SpecLaunchCacheKeyDTO: Codable, Equatable, Hashable, Sendable {
    public let modelSha256: String
    public let engineBuild: String
    public let hardwareId: String
    public let vocabFingerprint: UInt64
}

public struct SpecLaunchCacheEntryDTO: Codable, Equatable, Sendable, Identifiable {
    public let key: SpecLaunchCacheKeyDTO
    public let enabled: Bool
    public let maxK: UInt8
    public let baselineTps: Double?
    public let activeTps: Double?
    public let rolledBack: Bool
    public let rollbackReason: String?
    public let updatedAt: String
    public var id: String { "\(key.modelSha256)|\(key.engineBuild)|\(key.hardwareId)|\(key.vocabFingerprint)" }
}

public struct SpecLaunchCacheRecordDTO: Codable, Equatable, Sendable {
    public let entry: SpecLaunchCacheEntryDTO
    public let rolledBackNow: Bool
    public let totalEntries: Int
}

public struct KvSpillDecisionDTO: Codable, Equatable, Sendable {
    public let mode: String
    public let label: String
    public let reason: String
}

public extension CloakFFI {
    static func validateAnthropicFeatures(
        bodyJSON: String,
        betaHeader: String?,
        gatewayPolicy: String
    ) throws -> AnthropicFeatureCheckDTO {
        struct Params: Encodable {
            let bodyJson: String
            let betaHeader: String?
            let gatewayPolicy: String
        }
        return try invoke(
            "adaptive.validate_anthropic_features",
            params: Params(bodyJson: bodyJSON, betaHeader: betaHeader, gatewayPolicy: gatewayPolicy)
        )
    }

    static func adaptHarnessRequest(
        requestJSON: String,
        route: String,
        model: String,
        appID: String?,
        sessionID: String?,
        userAgent: String?,
        sideCallHeader: Bool,
        targetSupportsVision: Bool,
        leanLocalMode: Bool,
        skipMutation: Bool = false
    ) throws -> AdaptedRequestDTO {
        struct Params: Encodable {
            let requestJson: String
            let route: String
            let model: String
            let appId: String?
            let sessionId: String?
            let userAgent: String?
            let sideCallHeader: Bool
            let targetSupportsVision: Bool
            let leanLocalMode: Bool
            let skipMutation: Bool
        }
        return try invoke(
            "adaptive.adapt_request",
            params: Params(
                requestJson: requestJSON,
                route: route,
                model: model,
                appId: appID,
                sessionId: sessionID,
                userAgent: userAgent,
                sideCallHeader: sideCallHeader,
                targetSupportsVision: targetSupportsVision,
                leanLocalMode: leanLocalMode,
                skipMutation: skipMutation
            )
        )
    }

    static func recordAdaptiveTurn(
        requestJSON: String,
        route: String,
        model: String,
        turnKind: String,
        appID: String?,
        sessionID: String?,
        effectiveEffort: String?,
        keptLeanTools: [String]?
    ) throws -> AdaptiveTurnRecordDTO {
        struct Params: Encodable {
            let requestJson: String
            let route: String
            let model: String
            let turnKind: String
            let appId: String?
            let sessionId: String?
            let effectiveEffort: String?
            let keptLeanTools: [String]?
        }
        return try invoke(
            "adaptive.record_turn",
            params: Params(
                requestJson: requestJSON,
                route: route,
                model: model,
                turnKind: turnKind,
                appId: appID,
                sessionId: sessionID,
                effectiveEffort: effectiveEffort,
                keptLeanTools: keptLeanTools
            )
        )
    }

    static func selectHybridRoute(
        candidates: [String],
        promptJSON: String,
        appID: String?,
        activeProfile: String,
        offlineSessionEnforced: Bool,
        appLocalOnly: Bool,
        streaming: Bool,
        gatewayPolicy: String,
        budgetAlphaPct: UInt8,
        dailyUsedFraction: Double?,
        localQueueTokens: Int,
        activeLocalElephants: Int,
        nimbusEnabled: Bool,
        model: String? = nil,
        candidateModels: [String: String]? = nil
    ) throws -> HybridRouteSelectionDTO {
        struct Params: Encodable {
            let candidates: [String]
            let promptJson: String
            let appId: String?
            let activeProfile: String
            let offlineSessionEnforced: Bool
            let appLocalOnly: Bool
            let streaming: Bool
            let gatewayPolicy: String
            let budgetAlphaPct: UInt8
            let dailyUsedFraction: Double?
            let localQueueTokens: Int
            let activeLocalElephants: Int
            let nimbusEnabled: Bool
            let model: String?
            let candidateModels: [String: String]?
        }
        return try invoke(
            "adaptive.select_hybrid_route",
            params: Params(
                candidates: candidates,
                promptJson: promptJSON,
                appId: appID,
                activeProfile: activeProfile,
                offlineSessionEnforced: offlineSessionEnforced,
                appLocalOnly: appLocalOnly,
                streaming: streaming,
                gatewayPolicy: gatewayPolicy,
                budgetAlphaPct: budgetAlphaPct,
                dailyUsedFraction: dailyUsedFraction,
                localQueueTokens: localQueueTokens,
                activeLocalElephants: activeLocalElephants,
                nimbusEnabled: nimbusEnabled,
                model: model,
                candidateModels: candidateModels
            )
        )
    }

    static func clearAdaptiveSessions() {
        let _: [String: Bool]? = try? invoke("adaptive.clear_sessions")
    }

    static func listSpecLaunchCache(dataDir: String? = nil) throws -> [SpecLaunchCacheEntryDTO] {
        struct Params: Encodable { let dataDir: String? }
        return try invoke("adaptive.spec_launch_cache_list", params: Params(dataDir: dataDir))
    }

    static func recordSpecLaunchCache(
        dataDir: String? = nil,
        modelID: String,
        engineBuild: String,
        hardwareID: String,
        vocabFingerprint: UInt64 = 0,
        measuredTps: Double?,
        isBaseline: Bool = false,
        forceRollback: Bool = false,
        rollbackReason: String? = nil
    ) throws -> SpecLaunchCacheRecordDTO {
        struct Params: Encodable {
            let dataDir: String?
            let modelId: String
            let engineBuild: String
            let hardwareId: String
            let vocabFingerprint: UInt64
            let measuredTps: Double?
            let isBaseline: Bool
            let forceRollback: Bool
            let rollbackReason: String?
        }
        return try invoke(
            "adaptive.spec_launch_cache_record",
            params: Params(
                dataDir: dataDir,
                modelId: modelID,
                engineBuild: engineBuild,
                hardwareId: hardwareID,
                vocabFingerprint: vocabFingerprint,
                measuredTps: measuredTps,
                isBaseline: isBaseline,
                forceRollback: forceRollback,
                rollbackReason: rollbackReason
            )
        )
    }

    static func evaluateKvSpillPolicy(
        onBattery: Bool?,
        ssdReadMbS: UInt32?,
        memoryPressureLevel: UInt8,
        thermalThrottled: Bool,
        unsavedRamOnly: Bool
    ) throws -> KvSpillDecisionDTO {
        struct Params: Encodable {
            let onBattery: Bool?
            let ssdReadMbS: UInt32?
            let memoryPressureLevel: UInt8
            let thermalThrottled: Bool
            let unsavedRamOnly: Bool
        }
        return try invoke(
            "adaptive.kv_spill_policy",
            params: Params(
                onBattery: onBattery,
                ssdReadMbS: ssdReadMbS,
                memoryPressureLevel: memoryPressureLevel,
                thermalThrottled: thermalThrottled,
                unsavedRamOnly: unsavedRamOnly
            )
        )
    }

    static func putEncryptedKvSlot(
        dir: String? = nil,
        modelID: String,
        threadID: String,
        payload: Data
    ) throws {
        struct Params: Encodable {
            let dir: String?
            let modelId: String
            let threadId: String
            let payloadBase64: String
        }
        struct Res: Decodable { let hash: String }
        let _: Res = try invoke(
            "kv_cache.put_slot",
            params: Params(
                dir: dir,
                modelId: modelID,
                threadId: threadID,
                payloadBase64: payload.base64EncodedString()
            )
        )
    }

    static func getEncryptedKvSlot(
        dir: String? = nil,
        modelID: String,
        threadID: String
    ) throws -> Data? {
        struct Params: Encodable {
            let dir: String?
            let modelId: String
            let threadId: String
        }
        struct Res: Decodable { let payloadBase64: String? }
        let res: Res = try invoke(
            "kv_cache.get_slot",
            params: Params(dir: dir, modelId: modelID, threadId: threadID)
        )
        return res.payloadBase64.flatMap { Data(base64Encoded: $0) }
    }
}
