import AppKit
import CloakChat
import CloakControl
import CloakFFI
import Foundation
import Observation

struct OrbioAccountKeyInfoDTO: Codable, Equatable, Sendable {
    let balanceUsd: Double?
    let usageUsd: Double?
    let limitUsd: Double?
    let appFeeBps: UInt32?
    let label: String?
    let scopes: [String]
    let checkedAt: String
}

struct OrbioConnectionStatusDTO: Codable, Equatable, Sendable {
    let state: String
    let allowedInCurrentProfile: Bool
    let profileNotice: String?
    let clientId: String
    let grantedScopes: [String]
    let expiresAtUnix: Int64?
    let keyInfo: OrbioAccountKeyInfoDTO?
    let uncertainReason: String?
}

struct OrbioEvidenceScopeDTO: Codable, Equatable, Sendable {
    let provider: String
    let softwareTrust: String
    let keySource: String
    let upstreamEvidence: String
    let composePinned: Bool
    let keyCustodyAppraised: Bool
    let honestyNote: String
}

struct OrbioVerificationReceiptDTO: Codable, Equatable, Identifiable, Sendable {
    let operationId: String
    let receiptId: String?
    let servingProvider: String
    let model: String
    let protocolName: String
    let outcome: String
    let scope: OrbioEvidenceScopeDTO
    let attestationChecks: [String]
    let receiptChecks: [String]
    let promptTokens: UInt64?
    let completionTokens: UInt64?
    let costStatus: String
    let chargeNotice: String?
    let recordedAt: String
    var id: String { operationId }

    private enum CodingKeys: String, CodingKey {
        case operationId, receiptId, servingProvider, model, outcome, scope
        case protocolName = "protocol"
        case attestationChecks, receiptChecks, promptTokens, completionTokens, costStatus, chargeNotice, recordedAt
    }
}

struct OrbioSuiteStatusDTO: Codable, Equatable, Sendable {
    let connection: OrbioConnectionStatusDTO
    let incognitoWorkerReady: Bool
    let incognitoWorkerDetail: String
    let torQualified: Bool
    let recentReceipts: [OrbioVerificationReceiptDTO]
    let unresolvedOperations: Int
}

struct OrbioPendingOAuthDTO: Codable, Equatable, Sendable {
    let state: String
    let redirectUri: String
    let authUrl: String
    let requestedScopes: [String]
    let expiresAtUnix: Int64
}

struct OrbioPrivateModelDTO: Codable, Equatable, Identifiable, Sendable {
    let provider: String
    let id: String
    let name: String
    let contextLength: UInt64?
    let maxOutputTokens: UInt64?
    let inputUsdPerMtok: Double?
    let outputUsdPerMtok: Double?
}

struct OrbioGatewayModelDTO: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let name: String
    let contextLength: UInt64?
    let supportsTools: Bool
    let supportsVision: Bool
    let inputUsdPerMtok: Double?
    let outputUsdPerMtok: Double?
}

struct OrbioPrivateTextResultDTO: Codable, Equatable, Sendable {
    let operationId: String
    let provider: String
    let model: String
    let text: String
    let reasoning: String?
    let receipt: OrbioVerificationReceiptDTO
}

struct OrbioToolSpecDTO: Codable, Equatable, Identifiable, Sendable {
    let name: String
    let description: String
    let category: String
    let requiresSocialScope: Bool
    let requiresPublishConsent: Bool
    let estimatedCostMicroUsd: UInt64?
    var id: String { name }
}

struct OrbioInfraToolSpecDTO: Codable, Equatable, Identifiable, Sendable {
    let name: String
    let description: String
    let mutatesRemoteState: Bool
    let requiresExpiryConsent: Bool
    var id: String { name }
}

@MainActor @Observable
final class OrbioMode {
    var status: OrbioSuiteStatusDTO?
    var privateModels: [OrbioPrivateModelDTO] = []
    var gatewayModels: [OrbioGatewayModelDTO] = []
    var tools: [OrbioToolSpecDTO] = []
    var infraTools: [OrbioInfraToolSpecDTO] = []
    var lastPrivateResult: OrbioPrivateTextResultDTO?
    var lastToolOutput: String?
    var lastInfraOutput: String?
    var doctorSummary: String?
    var busyMessage: String?
    var errorMessage: String?
    var pendingRedirectURL: URL?
    var activeOperationId: String?

