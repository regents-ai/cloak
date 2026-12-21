import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI

// MARK: - Shared Swarm DTOs

struct OpenFaceSelection: Codable, Identifiable, Sendable {
    let id, mirrorUrl, repoType, repoId, revision, subset: String
    let partIndex, partTotal: Int64
    let archiveOnly: Bool
    let trustPolicyVersion: String
    let infohashV1, infohashV2, manifestSha256, signedPayloadSha256: String

    var title: String {
        [repoType.capitalized, subset, partTotal > 0 ? "Part \(partIndex) of \(partTotal)" : ""]
            .filter { !$0.isEmpty }.joined(separator: " · ")
    }
    var archiveURL: URL? {
        URL(string: "https://huggingface.co/\(repoType == "dataset" ? "datasets/" : "")\(repoId)/tree/\(revision)")
    }
    var torrentURL: URL? { URL(string: "\(mirrorUrl)/api/v1/torrents/\(infohashV2.lowercased()).torrent") }
}

struct OpenFaceSnapshotSyncDTO: Decodable, Sendable {
    let notModified: Bool
    let staleFallback: Bool
    let viaTor: Bool
    let verifiedEntries: Int
    let rejectedEntries: Int
}

struct SeedingPolicyDTO: Codable, Equatable, Sendable {
    var preset: String
    var uploadCapBps: UInt64
    var byteBudget: UInt64
    var ttlHours: UInt64
    var pauseOnBattery: Bool
    var pauseWhenActive: Bool
    var autoRescueEndangered: Bool
    var storageBudgetBytes: UInt64

    static let politeDefault = SeedingPolicyDTO(
        preset: "polite", uploadCapBps: 5 << 20, byteBudget: 25 << 30, ttlHours: 72,
        pauseOnBattery: true, pauseWhenActive: true, autoRescueEndangered: false, storageBudgetBytes: 50 << 30
    )
}

struct SwarmProposalDTO: Decodable, Identifiable, Sendable {
    let id: String
    let repoId: String
    let infohashV2: String?
    let includePatterns: [String]?
    let rationale: String
    let proposedBy: String
    let status: String
    let createdAt: String
    let verifiedInLocalSnapshot: Bool
}

struct ModelShareStatusDTO: Decodable, Sendable {
    struct Posture: Decodable, Sendable { let platform, sandboxMode, detail: String; let sandboxEnforced: Bool }
    struct Caps: Decodable, Sendable {
        let engineName, engineVersion: String
        let disableUploadCompiled: Bool
        let hybridV1V2Interop: Bool?
    }
    struct FsProbe: Decodable, Sendable { let probed, supportsSparseFiles, supportsHardLinks: Bool; let warning: String? }
    struct Install: Decodable, Identifiable, Sendable {
        let installId, artifactId, groupId, runtimeViewDir: String
        let repoId, licenseSpdx: String?; let totalBytes: UInt64
        var id: String { installId }
    }
    struct Coord: Decodable, Sendable { let policyEpoch: UInt64; let installs: [String: Install]? }
    struct Transfer: Decodable, Identifiable, Sendable {
        let id, kind, repoId, infohashV1, phase: String; let installId, infohashV2, error: String?
        let downloadedBytes, uploadedBytes, totalBytes, downloadSpeedBps, uploadSpeedBps: UInt64; let livePeers: Int
        var selection: OpenFaceSelection?
        var includePatterns: [String]? = nil
    }
    let posture: Posture
    let capabilities: Caps
    let coordinator: Coord
    var liveTransfers: [Transfer]?
    let workerBinaryAvailable: Bool?
    var seedBlocks: [String: String]? = nil
    var fsProbe: FsProbe? = nil
    var seedingPolicy: SeedingPolicyDTO? = nil
    var snapshotInfo: OpenFaceSnapshotSyncDTO? = nil
    var pendingProposals: [SwarmProposalDTO]? = nil
}

struct OpenFaceBrowseDTO: Decodable, Sendable {
    struct Stats: Decodable, Sendable { let verified_repos, endangered_count, active_swarm_seeders: UInt64 }
    struct File: Decodable, Sendable { let path, sha256, url: String; let size: UInt64 }
    struct Item: Decodable, Identifiable, Sendable {
        let repoId, repoType, revision, upstreamUrl, infohashV1, infohashV2, health, trustBadge, summary, torrentUrl: String
        let license, seedingDenialReason: String?; let totalSizeBytes, seederCount, trackerSeeders: UInt64
        let fileCount, locallyVerifiedWitnesses: Int
        let formats, pickleWarningFiles: [String]
        let hasTorrentBlob, seedingEligible: Bool
        var hasPythonCode: Bool? = nil
        var pythonWarningFiles: [String]? = nil
        var verifiedWitnessLabels: [String]? = nil
        var selection: OpenFaceSelection?
        var files: [File]?
        var downloadIssue: String?
        var validSignatureCount: Int?
        var isOfficialOrg: Bool? = nil; var typosquatOf: String? = nil
        var tags: [String]? = nil
        var category: String? = nil
        var createdAt: String? = nil
        var id: String { selection?.id ?? "\(repoType):\(repoId):\(revision):\(infohashV1):\(torrentUrl)" }
        var issue: String? {
            if let downloadIssue { return downloadIssue }
            if selection == nil || fileCount == 0 || files?.count != fileCount { return "Browse a mirror with complete file details." }
            return nil
        }
    }
    let mirrorUrl, note: String
    let total: UInt64
    let stats: Stats?
    let items: [Item]
    var nextOffset: UInt64? = nil; var hasMore: Bool? = nil
}

struct OpenFaceFilePreviewDTO: Decodable, Sendable {
    let repoId, revision, path, sha256, content: String
    let sizeBytes: Int
    let verified, fromCache, isPythonCode: Bool
    let warning: String?
}

struct OpenFaceEndangeredDTO: Decodable, Sendable {
    struct Row: Decodable, Identifiable, Sendable {
        let repoId, repoType, revision, infohashV1, infohashV2, magnetUri, health: String
        let license, typosquatOf, seedingDenialReason: String?
        let totalSizeBytes, seederCount: UInt64; let isOfficialOrg, seedingEligible: Bool
        var id: String { "\(repoId):\(infohashV2)" }
    }
    let mirrorUrl: String
    let viaTor: Bool
    let total: Int
    let items: [Row]
}

struct PirateFaceHomeDTO: Decodable, Sendable {
    struct Spotlight: Decodable, Identifiable, Sendable {
        let repoId, infohash: String; let license: String?
        let seeders, targetSeeders, sizeBytes: UInt64; let progressPct: UInt8
        let seedingEligible, openfaceWitnessVerified: Bool
        var isOfficialOrg: Bool? = nil; var typosquatOf: String? = nil
        var id: String { "\(repoId):\(infohash)" }
    }
    struct NeedsSeeder: Decodable, Identifiable, Sendable {
        let repoId: String
        let requestCount: UInt64
        var id: String { repoId }
    }
    let spotlights: [Spotlight]
    let needsSeeders: [NeedsSeeder]
    let note: String
}

struct PirateFaceLookupDTO: Decodable, Sendable {
    struct FileRef: Decodable, Identifiable, Sendable { let path, sha256: String; var id: String { "\(path):\(sha256)" } }
    struct QuantSummary: Decodable, Identifiable, Sendable { let quantId, label: String; var id: String { quantId } }
    let repoId, revision, infohash, note: String; let license, activeQuant: String?
    let seeders, leechers: UInt64; let hfBacked, hasPythonCode, seedingEligible, openfaceWitnessVerified: Bool
    let files: [FileRef]
    let quants: [QuantSummary]
    let pickleWarningFiles, pythonWarningFiles: [String]
    var manifestFingerprint: String? = nil
    var isOfficialOrg: Bool? = nil
    var typosquatOf: String? = nil
}

struct NostrFaceCatalogDTO: Decodable, Sendable {
    struct FileEntry: Decodable, Sendable {
        let path: String
        let sha256: String
        let sizeBytes: UInt64
    }
    struct Event: Decodable, Identifiable, Sendable {
        let eventId, pubkey, repoId, repoType, revision, upstreamUrl, infohashV1, infohashV2, magnetUri: String
        let createdAt: Int64
        let totalSizeBytes: UInt64
        let license, typosquatOf: String?
        let trustedOfficialIndexer, seedingEligible, hasPythonCode: Bool
        let formats, pythonWarningFiles, pickleWarningFiles, trackers, webseeds: [String]
        let files: [FileEntry]
        var id: String { "\(eventId):\(repoId)" }
    }
    struct Entry: Decodable, Identifiable, Sendable {
        let event: Event
        let seeders, leechers: UInt64
        let openfaceWitnessVerified: Bool
        var id: String { event.id }
    }
    let apiBase, note: String
    let viaTor: Bool
    let generatedAt: Int64
    let entries: [Entry]
    let skippedUnverified: Int
    let fromCache, notModified: Bool?
}

struct LocalTorrentInspectDTO: Decodable, Sendable {
    struct Tor: Decodable, Sendable {
        let name, infohashV1, rawInfoSha256, totalBytesDecimal, trustBadge: String
        let infohashV2: String?
        let isHybridV2: Bool?
        let paddingFileCount: Int?
        let fileCount: Int
        let pickleWarningFiles: [String]?; let installPermitted: Bool
    }
    struct Mag: Decodable, Sendable {
        let infohashV1, trustBadge, note: String
        let infohashV2, displayName: String?
        let isHybridV2: Bool?
    }
    let kind: String
    let torrent: Tor?
    let magnet: Mag?
}

struct Sha256FindResponseDTO: Decodable, Sendable {
    struct OpenFaceHit: Decodable, Identifiable, Sendable {
        let repoId, revision, filePath, sha256: String; let sizeBytes: UInt64
        let license: String?; let locallyVerifiedWitnesses: Int
        var id: String { "\(repoId):\(revision):\(filePath):\(sha256)" }
    }
    struct PirateFaceHit: Decodable, Identifiable, Sendable {
        let sha256, repoId, path: String; let revision, infohash: String?
        var id: String { "\(repoId):\(revision ?? ""):\(path):\(sha256)" }
    }
    let openfaceHits: [OpenFaceHit]; let piratefaceHits: [PirateFaceHit]
    var piratefaceStatus: String? = nil; var piratefaceError: String? = nil
}

struct ServerlessVerifyDTO: Decodable, Sendable {
    struct Pointer: Decodable, Sendable {
        let pubkeyHex, saltHex, infohashV1, infohashV2, revision, magnetUri: String
        let trustedOfficialWitness, hasPickleFiles, hasPythonCode: Bool
        let seq: Int64
        let sizeBytes: UInt64
    }
    let kind: String
    let repoId: String?
    let eventId: String?
    let pointer: Pointer?
    let nostrFace: NostrFaceCatalogDTO.Event?
    enum CodingKeys: String, CodingKey {
        case kind, repoId, eventId, witnessPointer
        case pubkeyHex, saltHex, infohashV1, infohashV2, revision, magnetUri
        case trustedOfficialWitness, hasPickleFiles, hasPythonCode, seq, sizeBytes
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.decode(String.self, forKey: .kind)
        repoId = try c.decodeIfPresent(String.self, forKey: .repoId)
        eventId = try c.decodeIfPresent(String.self, forKey: .eventId)
        if kind == "nostrFace" {
            pointer = nil
            nostrFace = try NostrFaceCatalogDTO.Event(from: decoder)
        } else if let wp = try c.decodeIfPresent(Pointer.self, forKey: .witnessPointer) {
            pointer = wp
            nostrFace = nil
        } else {
            pointer = Pointer(
                pubkeyHex: try c.decode(String.self, forKey: .pubkeyHex),
                saltHex: try c.decode(String.self, forKey: .saltHex),
                infohashV1: try c.decode(String.self, forKey: .infohashV1),
                infohashV2: try c.decode(String.self, forKey: .infohashV2),
                revision: try c.decode(String.self, forKey: .revision),
                magnetUri: try c.decode(String.self, forKey: .magnetUri),
                trustedOfficialWitness: try c.decode(Bool.self, forKey: .trustedOfficialWitness),
                hasPickleFiles: try c.decode(Bool.self, forKey: .hasPickleFiles),
                hasPythonCode: try c.decode(Bool.self, forKey: .hasPythonCode),
                seq: try c.decode(Int64.self, forKey: .seq),
                sizeBytes: try c.decode(UInt64.self, forKey: .sizeBytes)
            )
            nostrFace = nil
        }
    }
}

private struct HfCacheExportDTO: Decodable, Sendable { let snapshotPath, repoId: String; let filesWritten, cowClones: Int }
private struct OllamaExportDTO: Decodable, Sendable { let modelName, modelfilePath, commandHint: String; let ollamaInstalled, importedIntoOllama: Bool }
private struct AdoptChatDTO: Decodable, Sendable { let installId, format, runtimePath: String; let activated: Bool }
private struct DiscoveredModelRootDTO: Decodable, Identifiable, Sendable { let label, path: String; var id: String { path } }
private struct CrossSeedMatchedFileDTO: Codable, Identifiable, Sendable {
    let manifestPath, localPath, sha256: String
    let sizeBytes: UInt64
    var id: String { "\(manifestPath):\(sha256)" }
}
private struct CrossSeedRepoMatchDTO: Decodable, Identifiable, Sendable {
    let repoId, revision, infohashV2: String; let license, typosquatOf, seedingDenialReason: String?
    let isOfficialOrg, seedingEligible, fullMatch, alreadyInstalled: Bool
    let matchedFiles: [CrossSeedMatchedFileDTO]
    let matchedBytes: UInt64
    let totalFiles: Int
    var id: String { "\(infohashV2):\(revision)" }
}
private struct CrossSeedScanResultDTO: Decodable, Sendable {
    struct Stats: Decodable, Sendable { let filesVisited, filesHashed, cacheHits, fullRepos: Int }
    let matches: [CrossSeedRepoMatchDTO]; let stats: Stats
}
private struct CrossSeedIngestDTO: Decodable, Sendable { let repoId: String; let filesIngested, cowClones: Int }
private struct DedupeReportDTO: Decodable, Sendable {
    struct Group: Decodable, Identifiable, Sendable {
        let sha256, canonicalPath: String
        let fileSizeBytes, reclaimableBytes: UInt64
        let duplicatePaths: [String]
        var id: String { sha256 }
    }
    let dryRun: Bool; let filesScanned, prehashCandidates, filesHashed, duplicateFiles, filesDeduped, cowUnsupportedSkipped: Int
    let reclaimableBytes, reclaimedBytes: UInt64
    let duplicateGroups: [Group]
    let note: String
}

// MARK: - OpenFace Model Hub (Full-Bleed Native macOS View)

struct ModelSwarmHubView: View {
    enum HubTab: String, CaseIterable, Identifiable {
        case discover = "Discover", spotlight = "Spotlight & Rescue", library = "Library & Seeding", inspect = "Inspect & Pack"
        var id: Self { self }
        var symbol: String {
            switch self {
            case .discover: "sparkle.magnifyingglass"
            case .spotlight: "flame"
            case .library: "internaldrive"
            case .inspect: "checkmark.shield"
            }
        }
    }
    enum TransportChoice: String, CaseIterable, Identifiable {
        case httpsOnly = "Fast HTTPS (8×)", autoHybrid = "Hybrid P2P + HTTPS", p2pConfined = "Confined P2P"
        var id: Self { self }
        var wireValue: String {
            switch self {
                case .httpsOnly: "httpsOnly"
                case .autoHybrid: "autoHybrid"
                case .p2pConfined: "p2pConfined"
            }
        }
        var needsP2P: Bool { self != .httpsOnly }
    }

