import CloakChat
import CloakControl
import CloakFFI
import Foundation
import Observation
import Security

struct BlackthornVerifyCheckDTO: Decodable, Equatable, Identifiable, Sendable {
    let name: String
    let ok: Bool
    let detail: String
    var id: String { "\(name)-\(detail)" }
}

struct BlackthornPolicySummaryDTO: Decodable, Equatable, Sendable {
    let policySha256: String
    let gpuRootSha384: String
    let secretLabel: String?
    let requiresMeasurements: Bool
    let pinnedProgramWrites: Int
    let pinnedLaunchWrites: Int
    let modelWeightsSha256: String?
    let memoryRegionCount: Int
}

struct BlackthornAttestationBundleDTO: Decodable, Equatable, Sendable {
    let verified: Bool
    let verifiedAt: String
    let host: String
    let viaTor: Bool
    let cpuTeeInTrustChain: Bool
    let trustModelSummary: String
    let policy: BlackthornPolicySummaryDTO
    let transparencyLogged: Bool
    let transparencyReleaseDate: String?
    let transparencySourceRevision: String?
    let transparencyModelName: String?
    let rekorLogIndex: Int64?
    let rekorIntegratedTime: Int64?
    let sigstoreVerified: Bool?
    let sigstoreSigner: String?
    let mpcPartyCount: Int
    let mpcRosterMatchesPinned: Bool
    let checks: [BlackthornVerifyCheckDTO]
    let cliChecks: [BlackthornVerifyCheckDTO]
    let cliGpuDevice: String?
    let cliDriverVersion: String?
    let cliVbiosVersion: String?
    let summary: String

    var isSigstoreVerified: Bool { sigstoreVerified ?? false }
}

struct BlackthornModelSpecDTO: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let displayName: String
    let mode: String?
    let weightsSha256: String
    let contextTokens: UInt64
    let maxOutputTokens: UInt64
    let defaultTemperature: String
    let hardware: String
    let huggingfaceUrl: String?
    let textOnly: Bool
    let supportsTools: Bool
    let supportsStreaming: Bool
    let supportsPrefixCache: Bool
}

struct BlackthornGatewayAttestationDTO: Decodable, Equatable, Sendable {
    let reachable: Bool
    let nonceMatched: Bool
    let platform: String
    let product: String?
    let tlsSpkiSha256: String
    let signerEd25519Pubkey: String
    let issuedAt: String?
    let checkedAt: String
    let viaTor: Bool
    let cvmModels: [String]
    let summary: String
}

struct BlackthornReceiptDTO: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let timestamp: String
    let model: String
    let promptTokens: UInt64
    let cachedPromptTokens: UInt64
    let completionTokens: UInt64
    let estimatedMicroUsd: UInt64
    let policySha256: String?
    let weightsSha256: String?
    let gpuHardware: String
    let mpcPartyCount: Int
    let verified: Bool
}

struct BlackthornConfigDTO: Decodable, Equatable, Sendable {
    let connectionMode: String?
    let bridgePort: Int
    let attestationHost: String
    let selectedModelId: String
    let viaTorAttestation: Bool
    let requireVerifiedAttestation: Bool
    let dailySpendCapMicroUsd: UInt64
    let perRequestCapMicroUsd: UInt64

    var effectiveMode: String { connectionMode == "localBridge" ? "localBridge" : "directCvm" }
}

struct BlackthornPersistedStateDTO: Decodable, Equatable, Sendable {
    let revision: UInt64
    let config: BlackthornConfigDTO
    let lastAttestation: BlackthornAttestationBundleDTO?
    let lastCvmAttestation: BlackthornGatewayAttestationDTO?
    let lastCvmModels: [String]?
    let lastBridgeModels: [String]
    let lastBridgeCheckedAt: String?
    let receipts: [BlackthornReceiptDTO]
}

struct BlackthornSpendSummaryDTO: Decodable, Equatable, Sendable {
    let utcDay: String
    let settledTodayMicroUsd: UInt64
    let dailyCapMicroUsd: UInt64
    let remainingTodayMicroUsd: UInt64?
    let totalRequests: UInt64
    let totalCachedTokens: UInt64
}

struct BlackthornCliInfoDTO: Decodable, Equatable, Sendable {
    let installed: Bool
    let path: String?
    let version: String?
    let supportsFullAttestation: Bool
    let platformNote: String

    var displayVersion: String {
        guard let version, !version.isEmpty else { return "Blackthorn CLI" }
        return version.lowercased().hasPrefix("blackthorn") ? version : "blackthorn \(version)"
    }
}

