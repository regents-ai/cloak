import AppKit
import CloakChat
import CloakControl
import CloakFFI
import Foundation
import Observation
import Security

struct OpenGradientTeeSummaryDTO: Codable, Equatable, Identifiable, Sendable {
    let teeId, endpoint, paymentAddress, pcrHash: String
    let ohttpKeyId: UInt8
    let hasOhttp, hasTlsPin: Bool
    var id: String { teeId }
}

struct OpenGradientModelInfoDTO: Codable, Equatable, Identifiable, Sendable {
    let id, name, upstreamProvider: String
    let contextLength: UInt64
    let supportsTools, supportsStructuredOutputs, ohttpSupported, x402Supported: Bool
}

struct OpenGradientProofReceiptDTO: Codable, Equatable, Identifiable, Sendable {
    let operationId, mode, model, upstreamProvider, teeId, teeEndpoint, pcrHash: String
    let requestHash, outputHash, signatureB64, costStatus, disclosure, recordedAt: String
    let timestamp: UInt64
    let verifiedLocally, tlsCertPinned, relaySawPlaintext, enclaveSawClientIp, upstreamProviderReceivedPlaintext: Bool
    let settlementMode, paymentTxHash, processingHash, settlementTxHash, settlementBlobId, costOpgWei, chargeNotice: String?
    let costUsd: Double?
    var id: String { operationId }
}

struct OpenGradientOpgWalletStatusDTO: Codable, Equatable, Sendable {
    let address: String?
    let opgBalanceWei, opgBalanceDisplay, permit2AllowanceWei, permit2AllowanceDisplay, ethBalanceWei: String
    let hasMinimumGas: Bool
}

struct OpenGradientSuiteStatusDTO: Codable, Equatable, Sendable {
    let allowedInCurrentProfile: Bool
    let profileNotice, accountEmail, expectedPcrHash, walletAddress: String?
    let authKind, relayUrl, registryRpcUrl, registryAddress, settlementMode: String
    let sendModelHint, verifyBeforeRelease, torQualified, paymentUncertainPending: Bool
    let unresolvedOperations: Int
    let recentReceipts: [OpenGradientProofReceiptDTO]
}

struct OpenGradientChatResultDTO: Codable, Equatable, Sendable {
    let operationId, text: String
    let receipt: OpenGradientProofReceiptDTO
}

@MainActor @Observable
final class OpenGradientMode {
    var status: OpenGradientSuiteStatusDTO?
    var models: [OpenGradientModelInfoDTO] = []
    var activeTees: [OpenGradientTeeSummaryDTO] = []
    var opgWallet: OpenGradientOpgWalletStatusDTO?
    var walletAddress: String?
    var presence: WalletPresence = .looking
    var lastResult: OpenGradientChatResultDTO?
    var doctorSummary: String?
    var progressStage: String?
    var busyMessage: String?
    var errorMessage: String?
    private var cliAuthPollTask: Task<Void, Never>?

    var isPrivateConfigured: Bool { status?.authKind == "developerApiKey" || status?.authKind == "chatSession" }
    private var dataDirPath: String { Launch.layout.support.path }
    private func profileRaw() -> String { AppSettings.standard.securityProfile.rawValue }
    private func torProxyURL() -> String? {
        guard AppSettings.standard.tokenTor, let sock = Launch.supervisor.torSocket else { return nil }
        if sock.hasPrefix("/") || sock.hasPrefix("socks") || sock.hasPrefix("unix://") { return sock }
        return "socks5h://\(sock)"
    }

    func findWallet() async {
        presence = .looking
        do {
            if let addr = try await OpenGradientWalletKeychain.address() {
                walletAddress = addr
                presence = .held(address: addr)
            } else {
                walletAddress = nil
                presence = .absent
            }
        } catch {
            walletAddress = nil
            presence = .unreadable
        }
    }

    func refreshAll() {
        Task {
            await findWallet()
            refreshStatus()
            loadModels()
        }
    }