    enum PendingP2PDownload: Identifiable {
        case openFace(selection: OpenFaceSelection, includePatterns: [String], transport: TransportChoice)
        case pirateFace(lookup: PirateFaceLookupDTO, transport: TransportChoice)
        case nostrFace(event: NostrFaceCatalogDTO.Event, rawEventJson: String?, transport: TransportChoice)
        var id: String {
            switch self {
            case .openFace(let s, _, let t): "of:\(s.id):\(t.wireValue)"
            case .pirateFace(let l, let t): "pf:\(l.repoId):\(l.infohash):\(t.wireValue)"
            case .nostrFace(let e, _, let t): "nf:\(e.eventId):\(t.wireValue)"
            }
        }
        var repoId: String {
            switch self {
            case .openFace(let s, _, _): s.repoId
            case .pirateFace(let l, _): l.repoId
            case .nostrFace(let e, _, _): e.repoId
            }
        }
        var transport: TransportChoice {
            switch self {
            case .openFace(_, _, let t): t
            case .pirateFace(_, let t): t
            case .nostrFace(_, _, let t): t
            }
        }
    }

    static let openFaceOnionURL = "http://khhesi4kbuidv7rxsrvxhzfltwpfycnfhqu6ss2tlml347o7xlu5krid.onion"
    private static let categories: [(id: String, label: String)] = [
        ("all", "All"), ("chat", "Chat"), ("coding", "Coding"), ("vision", "Vision"),
        ("audio", "Audio"), ("embeddings", "Embeddings"), ("image", "Image"), ("dataset", "Datasets"),
    ]
    private static let sortModes: [(id: String, label: String)] = [
        ("recommended", "Recommended"), ("most_seeded", "Most Seeded"),
        ("endangered", "Endangered"), ("smallest", "Smallest"), ("newest", "Newest"),
    ]
    private static let livePhases: Set<String> = ["checking", "starting", "downloading", "verifying", "seeding", "stopping"]
    private static let stoppablePhases: Set<String> = ["checking", "starting", "downloading", "seeding"]
    private static let breakUIModeKey = "sh.regents.cloak.dev.modelShare.breakUIMode"

    @Bindable var settings: AppSettings
    let chatDownloads: [ModelDownload]
    var onOpenChat: (() -> Void)? = nil
    var onOpenBenchmarks: (() -> Void)? = nil

    @State var selectedTab: HubTab = .discover
    @State var status: ModelShareStatusDTO?
    @State private var statusSeq = 0
    @State private var mirrorURL = "https://openface.co"
    @State private var useTorControlPlane = false
    @State private var allowDht = false
    @State private var offlineSnapshotOnly = true
    @State private var snapshotSyncing = false
    @State var snapshotInfo: OpenFaceSnapshotSyncDTO?
    @State private var snapshotSeq = 0
    @State private var searchQuery = ""
    @State private var categoryFilter = "all"
    @State private var healthFilter = "all"
    @State private var sortBy = "recommended"
    @State private var fitsMachineOnly = false
    @State private var safeOnly = true
    @State private var officialOnly = false
    @State var browseResult: OpenFaceBrowseDTO?
    @State private var browseState = SwarmBrowseState<OpenFaceBrowseDTO.Item>()
    @State private var autoLoadedSnapshotOnce = false
    @State private var selectedQuantByItem: [String: String] = [:]
    @State private var transportByItem: [String: TransportChoice] = [:]
    @State var detailItem: OpenFaceBrowseDTO.Item?
    @State private var previewState = SwarmDetailPreviewState<OpenFaceFilePreviewDTO>()
    @State private var pendingP2P: PendingP2PDownload?
    @State private var pendingSeed: ModelShareStatusDTO.Install?
    @State private var transfersLimit = 12
    @State private var installsLimit = 12
    @State private var proposalsLimit = 12
    @State private var checking: [String: OpenFaceSelection] = [:]
    @State private var startingSeedIDs = Set<String>()
    @State private var adoptingIDs = Set<String>()
    @State private var exportingHfIDs = Set<String>()
    @State private var exportingOllamaIDs = Set<String>()
    @State private var stoppingIDs = Set<String>()
    @State private var stoppingAll = false
    @State private var dismissed = Set<String>()
    @State private var actionMessage: String?
    @State private var actionError: String?
    @State private var adoptedForChatBanner: String?
    @State var pirateFaceHome: PirateFaceHomeDTO?
    @State private var pirateFaceLoading = false
    @State private var pirateFaceSeq = 0
    @State private var pirateFaceError: String?
    @State var pirateFaceState = SwarmPirateFaceLookupState<PirateFaceLookupDTO>()
    @State private var startingPirateFaceRepos = Set<String>()
    @State private var nostrFaceCatalog: NostrFaceCatalogDTO?
    @State private var nostrFaceLoading = false
    @State private var nostrFaceError: String?
    @State private var nostrFaceSeq = 0
    @State private var startingNostrFaceRepos = Set<String>()
    @State private var endangeredFeed: OpenFaceEndangeredDTO?
    @State private var endangeredLoading = false
    @State private var endangeredError: String?
    @State private var endangeredSeq = 0
    @State private var seedingPolicy: SeedingPolicyDTO = .politeDefault
    @State private var savingPolicy = false
    @State private var policySeq = 0
    @State private var dedupeReport: DedupeReportDTO?
    @State private var dedupeLoading = false
    @State private var dedupeSeq = 0
    @State private var dedupeError: String?
    @State private var confirmApplyDedupe = false
    @State private var crossSeedRoots: [DiscoveredModelRootDTO] = []
    @State private var crossSeedSelectedPaths = Set<String>()
    @State private var crossSeedCustomDir = ""
    @State private var crossSeedScanning = false
    @State private var crossSeedScanSeq = 0
    @State private var crossSeedScanResult: CrossSeedScanResultDTO?
    @State private var crossSeedIngestingV2 = Set<String>()
    @State private var crossSeedError: String?
    @State private var inspectInput = ""
    @State var inspectResult: LocalTorrentInspectDTO?
    @State private var sha256FindResult: Sha256FindResponseDTO?
    @State private var nostrFaceShaHits: [NostrFaceCatalogDTO.Entry] = []
    @State private var serverlessResult: ServerlessVerifyDTO?
    @State private var lastServerlessRawJson = ""
    @State private var sha256OnlineLoading = false
    @State private var lastInspectedSha256 = ""
    @State private var inspectError: String?
    @State private var inspectSeq = 0
    @State private var packFolder = ""
    @State private var packRepoId = ""
    @State private var packRevision = ""
    @State private var packLicense = "Apache-2.0"
    @State private var packing = false
    @State private var packMessage: String?
    @State private var packError: String?
    @State private var confirmExternalURL: URL?
    @State private var freeDiskBytes: UInt64? = MacHardwareProfile.availableDiskBytes(at: Launch.layout.support)

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private let pinnedBreakUIMode: Bool
    @State var breakUIMode: BreakUIFixtureMode
    init(
        settings: AppSettings,
        chatDownloads: [ModelDownload] = [],
        onOpenChat: (() -> Void)? = nil,
        onOpenBenchmarks: (() -> Void)? = nil,
        initialTab: HubTab = .discover,
        initialBreakUIMode: BreakUIFixtureMode? = nil
    ) {
        self._settings = Bindable(wrappedValue: settings)
        self.chatDownloads = chatDownloads
        self.onOpenChat = onOpenChat
        self.onOpenBenchmarks = onOpenBenchmarks
        self._selectedTab = State(initialValue: initialTab)
        self.pinnedBreakUIMode = initialBreakUIMode != nil
        let saved = UserDefaults.standard.string(forKey: Self.breakUIModeKey).flatMap(BreakUIFixtureMode.init(rawValue:)) ?? .live
        self._breakUIMode = State(initialValue: initialBreakUIMode ?? saved)
    }
    #else
    init(
        settings: AppSettings,
        chatDownloads: [ModelDownload] = [],
        onOpenChat: (() -> Void)? = nil,
        onOpenBenchmarks: (() -> Void)? = nil,
        initialTab: HubTab = .discover
    ) {
        self._settings = Bindable(wrappedValue: settings)
        self.chatDownloads = chatDownloads
        self.onOpenChat = onOpenChat
        self.onOpenBenchmarks = onOpenBenchmarks
        self._selectedTab = State(initialValue: initialTab)
    }
    #endif

    private var hostRamBytes: UInt64 { max(UInt64(8) << 30, MacHardwareProfile.current.memoryBytes) }
    private var maxFitBytes: UInt64 { (hostRamBytes / 100) * 65 }
    private var torSocketAvailable: Bool { Launch.supervisor.torSocket != nil }
    private var mirrorIsOnion: Bool { mirrorURL.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().contains(".onion") }
    private var posture: SwarmPostureDecision {
        SwarmClientLogic.evaluatePosture(
            profileRaw: settings.securityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            useTorControlPlane: useTorControlPlane,
            mirrorIsOnion: mirrorIsOnion,
            torSocketAvailable: torSocketAvailable,
            offlineSnapshotOnly: offlineSnapshotOnly,
            sandboxEnforced: activeStatus?.posture.sandboxEnforced == true,
            workerBinaryAvailable: activeStatus?.workerBinaryAvailable == true
        )
    }
    private var effectiveTorProxy: String? { posture.effectiveControlPlaneTor ? Launch.supervisor.torSocket : nil }
    private var volumeSupportsHardLinks: Bool { activeStatus?.fsProbe?.supportsHardLinks ?? true }

    #if !(DEBUG || CLOAK_SHIELDED_WALLET_DEV)
    var activeStatus: ModelShareStatusDTO? { status }
    var activeBrowse: OpenFaceBrowseDTO? { browseResult }
    var activeInspect: LocalTorrentInspectDTO? { inspectResult }
    var activeSnapshotInfo: OpenFaceSnapshotSyncDTO? { snapshotInfo ?? status?.snapshotInfo }
    var activePirateFaceHome: PirateFaceHomeDTO? { pirateFaceHome }
    var activePirateFaceLookup: PirateFaceLookupDTO? { pirateFaceState.lookup }
    var isLiveFixtureMode: Bool { true }
    #endif

    private var activeBrowseItems: [OpenFaceBrowseDTO.Item] {
        isLiveFixtureMode ? browseState.items : (activeBrowse?.items ?? [])
    }
    private var activeTransfers: [ModelShareStatusDTO.Transfer] {
        (activeStatus?.liveTransfers ?? []).filter { !dismissed.contains($0.id) }
    }
    private var ongoingTransfers: [ModelShareStatusDTO.Transfer] {
        activeTransfers.filter { Self.livePhases.contains($0.phase) }
    }
    private var sortedInstalls: [ModelShareStatusDTO.Install] {
        (activeStatus?.coordinator.installs?.values.sorted { $0.installId < $1.installId }) ?? []
    }
    private var pendingProposals: [SwarmProposalDTO] {
        activeStatus?.pendingProposals ?? []
    }
    private var currentQueryKey: SwarmBrowseQueryKey {
        SwarmBrowseQueryKey(
            mirrorURL: mirrorURL.trimmingCharacters(in: .whitespacesAndNewlines),
            useTorControlPlane: useTorControlPlane,
            offlineSnapshotOnly: offlineSnapshotOnly,
            searchQuery: searchQuery.trimmingCharacters(in: .whitespacesAndNewlines),
            healthFilter: healthFilter,
            safeOnly: safeOnly,
            officialOnly: officialOnly,
            categoryFilter: categoryFilter,
            sortBy: sortBy,
            fitsMachineOnly: fitsMachineOnly
        )
    }