    var isConnected: Bool { status?.connection.state == "connected" }
    var isRefreshUncertain: Bool { status?.connection.state == "refreshUncertain" }
    var isRevoked: Bool { status?.connection.state == "revoked" }

    var redirectURI: String {
        if Bundle.main.bundleIdentifier?.lowercased().contains(".dev") == true {
            return "cloak-dev://oauth/orbio/callback"
        }
        return "cloak://oauth/orbio/callback"
    }

    private var dataDirPath: String { Launch.layout.support.path }

    private func profileRaw() -> String {
        AppSettings.standard.securityProfile.rawValue
    }

    private func wantsTor() -> Bool {
        AppSettings.standard.tokenTor
    }

    private func torProxyURL() -> String? {
        guard AppSettings.standard.tokenTor, let sock = Launch.supervisor.torSocket else { return nil }
        if sock.hasPrefix("/") || sock.hasPrefix("socks") || sock.hasPrefix("unix://") { return sock }
        return "socks5h://\(sock)"
    }

    func refreshStatus() {
        struct Req: Encodable { let dataDir, profile: String; let torSocksProxy: String? }
        do {
            status = try CloakFFI.invoke("orbio.status", params: Req(dataDir: dataDirPath, profile: profileRaw(), torSocksProxy: torProxyURL()))
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func startOAuth(extraScopes: [String] = []) {
        errorMessage = nil
        struct Req: Encodable { let dataDir, profile, redirectUri: String; let extraScopes: [String] }
        do {
            let pending: OrbioPendingOAuthDTO = try CloakFFI.invoke(
                "orbio.start_oauth",
                params: Req(dataDir: dataDirPath, profile: profileRaw(), redirectUri: redirectURI, extraScopes: extraScopes)
            )
            if let url = URL(string: pending.authUrl) {
                pendingRedirectURL = url
                NSWorkspace.shared.open(url)
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func handleOAuthCallback(url: URL) {
        guard let comps = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return }
        let items = Dictionary(uniqueKeysWithValues: (comps.queryItems ?? []).map { ($0.name, $0.value ?? "") })
        if let err = items["error"], !err.isEmpty {
            errorMessage = "Orbio sign-in cancelled: \(err)"
            return
        }
        guard let state = items["state"], let code = items["code"], !state.isEmpty, !code.isEmpty else {
            errorMessage = "Orbio OAuth callback missing state or code."
            return
        }
        let iss = items["iss"]
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        busyMessage = "Completing Orbio sign-in…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile, state, code: String; let iss: String?; let viaTor: Bool; let torSocksProxy: String? }
            do {
                let _: OrbioConnectionStatusDTO = try await Task.detached {
                    try CloakFFI.invoke("orbio.complete_oauth", params: Req(dataDir: dataDir, profile: profile, state: state, code: code, iss: iss, viaTor: viaTor, torSocksProxy: tor))
                }.value
                self.refreshStatus()
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func refreshBalance() {
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        busyMessage = "Refreshing Orbio balance…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile: String; let viaTor: Bool; let torSocksProxy: String? }
            do {
                let _: OrbioAccountKeyInfoDTO = try await Task.detached {
                    try CloakFFI.invoke("orbio.refresh_key_info", params: Req(dataDir: dataDir, profile: profile, viaTor: viaTor, torSocksProxy: tor))
                }.value
                self.refreshStatus()
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func disconnectLocal() {
        errorMessage = nil
        struct Req: Encodable { let dataDir: String }
        struct Res: Decodable { let disconnected: Bool }
        do {
            let _: Res = try CloakFFI.invoke("orbio.disconnect_local", params: Req(dataDir: dataDirPath))
            lastPrivateResult = nil
            refreshStatus()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func revokeUpstream() {
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        busyMessage = "Revoking Orbio access upstream…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile: String; let viaTor: Bool; let torSocksProxy: String? }
            struct Res: Decodable { let revoked: Bool }
            do {
                let _: Res = try await Task.detached {
                    try CloakFFI.invoke("orbio.revoke_upstream", params: Req(dataDir: dataDir, profile: profile, viaTor: viaTor, torSocksProxy: tor))
                }.value
                self.lastPrivateResult = nil
                self.refreshStatus()
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func refreshPrivateModels() {
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        busyMessage = "Fetching Orbio Incognito models…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile: String; let viaTor: Bool; let torSocksProxy: String? }
            do {
                self.privateModels = try await Task.detached {
                    try CloakFFI.invoke("orbio.list_private_models", params: Req(dataDir: dataDir, profile: profile, viaTor: viaTor, torSocksProxy: tor))
                }.value
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func refreshGatewayModels() {
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        busyMessage = "Fetching Orbio Gateway models…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile: String; let viaTor: Bool; let torSocksProxy: String? }
            do {
                self.gatewayModels = try await Task.detached {
                    try CloakFFI.invoke("orbio.list_gateway_models", params: Req(dataDir: dataDir, profile: profile, viaTor: viaTor, torSocksProxy: tor))
                }.value
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func runDoctor(provider: String, model: String) {
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        busyMessage = "Checking attestation evidence for \(provider)…"
        errorMessage = nil
        doctorSummary = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile, provider, model: String; let viaTor: Bool; let torSocksProxy: String? }
            do {
                let raw: [String: AnyCodableValue] = try await Task.detached {
                    try CloakFFI.invoke("orbio.doctor", params: Req(dataDir: dataDir, profile: profile, provider: provider, model: model, viaTor: viaTor, torSocksProxy: tor))
                }.value
                self.doctorSummary = "Attestation doctor succeeded for \(provider) (\(raw.count) fields verified)."
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func cancelActiveOperation() {
        guard let opId = activeOperationId else { return }
        let dataDir = dataDirPath
        struct Req: Encodable { let dataDir: String; let operationId: String }
        struct Res: Decodable { let cancelled: Bool }
        Task.detached {
            let _: Res? = try? CloakFFI.invoke("orbio.cancel", params: Req(dataDir: dataDir, operationId: opId))
        }
    }

    func runPrivateText(provider: String, model: String, prompt: String, maxTokens: UInt32?) {
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        let spendPolicy = AppSettings.spendPolicy(in: .standard)
        let opId = UUID().uuidString.lowercased()
        activeOperationId = opId
        busyMessage = "Checking evidence → Encrypting → Enclave → Verifying…"
        errorMessage = nil
        Task {
            defer {
                self.busyMessage = nil
                if self.activeOperationId == opId { self.activeOperationId = nil }
            }
            struct InnerReq: Encodable { let provider, model, prompt: String; let maxTokens: UInt32?; let viaTor: Bool; let operationId: String }
            struct Req: Encodable { let dataDir, profile: String; let request: InnerReq; let spendPolicy: SpendPolicy; let torSocksProxy: String? }
            do {
                let res: OrbioPrivateTextResultDTO = try await Task.detached {
                    try CloakFFI.invoke(
                        "orbio.run_private_text",
                        params: Req(dataDir: dataDir, profile: profile, request: InnerReq(provider: provider, model: model, prompt: prompt, maxTokens: maxTokens, viaTor: viaTor, operationId: opId), spendPolicy: spendPolicy, torSocksProxy: tor)
                    )
                }.value
                self.lastPrivateResult = res
                self.refreshStatus()
            } catch {
                self.errorMessage = error.localizedDescription
                self.refreshStatus()
            }
        }
    }

    func refreshTools() {
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        busyMessage = "Fetching Orbio Hosted Tools…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile: String; let viaTor: Bool; let torSocksProxy: String? }
            do {
                self.tools = try await Task.detached {
                    try CloakFFI.invoke("orbio.list_tools", params: Req(dataDir: dataDir, profile: profile, viaTor: viaTor, torSocksProxy: tor))
                }.value
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func invokeTool(name: String, argsJSON: String, publishConfirmed: Bool) {
        guard let data = argsJSON.data(using: .utf8),
              let parsed = try? JSONDecoder().decode(AnyCodableValue.self, from: data) else {
            errorMessage = "Tool arguments must be valid JSON."
            return
        }
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        let spendPolicy = AppSettings.spendPolicy(in: .standard)
        busyMessage = "Running Orbio tool \(name)…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct InnerReq: Encodable { let toolName: String; let arguments: AnyCodableValue; let publishConfirmed, viaTor: Bool }
            struct Req: Encodable { let dataDir, profile: String; let request: InnerReq; let spendPolicy: SpendPolicy; let torSocksProxy: String? }
            struct Res: Decodable { let result: AnyCodableValue }
            do {
                let res: Res = try await Task.detached {
                    try CloakFFI.invoke("orbio.call_tool", params: Req(dataDir: dataDir, profile: profile, request: InnerReq(toolName: name, arguments: parsed, publishConfirmed: publishConfirmed, viaTor: viaTor), spendPolicy: spendPolicy, torSocksProxy: tor))
                }.value
                self.lastToolOutput = res.result.prettyText
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func refreshInfraTools() {
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        busyMessage = "Fetching Orbio Infra tools…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile: String; let viaTor: Bool; let torSocksProxy: String? }
            do {
                self.infraTools = try await Task.detached {
                    try CloakFFI.invoke("orbio.list_infra_tools", params: Req(dataDir: dataDir, profile: profile, viaTor: viaTor, torSocksProxy: tor))
                }.value
            } catch {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func invokeInfra(name: String, argsJSON: String, expiryAccepted: Bool, nonAbortableAccepted: Bool) {
        guard let data = argsJSON.data(using: .utf8),
              let parsed = try? JSONDecoder().decode(AnyCodableValue.self, from: data) else {
            errorMessage = "Infra arguments must be valid JSON."
            return
        }
        let dataDir = dataDirPath, profile = profileRaw(), viaTor = wantsTor(), tor = torProxyURL()
        let spendPolicy = AppSettings.spendPolicy(in: .standard)
        busyMessage = "Running Orbio infra \(name)…"
        errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct InnerReq: Encodable { let toolName: String; let arguments: AnyCodableValue; let expiryDeletionAccepted, nonAbortableAccepted, viaTor: Bool }
            struct Req: Encodable { let dataDir, profile: String; let request: InnerReq; let spendPolicy: SpendPolicy; let torSocksProxy: String? }
            struct Res: Decodable { let result: AnyCodableValue; let chargeNotice: String? }
            do {
                let res: Res = try await Task.detached {
                    try CloakFFI.invoke("orbio.call_infra", params: Req(dataDir: dataDir, profile: profile, request: InnerReq(toolName: name, arguments: parsed, expiryDeletionAccepted: expiryAccepted, nonAbortableAccepted: nonAbortableAccepted, viaTor: viaTor), spendPolicy: spendPolicy, torSocksProxy: tor))
                }.value
                let note = res.chargeNotice.map { "\n\n[\($0)]" } ?? ""
                self.lastInfraOutput = res.result.prettyText + note
                self.refreshStatus()
            } catch {
                self.errorMessage = error.localizedDescription
                self.refreshStatus()
            }
        }
    }
}

enum AnyCodableValue: Codable, Equatable, Sendable {
    case string(String), int(Int64), double(Double), bool(Bool), array([AnyCodableValue]), object([String: AnyCodableValue]), null

    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let b = try? c.decode(Bool.self) { self = .bool(b) }
        else if let i = try? c.decode(Int64.self) { self = .int(i) }
        else if let d = try? c.decode(Double.self) { self = .double(d) }
        else if let s = try? c.decode(String.self) { self = .string(s) }
        else if let a = try? c.decode([AnyCodableValue].self) { self = .array(a) }
        else if let o = try? c.decode([String: AnyCodableValue].self) { self = .object(o) }
        else { self = .null }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .string(let s): try c.encode(s)
        case .int(let i): try c.encode(i)
        case .double(let d): try c.encode(d)
        case .bool(let b): try c.encode(b)
        case .array(let a): try c.encode(a)
        case .object(let o): try c.encode(o)
        case .null: try c.encodeNil()
        }
    }

    var prettyText: String {
        let enc = JSONEncoder(); enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        return (try? String(data: enc.encode(self), encoding: .utf8)) ?? ""
    }
}