struct BlackthornBridgeProbeDTO: Decodable, Equatable, Sendable {
    let reachable: Bool
    let baseUrl: String
    let models: [String]
    let checkedAt: String
    let detail: String
}

struct BlackthornBridgeStatusDTO: Decodable, Equatable, Sendable {
    let running: Bool
    let managed: Bool
    let port: Int
    let pid: UInt32?
    let liveModels: [String]
    let lastError: String?
}

struct BlackthornStatusSnapshotDTO: Decodable, Equatable, Sendable {
    let state: BlackthornPersistedStateDTO
    let spend: BlackthornSpendSummaryDTO
    let cli: BlackthornCliInfoDTO
    let bridge: BlackthornBridgeStatusDTO?
    let nativeCliSupported: Bool?
    let knownModels: [BlackthornModelSpecDTO]
}

@MainActor
@Observable
final class BlackthornStore {
    static let shared = BlackthornStore()

    private(set) var snapshot: BlackthornStatusSnapshotDTO?
    private(set) var bridgeProbe: BlackthornBridgeProbeDTO?
    private(set) var hasKey: Bool?
    private(set) var busyOp: String?
    private(set) var statusBanner: String?
    private(set) var errorMessage: String?

    private var statusGen: UInt64 = 0
    private var verifyGen: UInt64 = 0
    private var probeGen: UInt64 = 0
    private var saveGen: UInt64 = 0
    private var installGen: UInt64 = 0
    private var bridgeGen: UInt64 = 0
    private var pendingStart: Task<BlackthornBridgeStatusDTO, Error>?
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private var breakUIFixtureActive = false
    #endif

    private var dataDir: String { Launch.layout.support.path }

    func invalidatePending(clearTransient: Bool) {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if breakUIFixtureActive { return }
        #endif
        statusGen &+= 1
        verifyGen &+= 1
        probeGen &+= 1
        saveGen &+= 1
        installGen &+= 1
        bridgeGen &+= 1
        busyOp = nil
        if clearTransient {
            bridgeProbe = nil
            errorMessage = nil
            statusBanner = nil
        }
    }

    func setValidationError(_ message: String) {
        errorMessage = message
        statusBanner = nil
    }

    func dismissBanner() {
        statusBanner = nil
    }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    func applyBreakUIFixture(
        snapshot: BlackthornStatusSnapshotDTO?,
        bridgeProbe: BlackthornBridgeProbeDTO? = nil,
        hasKey: Bool? = true,
        statusBanner: String? = nil,
        errorMessage: String? = nil,
        active: Bool = true
    ) {
        self.breakUIFixtureActive = active
        self.snapshot = snapshot
        self.bridgeProbe = bridgeProbe
        self.hasKey = hasKey
        self.busyOp = nil
        self.statusBanner = statusBanner
        self.errorMessage = errorMessage
    }
    #endif

    func refreshStatus(settings: AppSettings, torRunning: Bool) async {
        statusGen &+= 1
        let gen = statusGen
        let keyPresent = (try? await ProviderKeychain.blackthorn.has()) ?? false
        guard gen == statusGen else { return }
        hasKey = keyPresent
        struct Params: Encodable, Sendable {
            let dataDir: String
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let hasApiKey: Bool
            let torRunning: Bool
        }
        let params = Params(
            dataDir: dataDir,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            hasApiKey: keyPresent,
            torRunning: torRunning
        )
        do {
            let next: BlackthornStatusSnapshotDTO = try await CloakFFI.invokeDetached(
                "blackthorn.status",
                params: params
            )
            guard gen == statusGen else { return }
            snapshot = next
            errorMessage = nil
        } catch {
            guard gen == statusGen else { return }
            errorMessage = error.localizedDescription
        }
    }

    private struct RemoteParams: Encodable, Sendable {
        let dataDir: String
        let securityProfile: String
        let offlineSessionEnforced: Bool
        let viaTor: Bool
        let torSocksProxy: String?
        let includeCliVerify: Bool?
    }

    private func remoteParams(settings: AppSettings, torSocket: String?, includeCliVerify: Bool? = nil) -> RemoteParams {
        let proxy = torSocket
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { $0.isEmpty ? nil : $0 }
        return RemoteParams(
            dataDir: dataDir,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            viaTor: settings.blackthornTor,
            torSocksProxy: proxy,
            includeCliVerify: includeCliVerify
        )
    }

