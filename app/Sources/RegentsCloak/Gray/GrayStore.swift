import CloakChat
import CloakControl
import CloakFFI
import Foundation
import Observation

struct GrayConfigDTO: Decodable, Equatable, Sendable {
    let routingMode: String
    let trustedHosts: Bool
    let excludeRelayChanges: Bool
    let viaTor: Bool
    let pinRef: String?
    let selectedModel: String?
}

struct GrayModelPricingDTO: Decodable, Equatable, Sendable {
    let inputMicrousdPerMillion: UInt64?
    let outputMicrousdPerMillion: UInt64?
    let cacheReadMicrousdPerMillion: UInt64?
    let cacheWriteMicrousdPerMillion: UInt64?
    let maxInputMicrousdPerMillion: UInt64?
    let maxOutputMicrousdPerMillion: UInt64?
}

struct GrayProviderOfferDTO: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let supplier: String
    let supplierLabel: String
    let protocolName: String
    let confidential: Bool
    let verificationStatus: String
    let compatibilityStatus: String
    let pricing: GrayModelPricingDTO

    enum CodingKeys: String, CodingKey {
        case id, supplier, supplierLabel, confidential, verificationStatus, compatibilityStatus, pricing
        case protocolName = "protocol"
    }
}

struct GrayCatalogModelDTO: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let displayName: String
    let ownedBy: String
    let available: Bool
    let modelChecked: Bool
    let providerCount: UInt32
    let protocols: [String]
    let contextLength: UInt64?
    let maxCompletionTokens: UInt64?
    let pricing: GrayModelPricingDTO
    let providers: [GrayProviderOfferDTO]
}

struct GrayIncidentSummaryDTO: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let title: String
    let status: String
    let updatedAt: String?
}

struct GrayDisclosureFactsDTO: Decodable, Equatable, Sendable {
    let gatewayTeeBoundary: String
    let modelHostBoundary: String
    let receiptVerificationNote: String
    let megaethSettlementNote: String
    let providerEconomicsNote: String
    let providerHoldbackAndChecksNote: String
}

struct GrayCatalogSnapshotDTO: Decodable, Equatable, Sendable {
    let models: [GrayCatalogModelDTO]
    let incidents: [GrayIncidentSummaryDTO]
    let disclosures: GrayDisclosureFactsDTO
    let rateLimitRetryAfterSecs: UInt64?
    let warnings: [String]
    let fetchedAt: String
}

struct GrayKeyStatusDTO: Decodable, Equatable, Sendable {
    let name: String
    let balanceMicroUsd: UInt64?
    let limitRemainingMicroUsd: UInt64?
    let limitResetUnix: UInt64?
    let trustedHostsOnly: Bool
    let allowedModels: [String]
    let fetchedAt: String
}

struct GrayClauseCheckDTO: Decodable, Equatable, Identifiable, Sendable {
    let clause: String
    let passed: Bool
    let level: String
    let message: String
    var id: String { "\(clause)-\(level)-\(message)" }
}

struct GrayValidationReportDTO: Decodable, Equatable, Sendable {
    let readyToConnect: Bool
    let isBedrock: Bool
    let derivedRequestPath: String?
    let derivedModelsListUrl: String?
    let checks: [GrayClauseCheckDTO]
    let blockingIssues: [String]
    let advisories: [String]
}

struct GrayProbeResultDTO: Decodable, Equatable, Sendable {
    let urlProbed: String
    let httpStatus: UInt16
    let latencyMs: UInt64
    let redirectFree: Bool
    let modelsDiscovered: Int
    let sampleModels: [String]
    let summary: String
}

struct GrayMatchedRouteDTO: Decodable, Equatable, Identifiable, Sendable {
    let modelId: String
    let providerRef: String
    let supplierRef: String
    let supplierLabel: String
    let protocolName: String
    let verificationStatus: String
    let confidential: Bool
    let testModelPin: String
    let testRoutingHeader: String
    var id: String { "\(modelId)-\(providerRef)" }