    func refreshStatus() {
        struct Req: Encodable { let dataDir, profile: String; let torSocksProxy, walletAddress: String? }
        do {
            status = try CloakFFI.invoke("opengradient.status", params: Req(dataDir: dataDirPath, profile: profileRaw(), torSocksProxy: torProxyURL(), walletAddress: walletAddress))
        } catch { errorMessage = error.localizedDescription }
    }

    func loadModels() {
        struct Req: Encodable { let dataDir: String }
        if let list: [OpenGradientModelInfoDTO] = try? CloakFFI.invoke("opengradient.list_models", params: Req(dataDir: dataDirPath)) {
            models = list
        }
    }

    func saveApiKey(_ key: String) {
        errorMessage = nil
        struct Req: Encodable { let dataDir, profile: String; let apiKey: String? }
        do {
            let trimmed = key.trimmingCharacters(in: .whitespacesAndNewlines)
            let _: OpenGradientSuiteStatusDTO = try CloakFFI.invoke("opengradient.set_api_key", params: Req(dataDir: dataDirPath, profile: profileRaw(), apiKey: trimmed.isEmpty ? nil : trimmed))
            refreshStatus()
        } catch { errorMessage = error.localizedDescription }
    }

    func disconnectPrivate() {
        errorMessage = nil
        struct Req: Encodable { let dataDir: String }; struct Res: Decodable { let disconnected: Bool }
        do {
            let _: Res = try CloakFFI.invoke("opengradient.disconnect", params: Req(dataDir: dataDirPath))
            refreshStatus()
        } catch { errorMessage = error.localizedDescription }
    }