    private func runRemoteOp<R: Decodable & Sendable>(
        _ ffiOp: String,
        busy: String,
        gen keyPath: ReferenceWritableKeyPath<BlackthornStore, UInt64>,
        settings: AppSettings,
        torSocket: String?,
        includeCliVerify: Bool? = nil,
        banner: (R) -> String
    ) async {
        self[keyPath: keyPath] &+= 1
        let gen = self[keyPath: keyPath]
        busyOp = busy
        errorMessage = nil
        statusBanner = nil
        let params = remoteParams(settings: settings, torSocket: torSocket, includeCliVerify: includeCliVerify)
        do {
            let result: R = try await CloakFFI.invokeDetached(ffiOp, params: params)
            guard gen == self[keyPath: keyPath] else { return }
            statusBanner = banner(result)
            await refreshStatus(settings: settings, torRunning: params.torSocksProxy != nil)
        } catch {
            guard gen == self[keyPath: keyPath] else { return }
            errorMessage = error.localizedDescription
        }
        if gen == self[keyPath: keyPath] { busyOp = nil }
    }

    func installCLI(settings: AppSettings, torSocket: String?) async {
        await runRemoteOp(
            "blackthorn.install_cli", busy: "install", gen: \.installGen,
            settings: settings, torSocket: torSocket
        ) { (cli: BlackthornCliInfoDTO) in "Installed \(cli.displayVersion)." }
    }

    func verifyLiveAttestation(settings: AppSettings, torSocket: String?) async {
        await runRemoteOp(
            "blackthorn.verify_live", busy: "verify", gen: \.verifyGen,
            settings: settings, torSocket: torSocket, includeCliVerify: !settings.blackthornTor
        ) { (bundle: BlackthornAttestationBundleDTO) in bundle.summary }
    }

    private struct BridgeParams: Encodable, Sendable {
        let dataDir: String
        let securityProfile: String
        let offlineSessionEnforced: Bool
        let bridgePort: Int
        let apiKey: String?
    }

    private func bridgeParams(settings: AppSettings, apiKey: String? = nil) -> BridgeParams {
        BridgeParams(
            dataDir: dataDir,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            bridgePort: settings.blackthornPort,
            apiKey: apiKey
        )
    }

    func startBridge(settings: AppSettings, torRunning: Bool) async {
        bridgeGen &+= 1
        let gen = bridgeGen
        busyOp = "bridge"
        errorMessage = nil
        statusBanner = nil
        let start = Task<BlackthornBridgeStatusDTO, Error> {
            let key = try await Task.detached { () throws -> String? in
                do throws(Keychain.Failure) {
                    return try ProviderKeychain.blackthorn.key()
                } catch {
                    if error.status == errSecItemNotFound { return nil }
                    throw error
                }
            }.value
            guard gen == bridgeGen else { throw CancellationError() }
            let params = bridgeParams(settings: settings, apiKey: key)
            return try await CloakFFI.invokeDetached("blackthorn.start_bridge", params: params)
        }
        pendingStart = start
        defer {
            if pendingStart == start { pendingStart = nil }
            if gen == bridgeGen { busyOp = nil }
        }
        do {
            let status = try await start.value
            guard gen == bridgeGen else { return }
            statusBanner = "Local bridge connected on 127.0.0.1:\(status.port)."
            await refreshStatus(settings: settings, torRunning: torRunning)
        } catch {
            guard gen == bridgeGen else { return }
            errorMessage = error is Keychain.Failure
                ? "Cloak couldn’t read the Blackthorn key. Check Keychain access and try again."
                : error.localizedDescription
        }
    }

    func stopBridge(settings: AppSettings, torRunning: Bool) async {
        await stopManagedBridge(settings: settings, torRunning: torRunning, silent: false)
    }

    func stopBridgeAfterKeyChange(settings: AppSettings, torRunning: Bool) async {
        // The snapshot may predate a launch. The FFI stops only a running child owned by Cloak.
        await stopManagedBridge(settings: settings, torRunning: torRunning, silent: true)
    }