    enum CodingKeys: String, CodingKey {
        case modelId, providerRef, supplierRef, supplierLabel, verificationStatus
        case confidential, testModelPin, testRoutingHeader
        case protocolName = "protocol"
    }
}

struct GrayFindRoutesDTO: Decodable, Equatable, Sendable {
    let cached: Bool
    let fetchedAt: String?
    let routes: [GrayMatchedRouteDTO]
}

struct GrayHarnessRecipeDTO: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let label: String
    let snippet: String
    let note: String
}

struct GrayRoutePlanDTO: Decodable, Equatable, Sendable {
    let route: String
    let modelId: String
    let cloakBaseUrl: String
    let routingHeaderJson: String
    let allowedByPosture: Bool
    let blockReason: String?
    let apiKeyConfigured: Bool
    let privacyShieldEnabled: Bool?
    let torRequested: Bool
    let torRunning: Bool
    let envSnippet: String
    let laneVerifySnippet: String
    let recipes: [GrayHarnessRecipeDTO]
}

struct GrayReadinessDTO: Decodable, Equatable, Sendable {
    let allowedByPosture: Bool
    let reason: String?
    let securityProfile: String
    let offlineSessionEnforced: Bool
    let viaTor: Bool
    let torRunning: Bool
    let hasApiKey: Bool
}

struct GrayStatusSnapshotDTO: Decodable, Equatable, Sendable {
    let config: GrayConfigDTO
    let catalog: GrayCatalogSnapshotDTO?
    let disclosures: GrayDisclosureFactsDTO
    let defaultModel: String
    let routePlan: GrayRoutePlanDTO
    let readiness: GrayReadinessDTO
    let mcpToolCount: Int
}

struct GrayValidationDraft: Sendable {
    var baseUrl = ""
    var protocolId = "open_ai_chat"
    var authHeader = "authorization"
    var customModelPath = ""
    var bedrockProfileArn = ""
}

@MainActor
@Observable
final class GrayStore {
    static let shared = GrayStore()

    private(set) var snapshot: GrayStatusSnapshotDTO?
    private(set) var catalog: GrayCatalogSnapshotDTO?
    private(set) var keyStatus: GrayKeyStatusDTO?
    private(set) var validation: GrayValidationReportDTO?
    private(set) var probeResult: GrayProbeResultDTO?
    private(set) var matchedRoutes: [GrayMatchedRouteDTO] = []
    private(set) var hasKey: Bool?
    private(set) var busyOp: String?
    private(set) var statusBanner: String?
    private(set) var errorMessage: String?

    private var statusGen: UInt64 = 0
    private var balanceGen: UInt64 = 0
    private var catalogGen: UInt64 = 0
    private var saveGen: UInt64 = 0
    private var validateGen: UInt64 = 0
    private var probeGen: UInt64 = 0
    private var routeGen: UInt64 = 0

    private var dataDir: String { Launch.layout.support.path }

    func invalidatePending(clearTransient: Bool) {
        statusGen &+= 1
        balanceGen &+= 1
        catalogGen &+= 1
        saveGen &+= 1
        validateGen &+= 1
        probeGen &+= 1
        routeGen &+= 1
        busyOp = nil
        if clearTransient {
            probeResult = nil
            errorMessage = nil
            statusBanner = nil
        }
    }

    /// Unconditionally discards in-flight ops and transient account/probe results on posture downgrade or lock.
    func clearSensitiveState() {
        invalidatePending(clearTransient: true)
        keyStatus = nil
        matchedRoutes = []
        hasKey = nil
    }

    func setValidationError(_ message: String) {
        errorMessage = message
        statusBanner = nil
    }

    private func cleanProxy(_ raw: String?) -> String? {
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? nil : trimmed
    }

    static func syncViaTor(_ viaTor: Bool) {
        let dir = Launch.layout.support.path
        Task.detached(priority: .utility) {
            struct Params: Encodable, Sendable {
                let dataDir: String
                let viaTor: Bool
            }
            let _: GrayConfigDTO? = try? await CloakFFI.invokeDetached(
                "gray.save_config",
                params: Params(dataDir: dir, viaTor: viaTor)
            )
        }
    }