    var body: some View {
        VStack(spacing: 0) {
            hubHeader
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let err = actionError { banner(err, tone: .attention) }
                    if let msg = actionMessage { banner(msg, tone: .ready) }
                    if let adopted = adoptedForChatBanner {
                        HStack(spacing: 8) {
                            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                            Text(verbatim: adopted).font(.caption).fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 6)
                            if let onOpenChat { Button("Open Local Chat") { onOpenChat() }.controlSize(.small).buttonStyle(.borderedProminent) }
                            Button { adoptedForChatBanner = nil } label: { Image(systemName: "xmark") }.buttonStyle(.plain).accessibilityLabel("Dismiss banner")
                        }.padding(10).background(Color.green.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
                    }
                    switch selectedTab {
                    case .discover: discoverTab
                    case .spotlight: spotlightTab
                    case .library: libraryTab
                    case .inspect: inspectTab
                    }
                }
                .padding(16)
                .frame(maxWidth: 1080, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .top)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .textSelection(.enabled)
        .onAppear {
            guard isLiveFixtureMode else { return }
            loadStatus()
            syncSnapshot(forceRefresh: false, offlineOnly: true)
            loadCachedNostrFace()
        }
        .onChange(of: currentQueryKey) { _, next in
            guard isLiveFixtureMode else { return }
            let prev = browseState.activeQueryKey
            if browseState.invalidateIfQueryChanged(current: next) {
                browseResult = nil
                pendingP2P = nil
                // In Local Snapshot mode (zero network, <2 ms SQLite FTS5), re-query immediately
                // when non-text filters or sort change so toggles never flash a blank screen.
                if next.offlineSnapshotOnly && activeSnapshotInfo != nil && posture.canBrowseCatalog
                    && prev?.searchQuery == next.searchQuery {
                    runBrowse(append: false)
                }
            }
        }
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        .onChange(of: breakUIMode) { _, next in
            if !pinnedBreakUIMode {
                UserDefaults.standard.set(next.rawValue, forKey: Self.breakUIModeKey)
            }
        }
        #endif
        .onChange(of: inspectInput) { _, _ in
            inspectSeq += 1
            inspectResult = nil
            sha256FindResult = nil
            nostrFaceShaHits = []
            serverlessResult = nil
            lastServerlessRawJson = ""
            inspectError = nil
            lastInspectedSha256 = ""; sha256OnlineLoading = false
        }
        .onChange(of: settings.securityProfile) { _, _ in
            if !posture.p2pAllowed {
                pendingP2P = nil
                pendingSeed = nil
                allowDht = false
            }
            if isLiveFixtureMode { loadStatus() }
        }
        .onChange(of: settings.offlineSessionEnforced) { _, _ in
            if !posture.p2pAllowed {
                pendingP2P = nil
                pendingSeed = nil
                allowDht = false
            }
            if isLiveFixtureMode { loadStatus() }
        }
        .task(id: "\(isLiveFixtureMode):\(ongoingTransfers.count):\(checking.count)") {
            guard isLiveFixtureMode, !ongoingTransfers.isEmpty || !checking.isEmpty else { return }
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1.5))
                if !Task.isCancelled { loadStatus() }
            }
        }
        .sheet(item: $detailItem, onDismiss: { previewState.reset() }) { item in
            modelDetailSheet(item)
        }
        .confirmationDialog("Join BitTorrent Swarm?", isPresented: Binding(get: { pendingP2P != nil }, set: { if !$0 { pendingP2P = nil } }), presenting: pendingP2P) { req in
            Button("Download via \(req.transport.rawValue)") {
                switch req {
                case .openFace(let choice, let pats, let transport):
                    startOpenFaceDownload(choice, includePatterns: pats, transport: transport)
                case .pirateFace(let lookup, let transport):
                    startPirateFaceDownload(lookup: lookup, transport: transport)
                case .nostrFace(let ev, let rawJson, let transport):
                    startNostrFaceDownload(event: ev, rawEventJson: rawJson, transport: transport)
                }
                pendingP2P = nil
            }
            Button("Cancel", role: .cancel) { pendingP2P = nil }
        } message: { req in
            Text("Joining the BitTorrent swarm for \(req.repoId) exposes your IP address to public peers and trackers. Cloak runs the worker inside macOS Seatbelt confinement with uploads disabled until every file passes SHA-256 verification. Seeding stays OFF unless you separately start it.")
        }
        .confirmationDialog("Start Read-Only Seeding?", isPresented: Binding(get: { pendingSeed != nil }, set: { if !$0 { pendingSeed = nil } }), presenting: pendingSeed) { inst in
            Button("Start Seeding (\(SwarmClientLogic.formatSpeedBps(seedingPolicy.uploadCapBps)))") {
                startSeeding(inst)
                pendingSeed = nil
            }
            Button("Cancel", role: .cancel) { pendingSeed = nil }
        } message: { inst in
            Text("Cloak will share \(inst.repoId ?? inst.installId) read-only inside macOS Seatbelt confinement. Public peers can see your IP address. Cap: \(SwarmClientLogic.formatSpeedBps(seedingPolicy.uploadCapBps)), budget \(ByteCountFormatter.string(fromByteCount: Int64(seedingPolicy.byteBudget), countStyle: .file)), \(seedingPolicy.ttlHours) h limit.")
        }
        .confirmationDialog("Apply APFS Copy-on-Write Deduplication?", isPresented: $confirmApplyDedupe) {
            Button("Reclaim \(ByteCountFormatter.string(fromByteCount: Int64(dedupeReport?.reclaimableBytes ?? 0), countStyle: .file)) via APFS Clones") {
                runDedupeScan(applyCow: true)
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Cloak replaces duplicate weight copies across your selected AI caches with APFS Copy-on-Write clones (independent inodes, zero hard-links across writable apps, and Cloak's verified payload store is never modified).")
        }
        .confirmationDialog("Open External Link?", isPresented: Binding(get: { confirmExternalURL != nil }, set: { if !$0 { confirmExternalURL = nil } }), presenting: confirmExternalURL) { url in
            Button("Open in Browser") { NSWorkspace.shared.open(url); confirmExternalURL = nil }
            Button("Cancel", role: .cancel) { confirmExternalURL = nil }
        } message: { url in
            Text("Open \(url.absoluteString) in your default browser?")
        }
    }

    // MARK: - Header

    private var hubHeader: some View {
        VStack(alignment: .leading, spacing: 10) {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            devFixtureBar
            #endif
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .center, spacing: 10) {
                    headerTitleBlock
                    Spacer(minLength: 8)
                    headerStatsStrip
                    if ongoingTransfers.contains(where: { Self.stoppablePhases.contains($0.phase) }) {
                        Button(stoppingAll ? "Stopping…" : "Stop All") { stopTransfer(id: nil) }
                            .controlSize(.small).tint(.red).disabled(stoppingAll)
                    }
                }
                VStack(alignment: .leading, spacing: 6) {
                    headerTitleBlock
                    headerStatsStrip
                }
            }
            // Source & Privacy bar
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    sourceControls
                    Spacer(minLength: 4)
                    syncControls
                }
                VStack(alignment: .leading, spacing: 6) { sourceControls; syncControls }
            }
            // 4-Tab Hub Switcher (wraps cleanly on narrow widths / 200% text)
            TMFlowLayout(spacing: 6, lineSpacing: 6) {
                ForEach(HubTab.allCases) { tab in
                    let active = selectedTab == tab
                    let badge = tabBadge(for: tab)
                    Button { selectedTab = tab } label: {
                        HStack(spacing: 5) {
                            Image(systemName: tab.symbol).font(.caption)
                            Text(tab.rawValue).font(.caption.weight(active ? .semibold : .medium)).fixedSize()
                            if badge > 0 {
                                Text(badge.formatted()).font(.caption2.weight(.bold).monospacedDigit())
                                    .padding(.horizontal, 5).padding(.vertical, 1)
                                    .background(active ? Color.accentColor : Color.primary.opacity(0.12), in: Capsule())
                                    .foregroundStyle(active ? .white : .primary)
                            }
                        }
                        .padding(.horizontal, 10).padding(.vertical, 5)
                        .background(active ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.04), in: Capsule())
                        .overlay(Capsule().strokeBorder(active ? Color.accentColor.opacity(0.4) : .clear, lineWidth: 0.75))
                        .foregroundStyle(active ? Color.accentColor : .primary)
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(active ? .isSelected : [])
                }
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 12)
        .background(Color.primary.opacity(0.02))
    }

    private func tabBadge(for tab: HubTab) -> Int {
        switch tab {
        case .library: ongoingTransfers.count + pendingProposals.count
        case .spotlight:
            (activePirateFaceHome?.spotlights.count ?? 0)
                + (nostrFaceCatalog?.entries.count ?? 0)
                + (endangeredFeed?.total ?? 0)
        default: 0
        }
    }

    private var headerTitleBlock: some View {
        VStack(alignment: .leading, spacing: 2) {
            TMFlowLayout(spacing: 8, lineSpacing: 4) {
                Text("OpenFace Model Hub").font(.title3.weight(.semibold))
                let hubStatusLabel = posture.p2pAllowed
                    ? "Swarm Ready"
                    : (offlineSnapshotOnly
                        ? "Offline Catalog"
                        : (settings.offlineSessionEnforced ? "Offline Session" : settings.effectiveSecurityProfile.title))
                StatusPill(hubStatusLabel, posture.p2pAllowed ? .ready : .working)
                if posture.effectiveControlPlaneTor {
                    StatusPill(posture.torControlPlaneAllowed ? "Tor .onion" : "Tor Off", posture.torControlPlaneAllowed ? .ready : .attention)
                }
            }
            Text("Decentralized, Ed25519-witness-verified open-weight catalog with 8× parallel verified downloads, APFS zero-copy interop, and 1-click local run.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var headerStatsStrip: some View {
        let catalogCount = activeSnapshotInfo.map { $0.verifiedEntries.formatted() }
            ?? activeBrowse?.stats.map { $0.verified_repos.formatted() }
            ?? "—"
        return TMFlowLayout(spacing: 8, lineSpacing: 6) {
            statChip("Catalog", catalogCount)
            statChip("Bundles", sortedInstalls.count.formatted())
            statChip("Mac RAM", "\(MacHardwareProfile.current.memoryGiB) GB")
            if let free = freeDiskBytes {
                statChip("Free Disk", ByteCountFormatter.string(fromByteCount: Int64(free), countStyle: .file))
            }
        }
    }

    private func statChip(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(label).font(.caption2).foregroundStyle(.secondary)
            Text(value).font(.caption.weight(.semibold).monospacedDigit())
        }
        .fixedSize()
        .padding(.horizontal, 8).padding(.vertical, 4)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
    }

    private var sourceControls: some View {
        TMFlowLayout(spacing: 6, lineSpacing: 6) {
            sourcePill("Local Snapshot", active: offlineSnapshotOnly) {
                offlineSnapshotOnly = true
                if isLiveFixtureMode { runBrowse(append: false) }
            }
            sourcePill("openface.co", active: !offlineSnapshotOnly && !mirrorIsOnion) {
                offlineSnapshotOnly = false
                mirrorURL = "https://openface.co"
                if settings.securityProfile != .anonCloud { useTorControlPlane = false }
            }
            sourcePill("Tor .onion", active: !offlineSnapshotOnly && mirrorIsOnion) {
                offlineSnapshotOnly = false
                mirrorURL = Self.openFaceOnionURL
                useTorControlPlane = true
            }
            Toggle("Via Tor", isOn: $useTorControlPlane)
                .toggleStyle(.checkbox)
                .controlSize(.small)
                .disabled(offlineSnapshotOnly)
            Toggle("Allow DHT", isOn: $allowDht)
                .toggleStyle(.checkbox)
                .controlSize(.small)
                .disabled(!posture.p2pAllowed)
                .help("Opt in to BitTorrent Mainline DHT peer discovery for P2P downloads and seeding. Off by default.")
        }
    }

    private func sourcePill(_ label: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(label, action: action)
            .font(.caption2.weight(active ? .semibold : .regular))
            .padding(.horizontal, 8).padding(.vertical, 3)
            .background(active ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05), in: Capsule())
            .foregroundStyle(active ? Color.accentColor : .secondary)
            .buttonStyle(.plain)
    }

    private var syncControls: some View {
        TMFlowLayout(spacing: 8, lineSpacing: 4) {
            if let snap = activeSnapshotInfo {
                Text("Snapshot: \(snap.verifiedEntries.formatted()) verified\(snap.viaTor ? " · Tor" : "")")
                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
            }
            Button(snapshotSyncing ? "Syncing…" : "Sync Local Catalog") {
                syncSnapshot(forceRefresh: true, offlineOnly: false)
            }
            .controlSize(.small)
            .disabled(snapshotSyncing || !posture.canQueryControlPlane)
            .help("Downloads OpenFace's gzipped catalog snapshot, verifies every Ed25519 witness signature locally, and indexes it in SQLite FTS5 for instant offline search with zero query leaks.")
        }
    }

    // MARK: - Tab 1: Discover

    private var discoverTab: some View {
        VStack(alignment: .leading, spacing: 12) {
            // Search & Filter Controls (adaptive stacking at narrow widths / 200% text)
            VStack(alignment: .leading, spacing: 8) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        discoverSearchField
                        discoverSortAndSubmit
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        discoverSearchField
                        discoverSortAndSubmit
                    }
                }

                // Task Category Chips
                TMFlowLayout(spacing: 6, lineSpacing: 6) {
                    ForEach(Self.categories, id: \.id) { cat in
                        let on = categoryFilter == cat.id
                        Button(cat.label) {
                            categoryFilter = cat.id
                            if isLiveFixtureMode && (activeSnapshotInfo != nil || !offlineSnapshotOnly) && posture.canBrowseCatalog {
                                runBrowse(append: false)
                            }
                        }
                        .font(.caption.weight(on ? .semibold : .regular))
                        .padding(.horizontal, 9).padding(.vertical, 3.5)
                        .background(on ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05), in: Capsule())
                        .foregroundStyle(on ? Color.accentColor : .secondary)
                        .buttonStyle(.plain)
                    }
                }

                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) {
                        discoverFilterToggles
                        discoverHealthPicker
                        Spacer(minLength: 0)
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        discoverFilterToggles
                        discoverHealthPicker
                    }
                }
            }
            .padding(12)
            .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10))

            if let blocked = posture.catalogBlockedReason {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 6, trailingWrap: .flow) {
                    Text(blocked).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    if posture.canOfferLocalSnapshotSwitch {
                        Button("Use Local Snapshot") { offlineSnapshotOnly = true; runBrowse(append: false) }.controlSize(.small)
                    }
                    if posture.canOfferClearnetOpenFaceSwitch {
                        Button("Use openface.co") {
                            offlineSnapshotOnly = false
                            mirrorURL = "https://openface.co"
                            useTorControlPlane = false
                        }.controlSize(.small)
                    }
                }.padding(10).background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
            }

            if let err = browseState.lastError {
                banner(err, tone: .attention)
            }

            if activeBrowse == nil && !browseState.isLoadingInitial {
                VStack(alignment: .leading, spacing: 8) {
                    Text(activeSnapshotInfo == nil ? "Get instant, private OpenFace browsing" : "Ready to browse the verified catalog")
                        .font(.headline)
                    Text(activeSnapshotInfo == nil
                         ? "Sync OpenFace's gzipped catalog snapshot once to search thousands of Ed25519-verified models locally in under 2 milliseconds with zero search queries sent over the network."
                         : "Your verified SQLite catalog is ready. Click Search Local or pick a category above.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    TMFlowLayout(spacing: 8, lineSpacing: 6) {
                        Button(snapshotSyncing ? "Syncing…" : "Sync Local Verified Catalog") { syncSnapshot(forceRefresh: true, offlineOnly: false) }
                            .buttonStyle(.borderedProminent).disabled(snapshotSyncing || !posture.canQueryControlPlane)
                        Button("Browse openface.co Live") {
                            offlineSnapshotOnly = false
                            mirrorURL = "https://openface.co"
                            if settings.securityProfile != .anonCloud { useTorControlPlane = false }
                            runBrowse(append: false)
                        }.disabled(!posture.canQueryControlPlane)
                    }
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10))
            } else if activeBrowseItems.isEmpty && !browseState.isLoadingInitial {
                VStack(alignment: .leading, spacing: 6) {
                    Text("No models matched your current filters.").font(.callout.weight(.medium))
                    Text("Try clearing search text, switching category to All, or relaxing Official orgs / Fits my Mac.")
                        .font(.caption).foregroundStyle(.secondary)
                }.padding(14).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10))
            } else if !activeBrowseItems.isEmpty {
                let visible = Array(activeBrowseItems.prefix(isLiveFixtureMode ? browseState.visibleCount : min(20, activeBrowseItems.count)))
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 260, maximum: 540), spacing: 12)], alignment: .leading, spacing: 12) {
                    ForEach(visible) { item in
                        modelCard(item)
                    }
                }
                HStack(spacing: 8) {
                    Text(isLiveFixtureMode ? browseState.paginationSummaryText : "Showing \(visible.count.formatted()) of \(activeBrowseItems.count.formatted()) \(pluralWord(activeBrowseItems.count, "item", "items"))")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    Spacer(minLength: 4)
                    if isLiveFixtureMode && browseState.canRevealMoreLoadedRows {
                        Button("Show More") { browseState.visibleLimit += SwarmBrowseState<OpenFaceBrowseDTO.Item>.visibleStep }.controlSize(.small)
                    }
                    if isLiveFixtureMode && browseState.canLoadMoreFromBackend {
                        Button(browseState.isLoadingMore ? "Loading…" : "Load Next Page") { runBrowse(append: true) }
                            .controlSize(.small).disabled(browseState.isLoadingMore)
                    }
                }
            }
        }
    }

    private var discoverSearchField: some View {
        TextField(offlineSnapshotOnly ? "Search verified local catalog instantly (zero network egress)…" : "Search OpenFace mirror (Qwen, DeepSeek, Whisper, BGE)…", text: $searchQuery)
            .textFieldStyle(.roundedBorder)
            .onSubmit { if posture.canBrowseCatalog { runBrowse(append: false) } }
    }

    private var discoverSortAndSubmit: some View {
        TMFlowLayout(spacing: 8, lineSpacing: 6) {
            Picker("Sort", selection: $sortBy) {
                ForEach(Self.sortModes, id: \.id) { Text($0.label).tag($0.id) }
            }.labelsHidden().frame(width: 132)
            Button(browseState.isLoadingInitial ? "Searching…" : (offlineSnapshotOnly ? "Search Local" : "Browse Live")) {
                runBrowse(append: false)
            }
            .buttonStyle(.borderedProminent).controlSize(.regular)
            .disabled(browseState.isLoadingInitial || !posture.canBrowseCatalog)
        }
    }

    private var discoverFilterToggles: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) {
                Toggle("Fits my Mac (≤ \(ByteCountFormatter.string(fromByteCount: Int64(maxFitBytes), countStyle: .file)))", isOn: $fitsMachineOnly).toggleStyle(.checkbox).controlSize(.small)
                Toggle("Hide pickle & Python", isOn: $safeOnly).toggleStyle(.checkbox).controlSize(.small)
                Toggle("Official orgs only", isOn: $officialOnly).toggleStyle(.checkbox).controlSize(.small)
            }
            VStack(alignment: .leading, spacing: 4) {
                Toggle("Fits my Mac (≤ \(ByteCountFormatter.string(fromByteCount: Int64(maxFitBytes), countStyle: .file)))", isOn: $fitsMachineOnly).toggleStyle(.checkbox).controlSize(.small)
                Toggle("Hide pickle & Python", isOn: $safeOnly).toggleStyle(.checkbox).controlSize(.small)
                Toggle("Official orgs only", isOn: $officialOnly).toggleStyle(.checkbox).controlSize(.small)
            }
        }
    }

    private var discoverHealthPicker: some View {
        Picker("Availability", selection: $healthFilter) {
            Text("All availability").tag("all")
            Text("Endangered (<3)").tag("endangered")
            Text("Vulnerable").tag("vulnerable")
        }.labelsHidden().controlSize(.small).frame(width: 128)
    }

    private func modelCard(_ item: OpenFaceBrowseDTO.Item) -> some View {
        let quants = SwarmClientLogic.groupGGUFQuantOptions((item.files ?? []).map { .init(path: $0.path, sizeBytes: $0.size) })
        let recID = SwarmClientLogic.recommendedQuantID(options: quants, hostRamBytes: hostRamBytes)
        let chosenQuant = selectedQuantByItem[item.id] ?? recID ?? ""
        let chosenOpt = quants.first(where: { $0.id == chosenQuant })
        let targetBytes = SwarmClientLogic.selectedDownloadBytes(itemTotalBytes: item.totalSizeBytes, selectedOptionID: chosenQuant, options: quants)
        let fit = SwarmClientLogic.hardwareFitVerdict(sizeBytes: targetBytes, hostRamBytes: hostRamBytes)
        let disk = SwarmClientLogic.checkDownloadDiskSpace(payloadBytes: targetBytes, availableBytes: freeDiskBytes, supportsHardLinks: volumeSupportsHardLinks)
        let active = isDownloadActive(infohashV1: item.infohashV1)
        let incomplete = chosenOpt?.isComplete == false

        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 6) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: item.repoId).font(.callout.weight(.semibold)).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                    TMFlowLayout(spacing: 5, lineSpacing: 4) {
                        if item.isOfficialOrg == true { StatusPill("Official", .ready) }
                        if let sq = item.typosquatOf?.trimmingCharacters(in: .whitespacesAndNewlines), !sq.isEmpty {
                            StatusPill("Looks like \(sq)", .attention)
                        }
                        if item.locallyVerifiedWitnesses > 0 {
                            StatusPill("Verified (\(item.locallyVerifiedWitnesses.formatted()))", .ready)
                        }
                        if let cat = item.category?.trimmingCharacters(in: .whitespacesAndNewlines), !cat.isEmpty {
                            Text(cat.capitalized).font(.caption2).foregroundStyle(.secondary)
                                .padding(.horizontal, 5).padding(.vertical, 1).background(Color.primary.opacity(0.06), in: Capsule())
                        }
                    }
                }
                .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                Spacer(minLength: 4)
                VStack(alignment: .trailing, spacing: 2) {
                    Text(ByteCountFormatter.string(fromByteCount: Int64(targetBytes), countStyle: .file))
                        .font(.caption.weight(.semibold).monospacedDigit())
                    Text(fit.label).font(.caption2)
                        .foregroundStyle(fitToneColor(fit))
                }.fixedSize()
            }

            if !item.summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(verbatim: item.summary).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            }

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    Label(SwarmClientLogic.seederClarityLabel(item.seederCount), systemImage: item.health == "endangered" ? "exclamationmark.triangle" : "person.2")
                        .font(.caption2.monospacedDigit()).foregroundStyle(item.health == "endangered" ? .orange : .secondary)
                    Text("·").foregroundStyle(.tertiary)
                    Text(cleanLicense(item.license)).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    if !item.pickleWarningFiles.isEmpty || item.hasPythonCode == true {
                        StatusPill(item.hasPythonCode == true ? "Python code" : "Pickle", .attention)
                    }
                }
                VStack(alignment: .leading, spacing: 3) {
                    Label(SwarmClientLogic.seederClarityLabel(item.seederCount), systemImage: item.health == "endangered" ? "exclamationmark.triangle" : "person.2")
                        .font(.caption2.monospacedDigit()).foregroundStyle(item.health == "endangered" ? .orange : .secondary)
                    HStack(spacing: 6) {
                        Text(cleanLicense(item.license)).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                        if !item.pickleWarningFiles.isEmpty || item.hasPythonCode == true {
                            StatusPill(item.hasPythonCode == true ? "Python code" : "Pickle", .attention)
                        }
                    }
                }
            }

            if quants.count >= 2 {
                Picker("Quant", selection: Binding(get: { chosenQuant }, set: { selectedQuantByItem[item.id] = $0 })) {
                    Text("All files (\(ByteCountFormatter.string(fromByteCount: Int64(item.totalSizeBytes), countStyle: .file)))").tag("")
                    ForEach(quants) { q in
                        Text("\(q.displayName) · \(ByteCountFormatter.string(fromByteCount: Int64(q.totalBytes), countStyle: .file))\(q.id == recID ? " ★" : "")").tag(q.id)
                    }
                }.labelsHidden().controlSize(.small)
            }

            if case .insufficient(let needed, let avail, _, _) = disk {
                Text("Need \(ByteCountFormatter.string(fromByteCount: Int64(needed), countStyle: .file)) free, have \(ByteCountFormatter.string(fromByteCount: Int64(avail), countStyle: .file)).")
                    .font(.caption2).foregroundStyle(.orange)
            }

            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 4) {
                Button("Model Card & Files") {
                    previewState.reset()
                    detailItem = item
                    if let readme = (item.files ?? []).first(where: { $0.path.lowercased() == "readme.md" }) {
                        loadVerifiedPreview(item: item, file: readme)
                    }
                }.controlSize(.small)
            } trailing: {
                if let sel = item.selection, item.issue == nil {
                    if active {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text("Downloading model…").font(.caption).foregroundStyle(.secondary)
                        }
                    } else {
                        Button("Download") {
                            let patterns = SwarmClientLogic.includePatterns(forSelectedOptionID: chosenQuant, in: quants)
                            startOpenFaceDownload(sel, includePatterns: patterns, transport: .httpsOnly)
                        }
                        .controlSize(.small).buttonStyle(.borderedProminent)
                        .disabled(!posture.httpsAllowed || incomplete || disk.isInsufficient)
                    }
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
    }

    // MARK: - Model Detail Sheet (Verified README / .py Previewer + Quant Matrix)

    private func modelDetailSheet(_ item: OpenFaceBrowseDTO.Item) -> some View {
        let quants = SwarmClientLogic.groupGGUFQuantOptions((item.files ?? []).map { .init(path: $0.path, sizeBytes: $0.size) })
        let recID = SwarmClientLogic.recommendedQuantID(options: quants, hostRamBytes: hostRamBytes)
        let chosenQuant = selectedQuantByItem[item.id] ?? recID ?? ""
        let chosenTransport = transportByItem[item.id] ?? .httpsOnly
        let targetBytes = SwarmClientLogic.selectedDownloadBytes(itemTotalBytes: item.totalSizeBytes, selectedOptionID: chosenQuant, options: quants)
        let disk = SwarmClientLogic.checkDownloadDiskSpace(payloadBytes: targetBytes, availableBytes: freeDiskBytes, supportsHardLinks: volumeSupportsHardLinks)
        let previewableFiles = (item.files ?? []).filter { SwarmClientLogic.isPreviewablePath($0.path) }
        let active = isDownloadActive(infohashV1: item.infohashV1)

        return VStack(spacing: 0) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: item.repoId).font(.title3.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                    Text("rev \(item.revision.prefix(12)) · \(cleanLicense(item.license)) · \(item.fileCount.formatted()) \(pluralWord(item.fileCount, "file", "files")) · \(SwarmClientLogic.seederClarityLabel(item.seederCount))")
                        .font(.caption.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Button("Close") { previewState.reset(); detailItem = nil }.keyboardShortcut(.cancelAction)
            }.padding(14)
            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    // Security & Witness Provenance Strip
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Security & Provenance").font(.headline)
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 6) {
                                if item.isOfficialOrg == true { StatusPill("Official Organization", .ready) }
                                if let sq = item.typosquatOf?.trimmingCharacters(in: .whitespacesAndNewlines), !sq.isEmpty { StatusPill("Caution: Looks like \(sq)", .attention) }
                                StatusPill(item.locallyVerifiedWitnesses > 0 ? "Ed25519 Verified (\(item.locallyVerifiedWitnesses.formatted()))" : "Unattested Mirror", item.locallyVerifiedWitnesses > 0 ? .ready : .attention)
                                if !item.pickleWarningFiles.isEmpty { StatusPill("Pickle weights (\(item.pickleWarningFiles.count.formatted()))", .attention) }
                                if item.hasPythonCode == true { StatusPill("Contains .py code", .attention) }
                            }
                        }
                        if let labels = item.verifiedWitnessLabels, !labels.isEmpty {
                            Text("Approved witnesses: \(labels.joined(separator: ", "))").font(.caption).foregroundStyle(.secondary)
                        }
                        if let sel = item.selection {
                            HStack(spacing: 12) {
                                if let u = sel.archiveURL { Button("Hugging Face Source ↗") { confirmExternalURL = u }.buttonStyle(.link).font(.caption) }
                                if let t = sel.torrentURL { Button("Mirror .torrent ↗") { confirmExternalURL = t }.buttonStyle(.link).font(.caption) }
                            }
                        }
                    }.padding(12).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10))

                    // Hardware-Fit Quant Matrix & Transport Picker
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Select Quantization & Download Transport").font(.headline)
                        if !quants.isEmpty {
                            VStack(spacing: 4) {
                                ForEach(quants) { q in
                                    let fit = SwarmClientLogic.hardwareFitVerdict(sizeBytes: q.totalBytes, hostRamBytes: hostRamBytes)
                                    let isSel = chosenQuant == q.id
                                    Button { selectedQuantByItem[item.id] = q.id } label: {
                                        HStack(spacing: 8) {
                                            Image(systemName: isSel ? "checkmark.circle.fill" : "circle").foregroundStyle(isSel ? Color.accentColor : .secondary)
                                            Text(verbatim: q.displayName).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                                            if q.id == recID { StatusPill("Recommended", .ready) }
                                            Spacer(minLength: 4)
                                            Text(fit.label).font(.caption2).foregroundStyle(fitToneColor(fit))
                                            Text(ByteCountFormatter.string(fromByteCount: Int64(q.totalBytes), countStyle: .file)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                        }.padding(.horizontal, 8).padding(.vertical, 6)
                                        .background(isSel ? Color.accentColor.opacity(0.12) : Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 6))
                                    }.buttonStyle(.plain).disabled(!q.isComplete)
                                }
                            }
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 10) {
                                Picker("Transport", selection: Binding(get: { chosenTransport }, set: { transportByItem[item.id] = $0 })) {
                                    ForEach(TransportChoice.allCases) { t in Text(t.rawValue).tag(t) }
                                }.pickerStyle(.segmented).labelsHidden().controlSize(.small)
                                Spacer(minLength: 6)
                                detailDownloadButton(item: item, quants: quants, chosenQuant: chosenQuant, chosenTransport: chosenTransport, targetBytes: targetBytes, disk: disk, active: active)
                            }
                            VStack(alignment: .leading, spacing: 8) {
                                Picker("Transport", selection: Binding(get: { chosenTransport }, set: { transportByItem[item.id] = $0 })) {
                                    ForEach(TransportChoice.allCases) { t in Text(t.rawValue).tag(t) }
                                }.pickerStyle(.segmented).labelsHidden().controlSize(.small)
                                detailDownloadButton(item: item, quants: quants, chosenQuant: chosenQuant, chosenTransport: chosenTransport, targetBytes: targetBytes, disk: disk, active: active)
                            }
                        }
                        if case .insufficient(let needed, let avail, _, _) = disk {
                            Text("Insufficient disk space: requires \(ByteCountFormatter.string(fromByteCount: Int64(needed), countStyle: .file)), available \(ByteCountFormatter.string(fromByteCount: Int64(avail), countStyle: .file)).")
                                .font(.caption).foregroundStyle(.orange)
                        }
                    }.padding(12).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10))

                    // SHA-256 Verified File Previewer (README.md, .py audit, config.json, LICENSE)
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text("SHA-256 Verified File Preview").font(.headline)
                            Spacer()
                            if let p = previewState.preview {
                                StatusPill("SHA-256 Verified\(p.fromCache ? " · Cached" : "")", .ready)
                            }
                        }
                        if previewableFiles.isEmpty {
                            Text("No previewable text or Python files listed in this manifest.").font(.caption).foregroundStyle(.secondary)
                        } else {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 6) {
                                    ForEach(previewableFiles.prefix(20), id: \.path) { f in
                                        let isPy = f.path.lowercased().hasSuffix(".py")
                                        let selected = previewState.activePath == f.path
                                        Button {
                                            loadVerifiedPreview(item: item, file: f)
                                        } label: {
                                            HStack(spacing: 4) {
                                                if isPy { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange) }
                                                Text(f.path).font(.caption.monospaced())
                                            }
                                            .padding(.horizontal, 8).padding(.vertical, 4)
                                            .background(selected ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.05), in: Capsule())
                                        }.buttonStyle(.plain)
                                    }
                                }
                            }
                            if previewState.isLoading {
                                HStack(spacing: 6) { ProgressView().controlSize(.small); Text("Fetching & verifying SHA-256…").font(.caption).foregroundStyle(.secondary) }
                            } else if let err = previewState.lastError {
                                banner(err, tone: .attention)
                            } else if let prev = previewState.preview {
                                if let warn = prev.warning { banner(warn, tone: .attention) }
                                ScrollView {
                                    Text(verbatim: prev.content)
                                        .font(.system(.caption, design: .monospaced))
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .padding(10)
                                }
                                .frame(minHeight: 160, maxHeight: 320)
                                .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
                            } else {
                                Text("Click README.md, config.json, LICENSE, or any .py file above to verify its SHA-256 hash and read it safely before downloading.")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }.padding(12).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10))
                }.padding(16)
            }
        }
        .frame(minWidth: 520, idealWidth: 720, minHeight: 500)
    }

    @ViewBuilder
    private func detailDownloadButton(
        item: OpenFaceBrowseDTO.Item,
        quants: [SwarmQuantOption],
        chosenQuant: String,
        chosenTransport: TransportChoice,
        targetBytes: UInt64,
        disk: SwarmDiskCheckResult,
        active: Bool
    ) -> some View {
        if let sel = item.selection, item.issue == nil {
            let chosenOpt = quants.first(where: { $0.id == chosenQuant })
            let patterns = SwarmClientLogic.includePatterns(forSelectedOptionID: chosenQuant, in: quants)
            let p2pDisabled = chosenTransport.needsP2P && (!posture.p2pAllowed || item.locallyVerifiedWitnesses == 0)
            let httpsDisabled = !chosenTransport.needsP2P && !posture.httpsAllowed
            if active {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Downloading model…").font(.callout).foregroundStyle(.secondary)
                }
            } else {
                Button("Download (\(ByteCountFormatter.string(fromByteCount: Int64(targetBytes), countStyle: .file)))") {
                    if chosenTransport.needsP2P {
                        pendingP2P = .openFace(selection: sel, includePatterns: patterns, transport: chosenTransport)
                        detailItem = nil
                    } else {
                        startOpenFaceDownload(sel, includePatterns: patterns, transport: .httpsOnly)
                        detailItem = nil
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(disk.isInsufficient || chosenOpt?.isComplete == false || p2pDisabled || httpsDisabled)
            }
        }
    }

    // MARK: - Tab 2: Spotlight & Rescue

    private var spotlightTab: some View {
        VStack(alignment: .leading, spacing: 14) {
            // NostrFace Decentralized Catalog (BIP-340 + BEP-52)
            VStack(alignment: .leading, spacing: 8) {
                ViewThatFits(in: .horizontal) {
                    HStack {
                        nostrFaceHeader
                        Spacer()
                        nostrFaceActionButtons
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        nostrFaceHeader
                        nostrFaceActionButtons
                    }
                }
                if let err = nostrFaceError { banner(err, tone: .attention) }
                if let nf = nostrFaceCatalog {
                    Text(verbatim: "\(nf.entries.count.formatted()) verified · \(nf.apiBase)\(nf.fromCache == true ? " (cached)" : "")")
                        .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    ForEach(nf.entries.prefix(8)) { entry in
                        let ev = entry.event
                        let busy = startingNostrFaceRepos.contains(ev.repoId)
                        VStack(alignment: .leading, spacing: 5) {
                            HStack(alignment: .top, spacing: 6) {
                                Text(verbatim: ev.repoId).font(.callout.weight(.semibold))
                                    .fixedSize(horizontal: false, vertical: true)
                                if ev.trustedOfficialIndexer { StatusPill("Official Indexer", .ready) }
                                if entry.openfaceWitnessVerified { StatusPill("OpenFace Verified", .ready) }
                                if ev.seedingEligible { StatusPill("Seedable", .ready) }
                                Spacer(minLength: 4)
                            }
                            let sizeLabel = ByteCountFormatter.string(
                                fromByteCount: Int64(ev.totalSizeBytes),
                                countStyle: .file
                            )
                            let metaLine = "\(SwarmClientLogic.seederClarityLabel(entry.seeders)) · "
                                + "\(sizeLabel) · \(cleanLicense(ev.license)) · rev \(ev.revision.prefix(10))"
                            Text(metaLine)
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(.secondary)
                            HStack(spacing: 8) {
                                Button(busy ? "Starting…" : "Download Fast HTTPS") {
                                    startNostrFaceDownload(event: ev, rawEventJson: nil, transport: .httpsOnly)
                                }
                                .buttonStyle(.borderedProminent).controlSize(.small)
                                .disabled(!posture.httpsAllowed || busy)
                                Button("Download Hybrid P2P…") {
                                    pendingP2P = .nostrFace(event: ev, rawEventJson: nil, transport: .autoHybrid)
                                }
                                .controlSize(.small)
                                .disabled(!posture.p2pAllowed || busy || (!ev.trustedOfficialIndexer && !entry.openfaceWitnessVerified))
                            }
                        }.padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                    }
                } else {
                    Text("Sync NostrFace or query Nostr relays directly to browse BIP-340 signed BEP-52 listings.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }.padding(12).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 10))

            // Pirate Face Live Spotlight
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Pirate Face Live Spotlight").font(.headline)
                        Text("Community seeding targets cross-checked against your local Ed25519-verified OpenFace snapshot.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button(pirateFaceLoading ? "Loading…" : "Refresh Spotlight") { loadPirateFaceHome() }
                        .controlSize(.small).disabled(pirateFaceLoading || !posture.canQueryControlPlane)
                }
                if let err = pirateFaceError { banner(err, tone: .attention) }
                if let home = activePirateFaceHome {
                    ForEach(home.spotlights.prefix(6)) { sp in
                        VStack(alignment: .leading, spacing: 5) {
                            ViewThatFits(in: .horizontal) {
                                HStack(alignment: .top, spacing: 6) {
                                    Text(verbatim: sp.repoId).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                    if sp.isOfficialOrg == true { StatusPill("Official", .ready) }
                                    if let sq = sp.typosquatOf?.trimmingCharacters(in: .whitespacesAndNewlines), !sq.isEmpty { StatusPill("Looks like \(sq)", .attention) }
                                    if sp.openfaceWitnessVerified { StatusPill("OpenFace Verified", .ready) }
                                    Spacer(minLength: 4)
                                    Button("Inspect Quants") {
                                        inspectPirateFaceRepo(repoId: sp.repoId, quant: nil, licenseHint: sp.license, estimatedBytes: sp.sizeBytes)
                                    }.controlSize(.small).disabled(pirateFaceState.isLoading || !posture.canQueryControlPlane)
                                }
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(verbatim: sp.repoId).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                    HStack(spacing: 6) {
                                        if sp.isOfficialOrg == true { StatusPill("Official", .ready) }
                                        if sp.openfaceWitnessVerified { StatusPill("OpenFace Verified", .ready) }
                                        Button("Inspect Quants") {
                                            inspectPirateFaceRepo(repoId: sp.repoId, quant: nil, licenseHint: sp.license, estimatedBytes: sp.sizeBytes)
                                        }.controlSize(.small).disabled(pirateFaceState.isLoading || !posture.canQueryControlPlane)
                                    }
                                }
                            }
                            ProgressView(value: Double(min(100, sp.progressPct)), total: 100)
                            Text("\(sp.seeders.formatted()) / \(sp.targetSeeders.formatted()) \(pluralWord(Int(min(sp.targetSeeders, UInt64(Int.max))), "seeder", "seeders")) (\(min(100, sp.progressPct))%) · \(ByteCountFormatter.string(fromByteCount: Int64(sp.sizeBytes), countStyle: .file)) · \(cleanLicense(sp.license))")
                                .font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }.padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                    }
                    if let lookup = activePirateFaceLookup {
                        VStack(alignment: .leading, spacing: 6) {
                            HStack(alignment: .top) {
                                Text(verbatim: "Inspecting \(lookup.repoId)").font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                Spacer(minLength: 6)
                                Button("Close") { pirateFaceState.close() }.controlSize(.small)
                            }
                            Text("rev \(lookup.revision.prefix(12)) · \(lookup.seeders.formatted()) \(pluralWord(Int(min(lookup.seeders, UInt64(Int.max))), "peer", "peers")) · \(lookup.files.count.formatted()) \(pluralWord(lookup.files.count, "file", "files")) · \(cleanLicense(lookup.license))")
                                .font(.caption.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            HStack(spacing: 8) {
                                if lookup.hfBacked {
                                    Button("Download Fast HTTPS") { startPirateFaceDownload(lookup: lookup, transport: .httpsOnly) }
                                        .buttonStyle(.borderedProminent).controlSize(.small).disabled(!posture.httpsAllowed || startingPirateFaceRepos.contains(lookup.repoId))
                                }
                                Button("Download Hybrid P2P…") { pendingP2P = .pirateFace(lookup: lookup, transport: .autoHybrid) }
                                    .controlSize(.small).disabled(!posture.p2pAllowed || startingPirateFaceRepos.contains(lookup.repoId))
                            }
                        }.padding(10).background(Color.accentColor.opacity(0.07), in: RoundedRectangle(cornerRadius: 8))
                    }
                } else {
                    Text("Click Refresh Spotlight to load active community seeding campaigns.").font(.caption).foregroundStyle(.secondary)
                }
            }.padding(12).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 10))

            // OpenFace Slim Endangered Feed (<3 seeders)
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("OpenFace Endangered Model Rescue (< 3 Seeders)").font(.headline)
                        Text("Lightweight /api/v1/swarm/endangered?slim=1 feed. Only permissive SPDX models can be seeded.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button(endangeredLoading ? "Loading…" : "Load Endangered Feed") { loadEndangeredSlim() }
                        .controlSize(.small).disabled(endangeredLoading || !posture.canQueryControlPlane)
                }
                if let err = endangeredError { banner(err, tone: .attention) }
                if let feed = endangeredFeed {
                    ForEach(feed.items.prefix(12)) { row in
                        ViewThatFits(in: .horizontal) {
                            HStack(alignment: .top, spacing: 8) {
                                endangeredRowInfo(row)
                                Spacer(minLength: 4)
                                Button("Search in Discover") {
                                    searchQuery = row.repoId; selectedTab = .discover
                                    if posture.canBrowseCatalog { runBrowse(append: false) }
                                }.controlSize(.small)
                            }
                            VStack(alignment: .leading, spacing: 6) {
                                endangeredRowInfo(row)
                                Button("Search in Discover") {
                                    searchQuery = row.repoId; selectedTab = .discover
                                    if posture.canBrowseCatalog { runBrowse(append: false) }
                                }.controlSize(.small)
                            }
                        }.padding(8).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                    }
                } else {
                    Text("Click Load Endangered Feed to find rare open-weight models needing preservation seeders.").font(.caption).foregroundStyle(.secondary)
                }
            }.padding(12).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 10))
        }
    }

    private func endangeredRowInfo(_ row: OpenFaceEndangeredDTO.Row) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: row.repoId).font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 6) {
                if row.isOfficialOrg { StatusPill("Official", .ready) }
                if let sq = row.typosquatOf?.trimmingCharacters(in: .whitespacesAndNewlines), !sq.isEmpty { StatusPill("Looks like \(sq)", .attention) }
                StatusPill(row.seedingEligible ? "Seedable (\(cleanLicense(row.license)))" : "Download-only", row.seedingEligible ? .ready : .off)
            }
            Text("\(SwarmClientLogic.seederClarityLabel(row.seederCount)) · \(ByteCountFormatter.string(fromByteCount: Int64(row.totalSizeBytes), countStyle: .file)) · rev \(row.revision.prefix(10))")
                .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
        }
    }

    // MARK: - Tab 3: Library & Seeding

    private var libraryTab: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let fsWarn = activeStatus?.fsProbe?.warning, !fsWarn.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                banner(fsWarn, tone: .attention)
            }
            if let p2pReason = posture.p2pBlockedReason {
                Text(verbatim: p2pReason).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }

            // Pending Coding-Agent MCP Proposals (paginated for 1,000-row safety)
            if !pendingProposals.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Agent Download Proposals (\(pendingProposals.count.formatted()))").font(.headline)
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(pendingProposals.prefix(proposalsLimit)) { prop in
                            ViewThatFits(in: .horizontal) {
                                HStack(alignment: .top, spacing: 8) {
                                    proposalInfo(prop)
                                    Spacer(minLength: 6)
                                    proposalActions(prop)
                                }
                                VStack(alignment: .leading, spacing: 6) {
                                    proposalInfo(prop)
                                    proposalActions(prop)
                                }
                            }.padding(10).background(Color.accentColor.opacity(0.07), in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                    if pendingProposals.count > proposalsLimit {
                        Button("Show More Proposals (\(pendingProposals.count - proposalsLimit) remaining)") { proposalsLimit += 12 }.controlSize(.small)
                    }
                }
            }

            // Active & Recent Transfers (paginated + clamped progress)
            if !activeTransfers.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Transfers (\(activeTransfers.count.formatted()))").font(.headline)
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(activeTransfers.prefix(transfersLimit)) { t in
                            let isSeed = t.kind == "seed"
                            let isHttpsOnly = t.kind == "download-https"
                            let phaseTone: Tone = switch t.phase {
                            case "failed": .attention
                            case "completed": .ready
                            case "cancelled", "stopped": .off
                            default: .working
                            }
                            VStack(alignment: .leading, spacing: 5) {
                                HStack(alignment: .top, spacing: 6) {
                                    Text(verbatim: t.repoId).font(.callout.weight(.semibold)).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                                    StatusPill(t.phase.capitalized, phaseTone)
                                    Spacer(minLength: 4)
                                    if Self.stoppablePhases.contains(t.phase) {
                                        Button(stoppingIDs.contains(t.id) ? "Stopping…" : "Stop") { stopTransfer(id: t.id) }
                                            .controlSize(.small).disabled(stoppingIDs.contains(t.id) || stoppingAll)
                                    } else {
                                        Button("Dismiss") { dismissed.insert(t.id) }.controlSize(.small)
                                    }
                                }
                                if !isSeed && t.totalBytes > 0 && (t.phase == "downloading" || t.phase == "verifying") {
                                    ProgressView(value: max(0.0, min(1.0, Double(t.downloadedBytes) / Double(max(1, t.totalBytes)))))
                                }
                                let dlBytes = CloakByteFormat.string(t.downloadedBytes)
                                let totalBytes = CloakByteFormat.string(t.totalBytes)
                                let dlSpeed = SwarmClientLogic.formatSpeedBps(t.downloadSpeedBps)
                                let upBytes = CloakByteFormat.string(t.uploadedBytes)
                                let upSpeed = SwarmClientLogic.formatSpeedBps(t.uploadSpeedBps)
                                let peersText = "\(t.livePeers.formatted()) \(pluralWord(t.livePeers, "peer", "peers"))"
                                let dlStats = "↓ \(dlBytes) / \(totalBytes) (\(dlSpeed))"
                                let peerStats = "↑ \(upBytes) (\(upSpeed)) · \(peersText)"
                                Text(verbatim: isSeed ? peerStats : (isHttpsOnly ? dlStats : "\(dlStats) · \(peerStats)"))
                                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                if let err = t.error {
                                    Text(verbatim: SwarmClientLogic.friendlyError(err)).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                                }
                            }.padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                    if activeTransfers.count > transfersLimit {
                        Button("Show More Transfers (\(activeTransfers.count - transfersLimit) remaining)") { transfersLimit += 12 }.controlSize(.small)
                    }
                }
            }

            // Verified Local Bundles (paginated + wrapping action grid so zero buttons clip at 320px / 200% text)
            VStack(alignment: .leading, spacing: 8) {
                Text("Verified Local Bundles (\(sortedInstalls.count.formatted()))").font(.headline)
                if sortedInstalls.isEmpty {
                    Text("No verified Swarm bundles installed yet. Download a model from Discover or cross-seed an existing local cache below.")
                        .font(.caption).foregroundStyle(.secondary)
                } else {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(sortedInstalls.prefix(installsLimit)) { inst in
                            let seedReason = activeStatus?.seedBlocks?[inst.installId]
                            VStack(alignment: .leading, spacing: 6) {
                                Text(verbatim: inst.repoId ?? inst.installId).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                Text("\(inst.installId) · \(cleanLicense(inst.licenseSpdx)) · \(ByteCountFormatter.string(fromByteCount: Int64(inst.totalBytes), countStyle: .file))")
                                    .font(.caption2.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                LazyVGrid(columns: [GridItem(.adaptive(minimum: 112), spacing: 6, alignment: .leading)], alignment: .leading, spacing: 6) {
                                    Button(adoptingIDs.contains(inst.installId) ? "Activating…" : "Run in Chat") {
                                        adoptBundleForChat(inst)
                                    }.controlSize(.small).buttonStyle(.borderedProminent).disabled(adoptingIDs.contains(inst.installId))
                                    Button(exportingHfIDs.contains(inst.installId) ? "Exporting…" : "Export HF Cache") {
                                        exportHfCache(inst)
                                    }.controlSize(.small).disabled(exportingHfIDs.contains(inst.installId))
                                    Button(exportingOllamaIDs.contains(inst.installId) ? "Exporting…" : "Export Ollama") {
                                        exportOllama(inst)
                                    }.controlSize(.small).disabled(exportingOllamaIDs.contains(inst.installId))
                                    if let onOpenBenchmarks {
                                        Button("Benchmark") { onOpenBenchmarks() }.controlSize(.small)
                                    }
                                    Button(startingSeedIDs.contains(inst.installId) ? "Starting…" : "Share") {
                                        pendingSeed = inst
                                    }.controlSize(.small).disabled(!posture.p2pAllowed || startingSeedIDs.contains(inst.installId) || seedReason != nil)
                                    Button("Finder") {
                                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: inst.runtimeViewDir)])
                                    }.controlSize(.small)
                                }
                                if let seedReason { Text(verbatim: seedReason).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                            }.padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                    if sortedInstalls.count > installsLimit {
                        Button("Show More Bundles (\((sortedInstalls.count - installsLimit).formatted()) remaining)") { installsLimit += 12 }.controlSize(.small)
                    }
                }
            }.padding(12).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 10))

            // Seeding Policy Presets
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Seeding Policy & Limits").font(.headline)
                    Spacer()
                    if savingPolicy { ProgressView().controlSize(.mini) }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        policyPresetButton("Conservative", id: "conservative", detail: "1 MiB/s · 10 GiB · 24h")
                        policyPresetButton("Polite", id: "polite", detail: "5 MiB/s · 25 GiB · 72h")
                        policyPresetButton("Contributor", id: "contributor", detail: "20 MiB/s · 100 GiB · 7d")
                    }
                    VStack(spacing: 6) {
                        policyPresetButton("Conservative", id: "conservative", detail: "1 MiB/s · 10 GiB · 24h")
                        policyPresetButton("Polite", id: "polite", detail: "5 MiB/s · 25 GiB · 72h")
                        policyPresetButton("Contributor", id: "contributor", detail: "20 MiB/s · 100 GiB · 7d")
                    }
                }
                let pauseBatteryBinding = Binding<Bool>(
                    get: { seedingPolicy.pauseOnBattery },
                    set: {
                        var p = seedingPolicy
                        p.pauseOnBattery = $0
                        savePolicy(p)
                    }
                )
                let pauseActiveBinding = Binding<Bool>(
                    get: { seedingPolicy.pauseWhenActive },
                    set: {
                        var p = seedingPolicy
                        p.pauseWhenActive = $0
                        savePolicy(p)
                    }
                )
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 14) {
                        Toggle("Pause on battery", isOn: pauseBatteryBinding).toggleStyle(.checkbox).controlSize(.small)
                        Toggle("Pause while chatting/coding", isOn: pauseActiveBinding).toggleStyle(.checkbox).controlSize(.small)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Toggle("Pause on battery", isOn: pauseBatteryBinding).toggleStyle(.checkbox).controlSize(.small)
                        Toggle("Pause while chatting/coding", isOn: pauseActiveBinding).toggleStyle(.checkbox).controlSize(.small)
                    }
                }
            }.padding(12).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 10))

            // Dedupe & Cross-Seed My AI Library
            VStack(alignment: .leading, spacing: 10) {
                Text("Deduplicate & Cross-Seed Local AI Caches").font(.headline)
                Text("Find duplicate GGUF/safetensors files across Ollama, LM Studio, Hugging Face, llama.cpp, and ComfyUI using 4 KiB head+tail pre-hashing. APFS Copy-on-Write clones reclaim gigabytes with independent inodes (never hard-linking writable caches).")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { dedupeActionButtons }
                    VStack(alignment: .leading, spacing: 6) { dedupeActionButtons }
                }
                if let err = dedupeError ?? crossSeedError { banner(err, tone: .attention) }
                if let rep = dedupeReport {
                    Text("Scanned \(rep.filesScanned.formatted()) \(pluralWord(rep.filesScanned, "file", "files")) · \(rep.duplicateFiles.formatted()) \(pluralWord(rep.duplicateFiles, "duplicate", "duplicates")) · \(ByteCountFormatter.string(fromByteCount: Int64(rep.reclaimableBytes), countStyle: .file)) reclaimable\(rep.reclaimedBytes > 0 ? " · \(ByteCountFormatter.string(fromByteCount: Int64(rep.reclaimedBytes), countStyle: .file)) reclaimed" : "").")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                if let cs = crossSeedScanResult {
                    Text("Cross-seed matches: \(cs.matches.count.formatted()) \(pluralWord(cs.matches.count, "repo", "repos")) (\(cs.stats.fullRepos.formatted()) complete) across \(cs.stats.filesVisited.formatted()) \(pluralWord(cs.stats.filesVisited, "file", "files")).")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    ForEach(cs.matches.prefix(8)) { m in
                        HStack(alignment: .top) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(verbatim: m.repoId).font(.caption.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                Text("\(m.matchedFiles.count)/\(m.totalFiles) \(pluralWord(m.totalFiles, "file", "files")) · \(ByteCountFormatter.string(fromByteCount: Int64(m.matchedBytes), countStyle: .file)) · \(cleanLicense(m.license))")
                                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 4)
                            if m.alreadyInstalled {
                                StatusPill("Installed", .ready)
                            } else if m.fullMatch && m.seedingEligible {
                                Button(crossSeedIngestingV2.contains(m.infohashV2) ? "Adding…" : "Add Zero-Copy") {
                                    ingestCrossSeed(m)
                                }.controlSize(.small).disabled(crossSeedIngestingV2.contains(m.infohashV2))
                            }
                        }.padding(8).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
                    }
                }
            }.padding(12).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 10))
        }
    }

    private func proposalInfo(_ prop: SwarmProposalDTO) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: "\(prop.repoId) — proposed by \(prop.proposedBy)").font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
            Text(verbatim: prop.rationale).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let pats = prop.includePatterns, !pats.isEmpty {
                Text("Quants: \(pats.joined(separator: ", "))").font(.caption2.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func proposalActions(_ prop: SwarmProposalDTO) -> some View {
        HStack(spacing: 6) {
            Button("Review in Discover") {
                searchQuery = prop.repoId; selectedTab = .discover
                if posture.canBrowseCatalog { runBrowse(append: false) }
            }.controlSize(.small).buttonStyle(.borderedProminent)
            Button("Dismiss") { resolveProposal(id: prop.id, status: "dismissed") }.controlSize(.small)
        }
    }

    @ViewBuilder
    private var dedupeActionButtons: some View {
        Button(dedupeLoading ? "Scanning…" : "Scan Duplicate Weights (Dry Run)") { runDedupeScan(applyCow: false) }
            .controlSize(.small).disabled(dedupeLoading)
        if let rep = dedupeReport, rep.reclaimableBytes > 0 {
            Button("Reclaim \(ByteCountFormatter.string(fromByteCount: Int64(rep.reclaimableBytes), countStyle: .file)) via APFS Clones") {
                confirmApplyDedupe = true
            }.controlSize(.small).buttonStyle(.borderedProminent).disabled(dedupeLoading)
        }
        Button(crossSeedScanning ? "Scanning…" : "Cross-Seed Scan") { runCrossSeedScan() }
            .controlSize(.small).disabled(crossSeedScanning)
    }

    private func policyPresetButton(_ title: String, id: String, detail: String) -> some View {
        let on = seedingPolicy.preset == id
        return Button {
            var next = seedingPolicy
            next.preset = id
            savePolicy(next)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.caption.weight(.semibold))
                Text(detail).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
            }
            .padding(8).frame(maxWidth: .infinity, alignment: .leading)
            .background(on ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(on ? Color.accentColor : .clear, lineWidth: 1))
        }.buttonStyle(.plain)
    }

    // MARK: - Tab 4: Inspect & Pack

    private var inspectTab: some View {
        VStack(alignment: .leading, spacing: 14) {
            // Offline Verifier (.torrent, magnet:, SHA-256, BEP-44 DHT / Nostr NIP-35 JSON)
            VStack(alignment: .leading, spacing: 8) {
                Text("Offline Cryptographic Verifier").font(.headline)
                Text("Verify a local .torrent file path, magnet: URI, 64-character file SHA-256, or serverless BEP-44 DHT / Nostr NIP-35 kind:2003 JSON record with zero network egress.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    TextField("Paste .torrent path, magnet:, 64-hex SHA-256, or BEP-44 / Nostr JSON…", text: $inspectInput)
                        .textFieldStyle(.roundedBorder).font(.caption.monospaced())
                        .onSubmit { runOfflineInspect() }
                    Button("Inspect") { runOfflineInspect() }.buttonStyle(.borderedProminent).disabled(inspectInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                if let err = inspectError { banner(err, tone: .attention) }
                if let srv = serverlessResult {
                    VStack(alignment: .leading, spacing: 5) {
                        if let nf = srv.nostrFace {
                            HStack {
                                Text("Verified NostrFace KIND:2003 (BIP-340)").font(.callout.weight(.semibold))
                                StatusPill(
                                    nf.trustedOfficialIndexer ? "Official NostrFace Indexer" : "Valid Community Signer",
                                    nf.trustedOfficialIndexer ? .ready : .attention
                                )
                            }
                            let nfSize = ByteCountFormatter.string(
                                fromByteCount: Int64(nf.totalSizeBytes),
                                countStyle: .file
                            )
                            Text("Repo: \(nf.repoId) · rev \(nf.revision.prefix(12)) · \(nfSize)")
                                .font(.caption.monospaced())
                            Text("v1: \(nf.infohashV1)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                            Text("v2: \(nf.infohashV2)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                            if !nf.pickleWarningFiles.isEmpty || nf.hasPythonCode {
                                StatusPill("Caution: contains pickle or Python code", .attention)
                            }
                            HStack(spacing: 8) {
                                Button("Download Fast HTTPS") {
                                    startNostrFaceDownload(event: nf, rawEventJson: lastServerlessRawJson, transport: .httpsOnly)
                                }
                                .buttonStyle(.borderedProminent).controlSize(.small)
                                .disabled(!posture.httpsAllowed || startingNostrFaceRepos.contains(nf.repoId))
                                Button("Download Hybrid P2P…") {
                                    pendingP2P = .nostrFace(event: nf, rawEventJson: lastServerlessRawJson, transport: .autoHybrid)
                                }
                                .controlSize(.small)
                                .disabled(!posture.p2pAllowed || startingNostrFaceRepos.contains(nf.repoId))
                            }
                        } else if let ptr = srv.pointer {
                            let bridgeTitle = srv.kind == "nostrNip35"
                                ? "Verified Nostr NIP-35 Dual-Crypto Bridge"
                                : "Verified BEP-44 Signed DHT Pointer"
                            HStack {
                                Text(bridgeTitle)
                                    .font(.callout.weight(.semibold))
                                StatusPill(
                                    ptr.trustedOfficialWitness ? "Official OpenFace Witness" : "Valid Unpinned Signer",
                                    ptr.trustedOfficialWitness ? .ready : .attention
                                )
                            }
                            if let repo = srv.repoId { Text("Repo: \(repo) · rev \(ptr.revision.prefix(12))").font(.caption.monospaced()) }
                            Text("v1: \(ptr.infohashV1)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                            Text("v2: \(ptr.infohashV2)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                            if ptr.hasPickleFiles || ptr.hasPythonCode {
                                StatusPill("Caution: contains pickle or Python code", .attention)
                            }
                        }
                    }.padding(10).background(Color.green.opacity(0.07), in: RoundedRectangle(cornerRadius: 8))
                }
                if let res = activeInspect {
                    VStack(alignment: .leading, spacing: 4) {
                        if let tor = res.torrent {
                            Text("\(tor.name) · \(tor.fileCount.formatted()) \(pluralWord(tor.fileCount, "file", "files")) · \(tor.isHybridV2 == true ? "Hybrid v1+v2" : "v1") · Inspect Only").font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                            Text("v1: \(tor.infohashV1)").font(.caption2.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            if let v2 = tor.infohashV2 { Text("v2: \(v2)").font(.caption2.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                        } else if let mag = res.magnet {
                            Text("\(mag.displayName ?? "Magnet URI") · \(mag.isHybridV2 == true ? "OpenFace Hybrid v1+v2" : "v1")").font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                            Text("v1: \(mag.infohashV1)").font(.caption2.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            Text(mag.note).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }.padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                }
                if let sha = sha256FindResult {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(sha.openfaceHits) { h in
                            Text("OpenFace · \(h.repoId) · \(h.filePath) · \(h.locallyVerifiedWitnesses.formatted()) \(pluralWord(h.locallyVerifiedWitnesses, "verified signer", "verified signers"))").font(.caption).fixedSize(horizontal: false, vertical: true)
                        }
                        ForEach(sha.piratefaceHits) { h in
                            Text("Pirate Face · \(h.repoId) · \(h.path)").font(.caption).fixedSize(horizontal: false, vertical: true)
                        }
                        ForEach(nostrFaceShaHits) { hit in
                            Text("NostrFace · \(hit.event.repoId) · rev \(hit.event.revision.prefix(10)) (cached BIP-340)")
                                .font(.caption).fixedSize(horizontal: false, vertical: true)
                        }
                        if sha.openfaceHits.isEmpty && sha.piratefaceHits.isEmpty && nostrFaceShaHits.isEmpty {
                            Text("No matches in local snapshot or cached NostrFace catalog.").font(.caption).foregroundStyle(.secondary)
                        }
                        if posture.canQueryControlPlane && !lastInspectedSha256.isEmpty {
                            Button(sha256OnlineLoading ? "Searching Pirate Face…" : "Also Search Pirate Face Online") {
                                runSha256Lookup(sha256: lastInspectedSha256, includePirateface: true)
                            }.controlSize(.small).disabled(sha256OnlineLoading)
                        }
                    }.padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                }
            }.padding(12).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 10))

            // GUI Pack & Share Local Model
            VStack(alignment: .leading, spacing: 8) {
                Text("Pack & Share a Local Model (Hybrid v1+v2)").font(.headline)
                Text("Deterministically pack any local model directory into an OpenFace-compatible BEP-52 Hybrid v1+v2 bundle with automatic secret-file blocking and permissive SPDX verification.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    TextField("Local model folder path…", text: $packFolder).textFieldStyle(.roundedBorder).font(.caption.monospaced())
                    Button("Choose Folder…") { pickPackFolder() }.controlSize(.small)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        TextField("org/model-name", text: $packRepoId).textFieldStyle(.roundedBorder)
                        TextField("40-hex commit SHA (optional)", text: $packRevision).textFieldStyle(.roundedBorder).font(.caption.monospaced())
                        Picker("License", selection: $packLicense) {
                            ForEach(["Apache-2.0", "MIT", "BSD-3-Clause", "BSD-2-Clause", "CC0-1.0", "ISC"], id: \.self) { Text($0).tag($0) }
                        }.labelsHidden().frame(width: 130)
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        TextField("org/model-name", text: $packRepoId).textFieldStyle(.roundedBorder)
                        TextField("40-hex commit SHA (optional)", text: $packRevision).textFieldStyle(.roundedBorder).font(.caption.monospaced())
                        Picker("License", selection: $packLicense) {
                            ForEach(["Apache-2.0", "MIT", "BSD-3-Clause", "BSD-2-Clause", "CC0-1.0", "ISC"], id: \.self) { Text($0).tag($0) }
                        }.labelsHidden().frame(width: 130)
                    }
                }
                HStack {
                    Button(packing ? "Packing…" : "Pack Hybrid v1+v2 Bundle") { runPackLocalDir() }
                        .buttonStyle(.borderedProminent).disabled(packing || packFolder.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || packRepoId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    if let pm = packMessage { Text(pm).font(.caption).foregroundStyle(.green) }
                }
                if let pe = packError { banner(pe, tone: .attention) }
            }.padding(12).background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 10))
        }
    }

    // MARK: - Helpers & FFI Actions

    private func cleanLicense(_ raw: String?) -> String {
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? "License unspecified" : trimmed
    }

    private func pluralWord(_ count: Int, _ singular: String, _ plural: String) -> String {
        count == 1 ? singular : plural
    }

    private func fitToneColor(_ fit: SwarmClientLogic.HardwareFit) -> Color {
        switch fit {
        case .comfortable: .green
        case .tight: .orange
        case .tooLarge: .red
        case .unknown: .secondary
        }
    }

    private func banner(_ text: String, tone: Tone) -> some View {
        HStack(spacing: 6) {
            Image(systemName: tone == .ready ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                .foregroundStyle(tone == .ready ? .green : .orange)
            Text(verbatim: text).font(.caption).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
        }.padding(9).background((tone == .ready ? Color.green : Color.orange).opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
    }

    private func isDownloadActive(infohashV1: String) -> Bool {
        checking.values.contains { $0.infohashV1 == infohashV1 } ||
        activeTransfers.contains { $0.kind != "seed" && Self.livePhases.contains($0.phase) && $0.infohashV1 == infohashV1 }
    }

    private func invokeShareFFI<P: Encodable & Sendable, R: Decodable & Sendable>(
        _ op: String, params: P, priority: TaskPriority = .userInitiated, completion: @escaping @MainActor (Result<R, Error>) -> Void
    ) {
        Task.detached(priority: priority) {
            let result: Result<R, Error> = Result { try CloakFFI.invoke(op, params: params) }
            await MainActor.run { completion(result) }
        }
    }

    private func loadStatus() {
        statusSeq += 1; let seq = statusSeq
        freeDiskBytes = MacHardwareProfile.availableDiskBytes(at: Launch.layout.support)
        struct Req: Encodable, Sendable { let dataDir: String }
        invokeShareFFI("models.share_status", params: Req(dataDir: Launch.layout.support.path), priority: .utility) { (res: Result<ModelShareStatusDTO, Error>) in
            guard seq == statusSeq else { return }
            if case .success(let snap) = res {
                status = snap
                if let ps = pendingSeed, snap.seedBlocks?[ps.installId] != nil { pendingSeed = nil }
                if let pol = snap.seedingPolicy { seedingPolicy = pol }
                if let si = snap.snapshotInfo {
                    snapshotInfo = si
                    if !autoLoadedSnapshotOnce {
                        autoLoadedSnapshotOnce = true
                        offlineSnapshotOnly = true
                        runBrowse(append: false)
                    }
                }
            }
        }
    }

    private func syncSnapshot(forceRefresh: Bool, offlineOnly: Bool) {
        snapshotSeq += 1; let seq = snapshotSeq
        if !offlineOnly {
            snapshotSyncing = true
            actionError = nil
            actionMessage = nil
        }
        struct Req: Encodable, Sendable {
            let dataDir: String
            let mirrorUrl: String?
            let torSocksProxy: String?
            let viaTor, forceRefresh, offlineOnly: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        let req = Req(
            dataDir: Launch.layout.support.path, mirrorUrl: mirrorURL, torSocksProxy: effectiveTorProxy,
            viaTor: posture.effectiveControlPlaneTor, forceRefresh: forceRefresh, offlineOnly: offlineOnly,
            securityProfile: settings.securityProfile.rawValue, offlineSessionEnforced: settings.offlineSessionEnforced
        )
        invokeShareFFI("models.openface_snapshot_sync", params: req, priority: offlineOnly ? .utility : .userInitiated) { (res: Result<OpenFaceSnapshotSyncDTO, Error>) in
            guard seq == snapshotSeq else { return }
            snapshotSyncing = false
            switch res {
            case .success(let info):
                snapshotInfo = info
                if !offlineOnly {
                    actionMessage = "Synced local OpenFace catalog (\(info.verifiedEntries.formatted()) verified entries indexed for instant offline search)."
                    offlineSnapshotOnly = true
                    runBrowse(append: false)
                } else if !autoLoadedSnapshotOnce {
                    autoLoadedSnapshotOnce = true
                    offlineSnapshotOnly = true
                    runBrowse(append: false)
                }
            case .failure(let err):
                if !offlineOnly { actionError = SwarmClientLogic.friendlyError(err.localizedDescription) }
            }
        }
    }

    private func runBrowse(append: Bool) {
        let key = currentQueryKey
        let params: (seq: Int, offset: Int, limit: Int)
        if append {
            guard let next = browseState.beginLoadMore(for: key) else { return }
            params = next
        } else {
            params = browseState.beginInitialLoad(for: key)
            browseResult = nil
        }
        struct Req: Encodable, Sendable {
            let dataDir: String
            let mirrorUrl: String?
            let query: String
            let repoType, category, health, sortBy: String?
            let limit, offset: Int
            let maxSizeBytes: UInt64?
            let safeOnly, officialOnly: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let torSocksProxy: String?
            let viaTor, offlineSnapshotOnly: Bool
        }
        let req = Req(
            dataDir: Launch.layout.support.path, mirrorUrl: offlineSnapshotOnly ? nil : mirrorURL, query: searchQuery,
            repoType: categoryFilter == "dataset" ? "dataset" : "all", category: categoryFilter == "all" ? nil : categoryFilter,
            health: healthFilter == "all" ? nil : healthFilter, sortBy: sortBy, limit: params.limit, offset: params.offset,
            maxSizeBytes: fitsMachineOnly ? maxFitBytes : nil, safeOnly: safeOnly, officialOnly: officialOnly,
            securityProfile: settings.securityProfile.rawValue, offlineSessionEnforced: settings.offlineSessionEnforced,
            torSocksProxy: offlineSnapshotOnly ? nil : effectiveTorProxy,
            viaTor: offlineSnapshotOnly ? false : posture.effectiveControlPlaneTor, offlineSnapshotOnly: offlineSnapshotOnly
        )
        invokeShareFFI("models.openface_browse", params: req) { (res: Result<OpenFaceBrowseDTO, Error>) in
            switch res {
            case .success(let dto):
                guard browseState.applyPage(seq: params.seq, append: append, pageItems: dto.items, total: dto.total, backendNextOffset: dto.nextOffset, backendHasMore: dto.hasMore) else { return }
                browseResult = dto
            case .failure(let err):
                _ = browseState.fail(seq: params.seq, message: SwarmClientLogic.friendlyError(err.localizedDescription))
            }
        }
    }

    private func loadVerifiedPreview(item: OpenFaceBrowseDTO.Item, file: OpenFaceBrowseDTO.File) {
        let seq = previewState.begin(path: file.path)
        struct Req: Encodable, Sendable {
            let dataDir: String
            let mirrorUrl: String?
            let repoType, repoId, revision, subset, path, expectedSha256: String
            let torSocksProxy: String?
            let viaTor: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        let req = Req(
            dataDir: Launch.layout.support.path, mirrorUrl: item.selection?.mirrorUrl ?? mirrorURL,
            repoType: item.repoType, repoId: item.repoId, revision: item.revision, subset: item.selection?.subset ?? "",
            path: file.path, expectedSha256: file.sha256, torSocksProxy: effectiveTorProxy,
            viaTor: posture.effectiveControlPlaneTor, securityProfile: settings.securityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced
        )
        invokeShareFFI("models.openface_preview_file", params: req) { (res: Result<OpenFaceFilePreviewDTO, Error>) in
            switch res {
            case .success(let prev): _ = previewState.complete(seq: seq, value: prev)
            case .failure(let err): _ = previewState.fail(seq: seq, message: SwarmClientLogic.friendlyError(err.localizedDescription))
            }
        }
    }

    private func startOpenFaceDownload(_ choice: OpenFaceSelection, includePatterns: [String], transport: TransportChoice) {
        actionError = nil; actionMessage = nil
        checking[choice.id] = choice
        struct Req: Encodable, Sendable {
            let dataDir, securityProfile: String
            let selection: OpenFaceSelection
            let includePatterns: [String]
            let useP2p: Bool
            let transportMode: String
            let allowDht: Bool
            let torSocksProxy: String?
            let viaTor, offlineSessionEnforced, explicitP2pConsent: Bool
        }
        let viaTor = posture.effectiveControlPlaneTor || choice.mirrorUrl.lowercased().contains(".onion")
        let req = Req(
            dataDir: Launch.layout.support.path, securityProfile: settings.securityProfile.rawValue,
            selection: choice, includePatterns: includePatterns, useP2p: transport.needsP2P,
            transportMode: transport.wireValue, allowDht: allowDht, torSocksProxy: viaTor ? Launch.supervisor.torSocket : nil,
            viaTor: viaTor, offlineSessionEnforced: settings.offlineSessionEnforced, explicitP2pConsent: transport.needsP2P
        )
        invokeShareFFI("models.openface_download", params: req) { (res: Result<ModelShareStatusDTO.Transfer, Error>) in
            checking.removeValue(forKey: choice.id)
            switch res {
            case .success(let t):
                actionMessage = "Started \(transport.rawValue) download for \(t.repoId)."
                selectedTab = .library
                loadStatus()
            case .failure(let err):
                actionError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func loadPirateFaceHome() {
        pirateFaceSeq += 1; let seq = pirateFaceSeq
        pirateFaceLoading = true; pirateFaceError = nil
        struct Req: Encodable, Sendable {
            let dataDir: String
            let torSocksProxy: String?
            let viaTor: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        let req = Req(dataDir: Launch.layout.support.path, torSocksProxy: effectiveTorProxy, viaTor: posture.effectiveControlPlaneTor, securityProfile: settings.securityProfile.rawValue, offlineSessionEnforced: settings.offlineSessionEnforced)
        invokeShareFFI("models.pirateface_home", params: req) { (res: Result<PirateFaceHomeDTO, Error>) in
            guard seq == pirateFaceSeq else { return }
            pirateFaceLoading = false
            switch res {
            case .success(let home): pirateFaceHome = home
            case .failure(let err): pirateFaceError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func inspectPirateFaceRepo(repoId: String, quant: String?, licenseHint: String?, estimatedBytes: UInt64) {
        let seq = pirateFaceState.beginLookup(licenseHint: licenseHint, estimatedBytes: estimatedBytes)
        struct Req: Encodable, Sendable {
            let dataDir, repoId: String
            let quant, torSocksProxy: String?
            let viaTor: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        let req = Req(dataDir: Launch.layout.support.path, repoId: repoId, quant: quant, torSocksProxy: effectiveTorProxy, viaTor: posture.effectiveControlPlaneTor, securityProfile: settings.securityProfile.rawValue, offlineSessionEnforced: settings.offlineSessionEnforced)
        invokeShareFFI("models.pirateface_lookup", params: req) { (res: Result<PirateFaceLookupDTO, Error>) in
            switch res {
            case .success(let dto): _ = pirateFaceState.complete(seq: seq, value: dto, defaultQuantID: dto.activeQuant ?? dto.quants.first?.quantId ?? "")
            case .failure(let err): _ = pirateFaceState.fail(seq: seq, message: SwarmClientLogic.friendlyError(err.localizedDescription))
            }
        }
    }

    private func startPirateFaceDownload(lookup: PirateFaceLookupDTO, transport: TransportChoice) {
        guard !startingPirateFaceRepos.contains(lookup.repoId) else { return }
        startingPirateFaceRepos.insert(lookup.repoId)
        struct Req: Encodable, Sendable {
            let dataDir, repoId: String; let quant, licenseHint, expectedRevision, expectedInfohash, expectedManifestFingerprint: String?
            let includePatterns: [String]
            let useP2p: Bool
            let transportMode: String
            let allowDht: Bool
            let torSocksProxy: String?
            let viaTor: Bool
            let securityProfile: String
            let offlineSessionEnforced, explicitP2pConsent: Bool
        }
        let req = Req(
            dataDir: Launch.layout.support.path, repoId: lookup.repoId, quant: lookup.activeQuant, licenseHint: lookup.license,
            expectedRevision: lookup.revision, expectedInfohash: lookup.infohash, expectedManifestFingerprint: lookup.manifestFingerprint,
            includePatterns: [], useP2p: transport.needsP2P, transportMode: transport.wireValue, allowDht: allowDht,
            torSocksProxy: effectiveTorProxy, viaTor: posture.effectiveControlPlaneTor,
            securityProfile: settings.securityProfile.rawValue, offlineSessionEnforced: settings.offlineSessionEnforced,
            explicitP2pConsent: transport.needsP2P
        )
        invokeShareFFI("models.pirateface_download", params: req) { (res: Result<ModelShareStatusDTO.Transfer, Error>) in
            startingPirateFaceRepos.remove(lookup.repoId)
            switch res {
            case .success(let t):
                actionMessage = "Started \(transport.rawValue) for \(t.repoId)."
                selectedTab = .library
                loadStatus()
            case .failure(let err): actionError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private var nostrFaceHeader: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("NostrFace Decentralized Catalog (BIP-340 + BEP-52)").font(.headline)
            Text("Schnorr-signed KIND:2003 listings synced from nostrface.co, .onion, or directly from Nostr relays.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    private var nostrFaceActionButtons: some View {
        HStack(spacing: 6) {
            Button(nostrFaceLoading ? "Syncing…" : "Sync NostrFace") { syncNostrFace(forceRefresh: true) }
                .controlSize(.small).disabled(nostrFaceLoading || !posture.canQueryControlPlane)
            Button(nostrFaceLoading ? "Querying…" : "Query Nostr Relays") { browseNostrFaceRelays() }
                .controlSize(.small).disabled(nostrFaceLoading || !posture.canQueryControlPlane)
        }
    }

    private func loadCachedNostrFace() {
        nostrFaceSeq += 1
        let seq = nostrFaceSeq
        struct Req: Encodable, Sendable { let dataDir: String }
        struct Res: Decodable, Sendable { let catalog: NostrFaceCatalogDTO? }
        invokeShareFFI(
            "models.nostrface_cached_catalog",
            params: Req(dataDir: Launch.layout.support.path),
            priority: .utility
        ) { (res: Result<Res, Error>) in
            guard seq == nostrFaceSeq else { return }
            if case .success(let out) = res, let cached = out.catalog {
                nostrFaceCatalog = cached
            }
        }
    }

    private func syncNostrFace(forceRefresh: Bool) {
        nostrFaceSeq += 1
        let seq = nostrFaceSeq
        nostrFaceLoading = true
        nostrFaceError = nil
        struct Req: Encodable, Sendable {
            let dataDir: String
            let torSocksProxy: String?
            let viaTor, forceRefresh, offlineOnly: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        let req = Req(
            dataDir: Launch.layout.support.path, torSocksProxy: effectiveTorProxy,
            viaTor: posture.effectiveControlPlaneTor, forceRefresh: forceRefresh, offlineOnly: false,
            securityProfile: settings.securityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced
        )
        invokeShareFFI("models.nostrface_catalog", params: req) { (res: Result<NostrFaceCatalogDTO, Error>) in
            guard seq == nostrFaceSeq else { return }
            nostrFaceLoading = false
            switch res {
            case .success(let cat): nostrFaceCatalog = cat
            case .failure(let err): nostrFaceError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func browseNostrFaceRelays() {
        nostrFaceSeq += 1
        let seq = nostrFaceSeq
        nostrFaceLoading = true
        nostrFaceError = nil
        struct Req: Encodable, Sendable {
            let dataDir: String
            let limit: Int
            let torSocksProxy: String?
            let viaTor: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        let req = Req(
            dataDir: Launch.layout.support.path, limit: 100, torSocksProxy: effectiveTorProxy,
            viaTor: posture.effectiveControlPlaneTor, securityProfile: settings.securityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced
        )
        invokeShareFFI("models.nostrface_relay_browse", params: req) { (res: Result<NostrFaceCatalogDTO, Error>) in
            guard seq == nostrFaceSeq else { return }
            nostrFaceLoading = false
            switch res {
            case .success(let cat): nostrFaceCatalog = cat
            case .failure(let err): nostrFaceError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func startNostrFaceDownload(
        event: NostrFaceCatalogDTO.Event,
        rawEventJson: String?,
        transport: TransportChoice
    ) {
        guard !startingNostrFaceRepos.contains(event.repoId) else { return }
        startingNostrFaceRepos.insert(event.repoId)
        actionError = nil
        actionMessage = nil
        struct Req: Encodable, Sendable {
            let dataDir, repoId: String
            let expectedRevision, expectedInfohashV2, rawEventJson: String?
            let includePatterns: [String]
            let useP2p: Bool
            let transportMode: String
            let allowDht: Bool
            let torSocksProxy: String?
            let viaTor: Bool
            let securityProfile: String
            let offlineSessionEnforced, explicitP2pConsent: Bool
        }
        let req = Req(
            dataDir: Launch.layout.support.path, repoId: event.repoId, expectedRevision: event.revision,
            expectedInfohashV2: event.infohashV2, rawEventJson: rawEventJson, includePatterns: [],
            useP2p: transport.needsP2P, transportMode: transport.wireValue, allowDht: allowDht,
            torSocksProxy: effectiveTorProxy, viaTor: posture.effectiveControlPlaneTor,
            securityProfile: settings.securityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced, explicitP2pConsent: transport.needsP2P
        )
        invokeShareFFI("models.nostrface_download", params: req) { (res: Result<ModelShareStatusDTO.Transfer, Error>) in
            startingNostrFaceRepos.remove(event.repoId)
            switch res {
            case .success(let t):
                actionMessage = "Started NostrFace \(transport.rawValue) for \(t.repoId)."
                selectedTab = .library
                loadStatus()
            case .failure(let err): actionError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func loadEndangeredSlim() {
        endangeredSeq += 1; let seq = endangeredSeq
        endangeredLoading = true; endangeredError = nil
        struct Req: Encodable, Sendable {
            let mirrorUrl: String?
            let limit: Int
            let torSocksProxy: String?
            let viaTor: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        let req = Req(mirrorUrl: mirrorURL, limit: 40, torSocksProxy: effectiveTorProxy, viaTor: posture.effectiveControlPlaneTor, securityProfile: settings.securityProfile.rawValue, offlineSessionEnforced: settings.offlineSessionEnforced)
        invokeShareFFI("models.openface_endangered_slim", params: req) { (res: Result<OpenFaceEndangeredDTO, Error>) in
            guard seq == endangeredSeq else { return }
            endangeredLoading = false
            switch res {
            case .success(let feed): endangeredFeed = feed
            case .failure(let err): endangeredError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func adoptBundleForChat(_ inst: ModelShareStatusDTO.Install) {
        adoptingIDs.insert(inst.installId); actionError = nil
        struct Req: Encodable, Sendable {
            let dataDir, installId: String
            let hostRamBytes: UInt64
            let hostFreeDiskBytes: UInt64?
            let setActive: Bool
        }
        invokeShareFFI("models.share_adopt_for_chat", params: Req(dataDir: Launch.layout.support.path, installId: inst.installId, hostRamBytes: hostRamBytes, hostFreeDiskBytes: freeDiskBytes, setActive: true)) { (res: Result<AdoptChatDTO, Error>) in
            adoptingIDs.remove(inst.installId)
            switch res {
            case .success(let r):
                adoptedForChatBanner = "Pinned & activated \(inst.repoId ?? inst.installId) (\(r.format.uppercased())) for Local Chat & :8742 coding agents."
            case .failure(let err): actionError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func exportHfCache(_ inst: ModelShareStatusDTO.Install) {
        exportingHfIDs.insert(inst.installId); actionError = nil
        struct Req: Encodable, Sendable { let dataDir, installId: String; let preserveExistingRef: Bool }
        invokeShareFFI("models.share_export_hf_cache", params: Req(dataDir: Launch.layout.support.path, installId: inst.installId, preserveExistingRef: false)) { (res: Result<HfCacheExportDTO, Error>) in
            exportingHfIDs.remove(inst.installId)
            switch res {
            case .success(let out): actionMessage = "Exported \(out.repoId) to Hugging Face cache (\(out.cowClones > 0 ? "\(out.cowClones) APFS clones" : "\(out.filesWritten) files")): \(out.snapshotPath)"
            case .failure(let err): actionError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func exportOllama(_ inst: ModelShareStatusDTO.Install) {
        exportingOllamaIDs.insert(inst.installId); actionError = nil
        struct Req: Encodable, Sendable { let dataDir, installId: String; let invokeCli: Bool }
        invokeShareFFI("models.share_export_ollama", params: Req(dataDir: Launch.layout.support.path, installId: inst.installId, invokeCli: true)) { (res: Result<OllamaExportDTO, Error>) in
            exportingOllamaIDs.remove(inst.installId)
            switch res {
            case .success(let out):
                actionMessage = out.importedIntoOllama
                    ? "Imported '\(out.modelName)' into Ollama (run: ollama run \(out.modelName))."
                    : "Exported Ollama Modelfile to \(out.modelfilePath). Run: \(out.commandHint)"
            case .failure(let err): actionError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func startSeeding(_ inst: ModelShareStatusDTO.Install) {
        startingSeedIDs.insert(inst.installId); actionError = nil
        struct Req: Encodable, Sendable {
            let dataDir, installId: String
            let uploadCapBps: UInt64
            let allowDht: Bool
            let securityProfile: String
            let offlineSessionEnforced, explicitSeedConsent: Bool
        }
        let req = Req(
            dataDir: Launch.layout.support.path, installId: inst.installId,
            uploadCapBps: seedingPolicy.uploadCapBps, allowDht: allowDht,
            securityProfile: settings.securityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced, explicitSeedConsent: true
        )
        invokeShareFFI("models.share_start_seed", params: req) { (res: Result<ModelShareStatusDTO.Transfer, Error>) in
            startingSeedIDs.remove(inst.installId)
            switch res {
            case .success(let t): actionMessage = "Started confined read-only seeding for \(t.repoId)."; loadStatus()
            case .failure(let err): actionError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func savePolicy(_ policy: SeedingPolicyDTO) {
        policySeq += 1; let seq = policySeq
        seedingPolicy = policy; savingPolicy = true
        struct Req: Encodable, Sendable { let dataDir: String; let policy: SeedingPolicyDTO }
        invokeShareFFI("models.share_seeding_policy", params: Req(dataDir: Launch.layout.support.path, policy: policy)) { (res: Result<SeedingPolicyDTO, Error>) in
            guard seq == policySeq else { return }
            savingPolicy = false
            if case .success(let saved) = res { seedingPolicy = saved }
            else if case .failure(let err) = res { actionError = SwarmClientLogic.friendlyError(err.localizedDescription) }
        }
    }

    private func runDedupeScan(applyCow: Bool) {
        guard !dedupeLoading else { return }
        dedupeSeq += 1; let seq = dedupeSeq
        dedupeLoading = true; dedupeError = nil
        struct Req: Encodable, Sendable {
            let dataDir: String
            let dirs: [String]
            let applyCow: Bool
        }
        invokeShareFFI("models.share_dedupe_weights", params: Req(dataDir: Launch.layout.support.path, dirs: [], applyCow: applyCow)) { (res: Result<DedupeReportDTO, Error>) in
            guard seq == dedupeSeq else { return }
            dedupeLoading = false
            switch res {
            case .success(let rep): dedupeReport = rep
            case .failure(let err): dedupeError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func runCrossSeedScan() {
        crossSeedScanSeq += 1; let seq = crossSeedScanSeq
        crossSeedScanning = true; crossSeedError = nil
        struct Empty: Encodable, Sendable {}
        invokeShareFFI("models.cross_seed_roots", params: Empty()) { (rootsRes: Result<[DiscoveredModelRootDTO], Error>) in
            guard seq == crossSeedScanSeq else { return }
            guard case .success(let roots) = rootsRes else {
                crossSeedScanning = false
                crossSeedError = "Could not discover local AI model folders."
                return
            }
            crossSeedRoots = roots
            let dirs = roots.map(\.path) + (crossSeedCustomDir.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? [] : [crossSeedCustomDir.trimmingCharacters(in: .whitespacesAndNewlines)])
            guard !dirs.isEmpty else {
                crossSeedScanning = false
                crossSeedError = "No standard AI cache folders found on this Mac."
                return
            }
            struct ScanReq: Encodable, Sendable { let dataDir: String; let dirs: [String] }
            invokeShareFFI("models.cross_seed_scan", params: ScanReq(dataDir: Launch.layout.support.path, dirs: dirs)) { (res: Result<CrossSeedScanResultDTO, Error>) in
                guard seq == crossSeedScanSeq else { return }
                crossSeedScanning = false
                switch res {
                case .success(let out): crossSeedScanResult = out
                case .failure(let err): crossSeedError = SwarmClientLogic.friendlyError(err.localizedDescription)
                }
            }
        }
    }

    private func ingestCrossSeed(_ match: CrossSeedRepoMatchDTO) {
        crossSeedIngestingV2.insert(match.infohashV2); crossSeedError = nil
        struct Req: Encodable, Sendable { let dataDir, infohashV2: String; let matchedFiles: [CrossSeedMatchedFileDTO] }
        invokeShareFFI("models.cross_seed_ingest", params: Req(dataDir: Launch.layout.support.path, infohashV2: match.infohashV2, matchedFiles: match.matchedFiles)) { (res: Result<CrossSeedIngestDTO, Error>) in
            crossSeedIngestingV2.remove(match.infohashV2)
            switch res {
            case .success(let out): actionMessage = "Added \(out.repoId) zero-copy (\(out.cowClones) APFS clones)."; loadStatus()
            case .failure(let err): crossSeedError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func stopTransfer(id: String?) {
        if let id { stoppingIDs.insert(id) } else { stoppingAll = true }
        struct Req: Encodable, Sendable { let dataDir: String; let id: String? }
        struct Res: Decodable, Sendable { let stopped: Int }
        invokeShareFFI("models.share_stop", params: Req(dataDir: Launch.layout.support.path, id: id)) { (res: Result<Res, Error>) in
            if let id { stoppingIDs.remove(id) } else { stoppingAll = false }
            if case .success(let r) = res, r.stopped > 0 { actionMessage = "Stopped \(r.stopped.formatted()) \(pluralWord(r.stopped, "transfer", "transfers"))." }
            else if case .failure(let err) = res { actionError = SwarmClientLogic.friendlyError(err.localizedDescription) }
            loadStatus()
        }
    }

    private func resolveProposal(id: String, status newStatus: String) {
        struct Req: Encodable, Sendable { let dataDir, proposalId, status: String }
        struct Res: Decodable, Sendable { let updated: Bool }
        invokeShareFFI("models.share_resolve_proposal", params: Req(dataDir: Launch.layout.support.path, proposalId: id, status: newStatus)) { (_: Result<Res, Error>) in
            loadStatus()
        }
    }

    private func runOfflineInspect() {
        let trimmed = inspectInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        inspectSeq += 1; let seq = inspectSeq
        inspectError = nil
        inspectResult = nil
        sha256FindResult = nil
        nostrFaceShaHits = []
        serverlessResult = nil
        lastServerlessRawJson = ""
        if trimmed.hasPrefix("{") {
            struct Req: Encodable, Sendable { let payloadJson: String }
            invokeShareFFI("models.openface_verify_serverless", params: Req(payloadJson: trimmed)) { (res: Result<ServerlessVerifyDTO, Error>) in
                guard seq == inspectSeq else { return }
                switch res {
                case .success(let v):
                    serverlessResult = v
                    lastServerlessRawJson = trimmed
                case .failure(let err): inspectError = SwarmClientLogic.friendlyError(err.localizedDescription)
                }
            }
            return
        }
        if trimmed.count == 64 && trimmed.allSatisfy(\.isHexDigit) {
            runSha256Lookup(sha256: trimmed.lowercased(), includePirateface: false)
            return
        }
        struct Req: Encodable, Sendable { let input: String }
        invokeShareFFI("models.inspect_local_torrent", params: Req(input: trimmed)) { (res: Result<LocalTorrentInspectDTO, Error>) in
            guard seq == inspectSeq else { return }
            switch res {
            case .success(let v): inspectResult = v
            case .failure(let err): inspectError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }

    private func runSha256Lookup(sha256: String, includePirateface: Bool) {
        inspectSeq += 1; let seq = inspectSeq
        sha256OnlineLoading = includePirateface; lastInspectedSha256 = sha256
        struct Req: Encodable, Sendable {
            let dataDir, sha256: String
            let includePirateface: Bool
            let torSocksProxy: String?
            let viaTor: Bool
            let securityProfile: String
            let offlineSessionEnforced: Bool
        }
        let req = Req(dataDir: Launch.layout.support.path, sha256: sha256, includePirateface: includePirateface, torSocksProxy: includePirateface ? effectiveTorProxy : nil, viaTor: includePirateface && posture.effectiveControlPlaneTor, securityProfile: settings.securityProfile.rawValue, offlineSessionEnforced: settings.offlineSessionEnforced)
        invokeShareFFI("models.openface_find_sha256", params: req) { (res: Result<Sha256FindResponseDTO, Error>) in
            guard seq == inspectSeq else { return }
            sha256OnlineLoading = false
            switch res {
            case .success(let v): sha256FindResult = v
            case .failure(let err): inspectError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
        struct NfShaReq: Encodable, Sendable { let dataDir, sha256: String }
        invokeShareFFI("models.nostrface_find_sha256", params: NfShaReq(dataDir: Launch.layout.support.path, sha256: sha256)) {
            (res: Result<[NostrFaceCatalogDTO.Entry], Error>) in
            guard seq == inspectSeq else { return }
            if case .success(let hits) = res { nostrFaceShaHits = hits }
        }
    }

    private func pickPackFolder() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        if panel.runModal() == .OK, let url = panel.url {
            packFolder = url.path
            if packRepoId.isEmpty { packRepoId = "local/\(url.lastPathComponent)" }
        }
    }

    private func runPackLocalDir() {
        guard !packing else { return }
        let dir = packFolder.trimmingCharacters(in: .whitespacesAndNewlines)
        let repo = packRepoId.trimmingCharacters(in: .whitespacesAndNewlines)
        let rev = packRevision.trimmingCharacters(in: .whitespacesAndNewlines)
        let safeRev = (rev.count == 40 && rev.allSatisfy(\.isHexDigit)) ? rev.lowercased() : String(repeating: "0", count: 40)
        packing = true
        packError = nil
        packMessage = nil
        struct Req: Encodable, Sendable { let dataDir, sourceDir, repoId, revisionSha, licenseSpdx: String }
        invokeShareFFI("models.share_pack_local_dir", params: Req(dataDir: Launch.layout.support.path, sourceDir: dir, repoId: repo, revisionSha: safeRev, licenseSpdx: packLicense)) { (res: Result<ModelShareStatusDTO.Install, Error>) in
            packing = false
            switch res {
            case .success(let inst):
                packMessage = "Packed \(inst.repoId ?? inst.installId) (\(ByteCountFormatter.string(fromByteCount: Int64(inst.totalBytes), countStyle: .file))). Ready to seed in Library & Seeding."
                loadStatus()
            case .failure(let err): packError = SwarmClientLogic.friendlyError(err.localizedDescription)
            }
        }
    }
}

private extension SwarmDiskCheckResult {
    var isInsufficient: Bool {
        if case .insufficient = self { return true }
        return false
    }
}