    func openBrowserCliAuth() {
        errorMessage = nil
        cliAuthPollTask?.cancel()
        struct Req: Encodable { let dataDir, profile: String; let callbackPort: UInt16 }
        struct Res: Decodable { let authUrl: String; let callbackPort: UInt16 }
        do {
            let res: Res = try CloakFFI.invoke(
                "opengradient.start_cli_auth",
                params: Req(dataDir: dataDirPath, profile: profileRaw(), callbackPort: 17661)
            )
            guard let url = URL(string: res.authUrl) else {
                errorMessage = "Invalid OpenGradient sign-in URL returned."
                return
            }
            NSWorkspace.shared.open(url)
            doctorSummary = "Browser sign-in opened (listening on 127.0.0.1:\(res.callbackPort) for callback)…"
            cliAuthPollTask = Task { [weak self] in
                for _ in 0..<80 {
                    try? await Task.sleep(nanoseconds: 1_500_000_000)
                    guard !Task.isCancelled, let self else { return }
                    self.refreshStatus()
                    if self.status?.authKind == "chatSession" {
                        self.doctorSummary = "OpenGradient CLI-Auth connected."
                        return
                    }
                }
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func savePcrPin(_ pin: String) {
        errorMessage = nil
        struct Req: Encodable { let dataDir: String; let pcrHash: String? }
        struct Res: Decodable { let expectedPcrHash: String? }
        do {
            let trimmed = pin.trimmingCharacters(in: .whitespacesAndNewlines)
            let _: Res = try CloakFFI.invoke("opengradient.set_pcr_pin", params: Req(dataDir: dataDirPath, pcrHash: trimmed.isEmpty ? nil : trimmed))
            refreshStatus()
        } catch { errorMessage = error.localizedDescription }
    }

    func setSettlementMode(_ mode: String) {
        errorMessage = nil
        struct Req: Encodable { let dataDir, settlementMode: String }
        struct Res: Decodable { let settlementMode: String }
        do {
            let _: Res = try CloakFFI.invoke("opengradient.set_settlement_mode", params: Req(dataDir: dataDirPath, settlementMode: mode))
            refreshStatus()
        } catch { errorMessage = error.localizedDescription }
    }

    func clearPaymentGuard() {
        errorMessage = nil
        struct Req: Encodable { let dataDir: String }
        struct Res: Decodable { let cleared: Bool }
        do {
            let _: Res = try CloakFFI.invoke("opengradient.clear_payment_guard", params: Req(dataDir: dataDirPath))
            doctorSummary = "Cleared pending Base $OPG payment guard after verification."
            refreshStatus()
        } catch { errorMessage = error.localizedDescription }
    }

    func createIsolatedBaseWallet() {
        guard AppSettings.standard.walletTermsAccepted else {
            errorMessage = "Accept Beta Wallet Terms before creating an OpenGradient Base $OPG wallet."
            return
        }
        errorMessage = nil; busyMessage = "Creating isolated OpenGradient Base wallet…"
        presence = .creating
        Task {
            defer { self.busyMessage = nil }
            do {
                var keyBytes = Data(count: 32)
                let rc = keyBytes.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }
                guard rc == errSecSuccess else { throw NSError(domain: "OpenGradient", code: 1, userInfo: [NSLocalizedDescriptionKey: "CSPRNG failure"]) }
                let keyHex = keyBytes.map { String(format: "%02x", $0) }.joined()
                struct Req: Encodable { let privateKeyHex: String }; struct Res: Decodable { let address: String }
                let derived: Res = try CloakFFI.invoke("vault.derive_evm_address", params: Req(privateKeyHex: keyHex))
                try await OpenGradientWalletKeychain.store(key: keyBytes, address: derived.address)
                self.walletAddress = derived.address
                self.presence = .held(address: derived.address)
                self.refreshStatus()
                self.refreshOpgWalletStatus()
            } catch {
                self.presence = self.walletAddress.map { .held(address: $0) } ?? .absent
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func importWallet(privateKeyHex: String) async throws {
        let addr = try await Remote.importOffline(privateKeyHex: privateKeyHex, store: { key, address in try await OpenGradientWalletKeychain.store(key: key, address: address) })
        walletAddress = addr; presence = .held(address: addr); errorMessage = nil; refreshStatus(); refreshOpgWalletStatus()
    }

    func importWallet(keyData: Data) async throws {
        let addr = try await Remote.importOffline(keyData: keyData, store: { key, address in try await OpenGradientWalletKeychain.store(key: key, address: address) })
        walletAddress = addr; presence = .held(address: addr); errorMessage = nil; refreshStatus(); refreshOpgWalletStatus()
    }

    func refreshOpgWalletStatus() {
        guard let addr = walletAddress else { return }
        let dir = dataDirPath, prof = profileRaw(), tor = torProxyURL(), viaTor = AppSettings.standard.tokenTor
        busyMessage = "Checking Base $OPG balance & Permit2 allowance…"; errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile, address: String; let torSocksProxy: String?; let viaTor: Bool }
            do {
                opgWallet = try await Task.detached {
                    try CloakFFI.invoke("opengradient.opg_status", params: Req(dataDir: dir, profile: prof, address: addr, torSocksProxy: tor, viaTor: viaTor))
                }.value
            } catch { self.errorMessage = error.localizedDescription }
        }
    }

    func approvePermit2(opgCap: String) {
        guard AppSettings.standard.walletTermsAccepted else {
            errorMessage = "Accept Beta Wallet Terms before approving a Base $OPG Permit2 cap."
            return
        }
        guard let addr = walletAddress else { errorMessage = "Create an OpenGradient Base wallet first."; return }
        let dir = dataDirPath, prof = profileRaw(), tor = torProxyURL(), viaTor = AppSettings.standard.tokenTor
        busyMessage = "Broadcasting bounded $OPG Permit2 approval on Base…"; errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            do {
                let keyHex = try OpenGradientWalletKeychain.key().map { String(format: "%02x", $0) }.joined()
                struct Req: Encodable { let dataDir, profile, address, privateKeyHex, opgCap: String; let torSocksProxy: String?; let viaTor: Bool }
                struct Res: Decodable { let txHash: String }
                let res: Res = try await Task.detached {
                    try CloakFFI.invoke("opengradient.opg_approve_permit2", params: Req(dataDir: dir, profile: prof, address: addr, privateKeyHex: keyHex, opgCap: opgCap, torSocksProxy: tor, viaTor: viaTor))
                }.value
                self.doctorSummary = "Permit2 approved on Base: \(res.txHash)"
                self.refreshOpgWalletStatus()
            } catch { self.errorMessage = error.localizedDescription }
        }
    }

    func runDoctor() {
        let dir = dataDirPath, prof = profileRaw(), tor = torProxyURL(), viaTor = AppSettings.standard.tokenTor, addr = walletAddress
        busyMessage = "Querying on-chain TEERegistry…"; errorMessage = nil
        Task {
            defer { self.busyMessage = nil }
            struct Req: Encodable { let dataDir, profile: String; let torSocksProxy, walletAddress: String?; let viaTor: Bool }
            struct TeesReq: Encodable { let dataDir, profile: String; let torSocksProxy: String?; let viaTor: Bool }
            do {
                let tees: [OpenGradientTeeSummaryDTO] = try await Task.detached {
                    try CloakFFI.invoke("opengradient.list_active_tees", params: TeesReq(dataDir: dir, profile: prof, torSocksProxy: tor, viaTor: viaTor))
                }.value
                self.activeTees = tees
                let raw = try await Task.detached {
                    let params = try JSONEncoder().encode(Req(dataDir: dir, profile: prof, torSocksProxy: tor, walletAddress: addr, viaTor: viaTor))
                    return try CloakFFI.invokeRawJSONData("opengradient.doctor", rawParamsJSON: String(decoding: params, as: UTF8.self))
                }.value
                self.doctorSummary = String(decoding: raw, as: UTF8.self)
            } catch { self.errorMessage = error.localizedDescription }
        }
    }

    func runTestPrompt(verifiedX402: Bool, model: String, prompt: String) {
        if verifiedX402 && !AppSettings.standard.walletTermsAccepted {
            errorMessage = "Accept Beta Wallet Terms before spending Base $OPG via x402."
            return
        }
        let dir = dataDirPath, prof = profileRaw(), tor = torProxyURL(), viaTor = AppSettings.standard.tokenTor
        let addr = walletAddress, settlement = status?.settlementMode ?? "private"
        let spendPolicy = AppSettings.spendPolicy(in: .standard)
        errorMessage = nil
        progressStage = verifiedX402 ? "Pinning TLS & signing $OPG x402 → Verifying…" : "Encrypting → Running in TEE → Verifying…"
        busyMessage = progressStage
        Task {
            defer { self.busyMessage = nil; self.progressStage = nil }
            do {
                let msgBody: [String: Any] = ["model": model, "messages": [["role": "user", "content": prompt]], "max_tokens": 512, "stream": !verifiedX402]
                var payload: [String: Any] = ["dataDir": dir, "profile": prof, "viaTor": viaTor, "body": msgBody]
                if let polData = try? JSONEncoder().encode(spendPolicy),
                   let polObj = try? JSONSerialization.jsonObject(with: polData) {
                    payload["spendPolicy"] = polObj
                }
                if let tor { payload["torSocksProxy"] = tor }
                let op: String
                if verifiedX402 {
                    guard let addr else { throw NSError(domain: "OpenGradient", code: 2, userInfo: [NSLocalizedDescriptionKey: "Create an isolated OpenGradient Base wallet first."]) }
                    payload["walletAddress"] = addr
                    payload["privateKeyHex"] = try OpenGradientWalletKeychain.key().map { String(format: "%02x", $0) }.joined()
                    payload["settlementMode"] = settlement
                    op = "opengradient.run_verified_chat"
                } else {
                    op = "opengradient.run_private_chat"
                }
                let rawParams = String(decoding: try JSONSerialization.data(withJSONObject: payload), as: UTF8.self)
                let res: OpenGradientChatResultDTO = try await Task.detached {
                    let data = try CloakFFI.invokeRawJSONData(op, rawParamsJSON: rawParams)
                    return try JSONDecoder().decode(OpenGradientChatResultDTO.self, from: data)
                }.value
                self.lastResult = res
                self.refreshStatus()
            } catch { self.errorMessage = error.localizedDescription }
        }
    }
}