    /// Overflow-free exact floor(buyer / 1.05) matching Rust `max_supplier_microusd_per_million`.
    static func maxSupplierMicroUSD(_ buyer: UInt64) -> UInt64 {
        if buyer <= UInt64.max / 100 {
            return (buyer * 100) / 105
        }
        return (buyer / 105) * 100 + ((buyer % 105) * 100) / 105
    }

    static func formatMicroUSD(_ micro: UInt64) -> String {
        let whole = micro / 1_000_000
        let frac = micro % 1_000_000
        if frac == 0 {
            return "$\(whole).00"
        }
        let two = (frac / 10_000)
        if frac % 10_000 == 0 {
            return String(format: "$%llu.%02llu", whole, two)
        }
        let trimmed = String(format: "%06llu", frac).replacingOccurrences(
            of: "0+$",
            with: "",
            options: .regularExpression
        )
        return "$\(whole).\(trimmed)"
    }

    static func isValidHexRef(_ raw: String) -> Bool {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.count == 64 && t.unicodeScalars.allSatisfy { s in
            (48...57).contains(s.value)
                || (65...70).contains(s.value)
                || (97...102).contains(s.value)
        }
    }

    func refreshStatus(settings: AppSettings, torSocket: String?, doorPort: UInt16) async {
        statusGen &+= 1
        let gen = statusGen
        let keyPresent = (try? await ProviderKeychain.gray.has()) ?? false
        guard gen == statusGen else { return }
        hasKey = keyPresent
        let proxy = cleanProxy(torSocket)
        struct Params: Encodable, Sendable {
            let dataDir: String
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let hasApiKey: Bool
            let torRunning: Bool
            let torSocksProxy: String?
            let doorPort: UInt16
            let privacyShieldEnabled: Bool
            let modelId: String?
        }
        let chosen = settings.compatModel(for: .gray).trimmingCharacters(in: .whitespacesAndNewlines)
        let params = Params(
            dataDir: dataDir,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            hasApiKey: keyPresent,
            torRunning: proxy != nil,
            torSocksProxy: proxy,
            doorPort: doorPort,
            privacyShieldEnabled: settings.doorBlockSecrets || settings.doorMaskEntities,
            modelId: chosen.isEmpty ? nil : chosen
        )
        do {
            let next: GrayStatusSnapshotDTO = try await CloakFFI.invokeDetached(
                "gray.status",
                params: params
            )
            guard gen == statusGen else { return }
            snapshot = next
            catalog = next.catalog
            errorMessage = nil
        } catch {
            guard gen == statusGen else { return }
            errorMessage = error.localizedDescription
        }
    }