    private func stopManagedBridge(settings: AppSettings, torRunning: Bool, silent: Bool) async {
        bridgeGen &+= 1
        let gen = bridgeGen
        busyOp = silent ? "key" : "bridge"
        errorMessage = nil
        statusBanner = nil
        struct StopResult: Decodable, Sendable {
            let stopped: Bool
        }
        let stopError: String?
        do {
            // Stop first so an in-flight bridge startup cancels immediately via op_gen bump.
            let _: StopResult = try await CloakFFI.invokeDetached("blackthorn.stop_bridge")
            if let pendingStart {
                _ = await pendingStart.result
                let _: StopResult = try await CloakFFI.invokeDetached("blackthorn.stop_bridge")
            }
            stopError = nil
        } catch {
            stopError = error.localizedDescription
        }
        guard gen == bridgeGen else { return }
        if stopError == nil {
            bridgeProbe = nil
            if !silent { statusBanner = "Stopped the local Blackthorn bridge." }
        }
        await refreshStatus(settings: settings, torRunning: torRunning)
        guard gen == bridgeGen else { return }
        if let stopError { errorMessage = stopError }
        busyOp = nil
    }

    func probeDirectCvm(settings: AppSettings, torSocket: String?) async {
        await runRemoteOp(
            "blackthorn.probe_cvm_direct", busy: "cvm", gen: \.probeGen,
            settings: settings, torSocket: torSocket
        ) { (summary: BlackthornGatewayAttestationDTO) in summary.summary }
    }

    func probeLocalBridge(settings: AppSettings, torRunning: Bool) async {
        probeGen &+= 1
        let gen = probeGen
        busyOp = "probe"
        errorMessage = nil
        statusBanner = nil
        let params = bridgeParams(settings: settings)
        do {
            let probe: BlackthornBridgeProbeDTO = try await CloakFFI.invokeDetached(
                "blackthorn.probe_bridge",
                params: params
            )
            guard gen == probeGen else { return }
            bridgeProbe = probe
            statusBanner = probe.detail
            await refreshStatus(settings: settings, torRunning: torRunning)
        } catch {
            guard gen == probeGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == probeGen {
            busyOp = nil
        }
    }

    func saveConfig(
        settings: AppSettings,
        torRunning: Bool,
        connectionMode: String? = nil,
        bridgePort: Int? = nil,
        selectedModelID: String? = nil,
        viaTorAttestation: Bool? = nil,
        requireVerifiedAttestation: Bool? = nil,
        dailySpendCapMicroUSD: UInt64? = nil
    ) async {
        saveGen &+= 1
        let gen = saveGen
        busyOp = "save"
        errorMessage = nil
        struct Params: Encodable, Sendable {
            let dataDir: String
            let connectionMode: String?
            let bridgePort: Int?
            let selectedModelId: String?
            let viaTorAttestation: Bool?
            let requireVerifiedAttestation: Bool?
            let dailySpendCapMicroUsd: UInt64?
        }
        let params = Params(
            dataDir: dataDir,
            connectionMode: connectionMode,
            bridgePort: bridgePort,
            selectedModelId: selectedModelID,
            viaTorAttestation: viaTorAttestation,
            requireVerifiedAttestation: requireVerifiedAttestation,
            dailySpendCapMicroUsd: dailySpendCapMicroUSD
        )
        do {
            let saved: BlackthornPersistedStateDTO = try await CloakFFI.invokeDetached(
                "blackthorn.save_config",
                params: params
            )
            guard gen == saveGen else { return }
            if let connectionMode {
                settings.blackthornConnectionMode = connectionMode
                settings.setCompatModel(saved.config.selectedModelId, for: .blackthorn)
            }
            if let bridgePort {
                if bridgePort != settings.blackthornPort { bridgeProbe = nil }
                settings.blackthornPort = bridgePort
            }
            if let selectedModelID {
                settings.setCompatModel(selectedModelID, for: .blackthorn)
            }
            if let viaTorAttestation {
                settings.blackthornTor = viaTorAttestation
            }
            if let requireVerifiedAttestation {
                settings.blackthornRequireAttestation = requireVerifiedAttestation
            }
            statusBanner = "Saved Arcium Blackthorn settings."
            await refreshStatus(settings: settings, torRunning: torRunning)
        } catch {
            guard gen == saveGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == saveGen {
            busyOp = nil
        }
    }

    func clearReceipts(settings: AppSettings, torRunning: Bool) async {
        saveGen &+= 1
        let gen = saveGen
        busyOp = "clear"
        errorMessage = nil
        do {
            let _: BlackthornPersistedStateDTO = try await CloakFFI.invokeDetached(
                "blackthorn.clear_receipts",
                params: CloakFFIDataDirParams(dataDir: dataDir)
            )
            guard gen == saveGen else { return }
            statusBanner = "Cleared Blackthorn receipt history (daily spend total preserved)."
            await refreshStatus(settings: settings, torRunning: torRunning)
        } catch {
            guard gen == saveGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == saveGen {
            busyOp = nil
        }
    }
}