    func saveConfig(
        settings: AppSettings,
        routingMode: String? = nil,
        trustedHosts: Bool? = nil,
        excludeRelayChanges: Bool? = nil,
        viaTor: Bool? = nil,
        pinRef: String? = nil,
        selectedModel: String? = nil,
        torSocket: String?,
        doorPort: UInt16,
        banner: String
    ) async {
        saveGen &+= 1
        let gen = saveGen
        busyOp = "save"
        errorMessage = nil
        struct Params: Encodable, Sendable {
            let dataDir: String
            let routingMode: String?
            let trustedHosts: Bool?
            let excludeRelayChanges: Bool?
            let viaTor: Bool?
            let pinRef: String?
            let selectedModel: String?
        }
        let params = Params(
            dataDir: dataDir,
            routingMode: routingMode,
            trustedHosts: trustedHosts,
            excludeRelayChanges: excludeRelayChanges,
            viaTor: viaTor,
            pinRef: pinRef,
            selectedModel: selectedModel
        )
        do {
            let updated: GrayConfigDTO = try await CloakFFI.invokeDetached(
                "gray.save_config",
                params: params
            )
            guard gen == saveGen else { return }
            settings.grayRoutingMode = updated.routingMode
            settings.grayTrustedHosts = updated.trustedHosts
            settings.grayExcludeRelayChanges = updated.excludeRelayChanges
            settings.grayViaTor = updated.viaTor
            settings.grayPinRef = updated.pinRef ?? ""
            if let model = updated.selectedModel, !model.isEmpty {
                settings.setCompatModel(model, for: .gray)
            }
            statusBanner = banner
            await refreshStatus(settings: settings, torSocket: torSocket, doorPort: doorPort)
        } catch {
            guard gen == saveGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == saveGen {
            busyOp = nil
        }
    }

    func checkBalance(settings: AppSettings, torSocket: String?) async {
        balanceGen &+= 1
        let gen = balanceGen
        busyOp = "balance"
        errorMessage = nil
        statusBanner = nil
        let rawKey: String
        do {
            rawKey = try await Task.detached(priority: .userInitiated) {
                try ProviderKeychain.gray.key()
            }.value.trimmingCharacters(in: .whitespacesAndNewlines)
        } catch {
            guard gen == balanceGen else { return }
            busyOp = nil
            errorMessage = "Save your Gray.ai API key (gray_key_...) first."
            return
        }
        guard gen == balanceGen else { return }
        if rawKey.isEmpty {
            busyOp = nil
            errorMessage = "Save your Gray.ai API key (gray_key_...) first."
            return
        }
        struct Params: Encodable, Sendable {
            let dataDir: String
            let apiKey: String
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let viaTor: Bool
            let torSocksProxy: String?
        }
        let params = Params(
            dataDir: dataDir,
            apiKey: rawKey,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            viaTor: settings.grayViaTor,
            torSocksProxy: cleanProxy(torSocket)
        )
        do {
            let status: GrayKeyStatusDTO = try await CloakFFI.invokeDetached(
                "gray.check_balance",
                params: params
            )
            guard gen == balanceGen else { return }
            keyStatus = status
            hasKey = true
            let balText = status.balanceMicroUsd.map(Self.formatMicroUSD) ?? "unknown"
            statusBanner = "Checked /v1/key (\(status.name)): balance \(balText) gCREDIT."
        } catch {
            guard gen == balanceGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == balanceGen {
            busyOp = nil
        }
    }

    func refreshCatalog(settings: AppSettings, torSocket: String?, doorPort: UInt16) async {
        catalogGen &+= 1
        let gen = catalogGen
        busyOp = "catalog"
        errorMessage = nil
        statusBanner = nil
        struct Params: Encodable, Sendable {
            let dataDir: String
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let viaTor: Bool
            let torSocksProxy: String?
        }
        let params = Params(
            dataDir: dataDir,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            viaTor: settings.grayViaTor,
            torSocksProxy: cleanProxy(torSocket)
        )
        do {
            let snap: GrayCatalogSnapshotDTO = try await CloakFFI.invokeDetached(
                "gray.refresh_catalog",
                params: params
            )
            guard gen == catalogGen else { return }
            catalog = snap
            statusBanner = "Loaded \(snap.models.count) models and \(snap.incidents.count) incidents."
            await refreshStatus(settings: settings, torSocket: torSocket, doorPort: doorPort)
        } catch {
            guard gen == catalogGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == catalogGen {
            busyOp = nil
        }
    }

    func validateV29(_ draft: GrayValidationDraft, probeKey: String) async {
        validateGen &+= 1
        let gen = validateGen
        busyOp = "validate"
        errorMessage = nil
        let trimmedKey = probeKey.trimmingCharacters(in: .whitespacesAndNewlines)
        struct Params: Encodable, Sendable {
            let baseUrl: String
            let protocolName: String
            let authHeader: String
            let customModelPath: String?
            let bedrockProfileArn: String?
            let keyByteLen: Int?
            let keyHasControlChars: Bool
            let keyStartsWithBedrockShortTerm: Bool

            enum CodingKeys: String, CodingKey {
                case baseUrl, authHeader, customModelPath, bedrockProfileArn
                case keyByteLen, keyHasControlChars, keyStartsWithBedrockShortTerm
                case protocolName = "protocol"
            }
        }
        let custom = draft.customModelPath.trimmingCharacters(in: .whitespacesAndNewlines)
        let arn = draft.bedrockProfileArn.trimmingCharacters(in: .whitespacesAndNewlines)
        let params = Params(
            baseUrl: draft.baseUrl,
            protocolName: draft.protocolId,
            authHeader: draft.authHeader,
            customModelPath: custom.isEmpty ? nil : custom,
            bedrockProfileArn: arn.isEmpty ? nil : arn,
            keyByteLen: trimmedKey.isEmpty ? nil : trimmedKey.utf8.count,
            keyHasControlChars: trimmedKey.unicodeScalars.contains {
                CharacterSet.controlCharacters.contains($0)
            },
            keyStartsWithBedrockShortTerm: trimmedKey.hasPrefix("bedrock-api-key-")
        )
        do {
            let report: GrayValidationReportDTO = try await CloakFFI.invokeDetached(
                "gray.validate_v29",
                params: params
            )
            guard gen == validateGen else { return }
            validation = report
            probeResult = nil
            statusBanner = report.readyToConnect
                ? "Standard v2.9 offline checks passed."
                : "\(report.blockingIssues.count) blocking check(s) found."
        } catch {
            guard gen == validateGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == validateGen {
            busyOp = nil
        }
    }

    func probeEndpoint(
        _ draft: GrayValidationDraft,
        probeKey: String,
        settings: AppSettings,
        torSocket: String?
    ) async {
        probeGen &+= 1
        let gen = probeGen
        busyOp = "probe"
        errorMessage = nil
        statusBanner = nil
        struct Params: Encodable, Sendable {
            let dataDir: String
            let baseUrl: String
            let protocolName: String
            let authHeader: String
            let customModelPath: String?
            let bedrockProfileArn: String?
            let apiKey: String?
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let viaTor: Bool
            let torSocksProxy: String?

            enum CodingKeys: String, CodingKey {
                case dataDir, baseUrl, authHeader, customModelPath, bedrockProfileArn
                case apiKey, securityProfile, offlineSessionEnforced, viaTor, torSocksProxy
                case protocolName = "protocol"
            }
        }
        let custom = draft.customModelPath.trimmingCharacters(in: .whitespacesAndNewlines)
        let arn = draft.bedrockProfileArn.trimmingCharacters(in: .whitespacesAndNewlines)
        let key = probeKey.trimmingCharacters(in: .whitespacesAndNewlines)
        let params = Params(
            dataDir: dataDir,
            baseUrl: draft.baseUrl,
            protocolName: draft.protocolId,
            authHeader: draft.authHeader,
            customModelPath: custom.isEmpty ? nil : custom,
            bedrockProfileArn: arn.isEmpty ? nil : arn,
            apiKey: key.isEmpty ? nil : key,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offlineSessionEnforced: settings.offlineSessionEnforced,
            viaTor: settings.grayViaTor,
            torSocksProxy: cleanProxy(torSocket)
        )
        do {
            let res: GrayProbeResultDTO = try await CloakFFI.invokeDetached(
                "gray.probe_endpoint",
                params: params
            )
            guard gen == probeGen else { return }
            probeResult = res
            statusBanner = res.summary
        } catch {
            guard gen == probeGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == probeGen {
            busyOp = nil
        }
    }

    func findSelfRoutes(refHex: String) async {
        routeGen &+= 1
        let gen = routeGen
        busyOp = "routes"
        errorMessage = nil
        struct Params: Encodable, Sendable {
            let dataDir: String
            let refHex: String
        }
        do {
            let res: GrayFindRoutesDTO = try await CloakFFI.invokeDetached(
                "gray.find_routes",
                params: Params(dataDir: dataDir, refHex: refHex)
            )
            guard gen == routeGen else { return }
            matchedRoutes = res.routes
            statusBanner = res.cached
                ? "Found \(res.routes.count) matching route(s)."
                : "Refresh the live catalog first to inspect routes."
        } catch {
            guard gen == routeGen else { return }
            errorMessage = error.localizedDescription
        }
        if gen == routeGen {
            busyOp = nil
        }
    }
}
