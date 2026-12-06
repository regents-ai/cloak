import AppKit
import CloakChat
import CryptoKit
import Foundation
import Observation
import SwiftUI

@MainActor @Observable
final class PhoneHandoff {
    struct Failure: LocalizedError {
        let message: String
        nonisolated init(_ message: String) { self.message = message }
        var errorDescription: String? { message }
    }
    struct State: Decodable, Sendable {
        var name: String?
        var pending: String?
        var requestID: String?
        var inbox: [PhoneTranscript]?
        var outbox: Int = 0
        var inviting: Bool?
        var sharedFolders: [String]?
        var approvals: [CloakRemoteApprovalRequest]?
        var hasGuardianBundle: Bool?
    }
    struct Command: Encodable, Sendable {
        let command: String
        var key: String?
        var id: String?
        var transfer: PhoneTranscript?
        var server: String?
        var lan: String?
        var bonjour: String?
        var fingerprint: String?
        nonisolated init(
            _ command: String,
            key: String? = nil,
            id: String? = nil,
            transfer: PhoneTranscript? = nil,
            server: String? = nil,
            lan: String? = nil,
            bonjour: String? = nil,
            fingerprint: String? = nil
        ) {
            self.command = command
            self.key = key
            self.id = id
            self.transfer = transfer
            self.server = server
            self.lan = lan
            self.bonjour = bonjour
            self.fingerprint = fingerprint
        }
    }
    private struct Invitation: Decodable {
        let url: URL
        let qrPNG: Data
        let lan: String?
        let server: String?
    }

    @ObservationIgnored private var host: PhoneScreenshotHost?
    @ObservationIgnored private let bonjour = CloakBonjourAdvertiser()
    @ObservationIgnored private weak var attachedChat: Chat?
    @ObservationIgnored private var companionFingerprint: String?
    var state = State()
    var invitation: URL?
    var qrImage: NSImage?
    var detectedLANOrigin: String?
    var bonjourActive = false
    var problem: String?
    var working = false
    @ObservationIgnored private var refreshing = false

    static func collections(_ settings: AppSettings) -> [PhoneScreenshotFolder] {
        let scope = (settings.activeProjectProfileID?.uuidString ?? "global") + "/" + settings.securityProfile.rawValue
        return settings.localContextOptions.approvedFolders.compactMap { PhoneScreenshotFolder(path: $0, scope: scope) }
    }

    func configure(folder: URL, key: SymmetricKey, settings: AppSettings) {
        guard host == nil else { return }
        let storage = folder.appending(path: "phone-handoff.sealed")
        let derived = HKDF<SHA256>.deriveKey(inputKeyMaterial: key, info: Data("cloak-phone-handoff-v1".utf8), outputByteCount: 32)
        let fp = CloakCompanionNetworkDetector.companionFingerprint(from: key)
        companionFingerprint = fp
        detectedLANOrigin = CloakCompanionNetworkDetector.lanOrigin()

        let createdHost = PhoneScreenshotHost(
            helper: Bundle.main.bundleURL.appending(path: "Contents/MacOS/cloak-handoff"),
            store: storage,
            key: derived.withUnsafeBytes { Data($0) }
        ) {
            Self.collections(settings)
        }
        createdHost.onCompanionWake = { [weak self] in
            Task { @MainActor [weak self] in
                await self?.refresh()
            }
        }
        host = createdHost
        wireCompanionCallbacks()

        let savedTailscale = UserDefaults.standard.string(forKey: "phoneHandoffTailscaleOrigin")
        let validTS = savedTailscale.flatMap { CloakPairingPayload.isValidTailscaleOrigin($0) ? $0 : nil }
        bonjour.start(
            serviceName: Host.current().localizedName ?? "Cloak on Mac",
            port: CloakBonjourConstants.defaultPort,
            fingerprint: fp,
            tailscaleOrigin: validTS
        )
        bonjourActive = bonjour.isAdvertising

        if FileManager.default.fileExists(atPath: storage.path) { Task { await refresh() } }
    }

    /// Attaches Cloak Mac's live wallet & local-model state so the authenticated
    /// companion endpoints (`/v1/wallets/summary`, `/v1/chat/turn`) respond live.
    func attachCompanion(chat: Chat) {
        attachedChat = chat
        wireCompanionCallbacks()
    }

    private func wireCompanionCallbacks() {
        guard let host else { return }
        host.walletSummaryProvider = { [weak self] in
            self?.buildLocalWalletsSummary()
        }
        host.remoteChatTurnHandler = { [weak self] request, authorizedFolders in
            guard let chat = self?.attachedChat else {
                throw Failure("Open Cloak on Mac to answer local chats.")
            }
            return try await chat.answerRemotePhoneTurn(request, authorizedFolders: authorizedFolders)
        }
    }

    func share(_ folder: PhoneScreenshotFolder, with pair: String, enabled: Bool) async throws {
        guard let host else { throw Failure("Open saved chats first.") }
        try await host.share(folder: folder.id, with: pair, enabled: enabled)
        await refresh()
    }

    private func run(_ request: Command) async throws -> Data {
        guard let host else { throw Failure("Open saved chats first.") }
        return try await host.command(request)
    }

    func refresh() async {
        guard !refreshing else { return }
        refreshing = true
        defer { refreshing = false }
        detectedLANOrigin = CloakCompanionNetworkDetector.lanOrigin()
        bonjourActive = bonjour.isAdvertising
        do {
            let data = try await run(Command("status"))
            state = try JSONDecoder().decode(State.self, from: data)
            if state.inviting != true { invitation = nil; qrImage = nil }
            if state.name != nil, let summary = buildLocalWalletsSummary() {
                try? await host?.publishWalletSummary(summary)
            }
        } catch { problem = error.localizedDescription }
    }

    /// Creates a 5-minute 1-scan QR pairing invitation embedding the Mac's LAN address
    /// (advertised via Bonjour `_cloak-handoff._tcp`) and optional `https://*.ts.net`
    /// Tailscale failover address.
    func invite(at tailscaleAddress: String = "") async throws {
        let trimmedTS = tailscaleAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        let validTS: String?
        if trimmedTS.isEmpty {
            validTS = nil
        } else {
            guard CloakPairingPayload.isValidTailscaleOrigin(trimmedTS) else {
                throw Failure("Tailscale address must be an HTTPS *.ts.net URL (or leave blank for LAN-only pairing).")
            }
            validTS = trimmedTS
        }
        detectedLANOrigin = CloakCompanionNetworkDetector.lanOrigin()
        guard detectedLANOrigin != nil || validTS != nil else {
            throw Failure("Connect to Wi-Fi or enter your Mac’s HTTPS Tailscale address.")
        }
        let serviceName = bonjour.publishedServiceName ?? Host.current().localizedName ?? "Cloak on Mac"
        if let fp = companionFingerprint {
            bonjour.updateTailscaleOrigin(validTS, deviceName: serviceName, fingerprint: fp)
        }
        let data = try await run(Command(
            "invite",
            server: validTS,
            lan: detectedLANOrigin,
            bonjour: serviceName,
            fingerprint: companionFingerprint
        ))
        let issued = try JSONDecoder().decode(Invitation.self, from: data)
        invitation = issued.url
        qrImage = NSImage(data: issued.qrPNG)
    }

    func requestRemoteApproval(_ input: CloakRemoteApprovalCreateInput) async throws -> CloakRemoteApprovalRequest {
        guard let host else { throw Failure("Open saved chats first.") }
        let created = try await host.createApproval(input)
        await refresh()
        return created
    }

    func cancelRemoteApproval(id: UUID) async throws {
        guard let host else { throw Failure("Open saved chats first.") }
        try await host.cancelApproval(id: id)
        await refresh()
    }

    func stageGuardianVault(
        encryptedVaultData: Data,
        walletAddresses: [WalletRecoveryVault.WalletKind: String]
    ) async throws {
        guard let host else { throw Failure("Open saved chats first.") }
        let deviceName = Host.current().localizedName ?? "Cloak on Mac"
        let bundle = try CloakGuardianBuilder.build(
            fromEncryptedVaultData: encryptedVaultData,
            walletAddresses: walletAddresses,
            deviceName: deviceName
        )
        try await host.stageGuardianBundle(bundle)
        await refresh()
    }

    func clearGuardianVault() async throws {
        guard let host else { throw Failure("Open saved chats first.") }
        try await host.clearGuardianBundle()
        await refresh()
    }

    func perform(_ request: Command) async throws {
        _ = try await run(request)
        if request.command == "revoke" { invitation = nil }
        await refresh()
    }

    // MARK: - Live Redacted Local Wallets Summary Builder

    func buildLocalWalletsSummary() -> CloakCompanionWalletsSummary? {
        guard let chat = attachedChat else { return nil }
        let settings = chat.settings
        let profile = settings.securityProfile
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime]
        let generatedAt = iso.string(from: .now)
        let deviceName = Host.current().localizedName ?? "Cloak on Mac"

        let unified = UnifiedBalanceBuilder.snapshot(
            settings: settings,
            wallet: chat.wallet,
            veniceMode: chat.veniceMode,
            surplusMode: chat.surplusMode,
            arcMode: chat.arcMode,
            payer: chat.payer,
            nearMode: chat.nearMode
        )

        let cloudAllowed = profile == .privateCloud

        let boundless: CloakCompanionWalletsSummary.Boundless = {
            guard cloudAllowed else {
                return .init(status: .disabled, depositAddress: nil, walletBalanceMicroUSD: 0, activeDepositMicroUSD: 0, totalMicroUSD: 0, canRefill: false)
            }
            let depositMicro: UInt64 = (chat.wallet.look?.deposit?.gone != true ? chat.wallet.look?.deposit?.left.units : nil) ?? 0
            let walletMicro = chat.wallet.look?.balance.units ?? 0
            let total = depositMicro &+ walletMicro
            let address = sanitizedAddress(chat.wallet.presence.address)
            let status: CloakCompanionWalletsSummary.WalletStatus = {
                if chat.wallet.readStop != nil && chat.wallet.look == nil { return .error }
                switch chat.wallet.presence {
                case .held: return total < 1_000_000 ? .low : .ready
                case .absent: return .notCreated
                case .creating, .looking: return .checking
                case .unreadable: return .error
                }
            }()
            return .init(
                status: status,
                depositAddress: address,
                walletBalanceMicroUSD: walletMicro,
                activeDepositMicroUSD: depositMicro,
                totalMicroUSD: total,
                canRefill: address != nil
            )
        }()

        let surplus: CloakCompanionWalletsSummary.Surplus = {
            guard cloudAllowed else {
                return .init(status: .disabled, billingMode: .wallet, depositAddress: nil, walletBalanceMicroUSD: 0, apiCreditMicroUSD: 0, totalMicroUSD: 0, canRefill: false)
            }
            let mode: CloakCompanionWalletsSummary.BillingMode = settings.surplusPays == .key ? .apiKey : .wallet
            let walletMicro = chat.surplusMode.funds?.units ?? 0
            let apiMicro = mode == .apiKey ? UnifiedBalanceSummary.microUSD(fromDecimal: chat.surplusMode.keyAccount?.usd) : 0
            let total = walletMicro &+ apiMicro
            let address = sanitizedAddress(chat.surplusMode.presence.address)
            let status: CloakCompanionWalletsSummary.WalletStatus = {
                if mode == .apiKey {
                    return chat.surplusMode.hasKey == true ? .ready : .notCreated
                }
                switch chat.surplusMode.presence {
                case .held: return total < 1_000_000 ? .low : .ready
                case .absent: return .notCreated
                case .creating, .looking: return .checking
                case .unreadable: return .error
                }
            }()
            return .init(
                status: status,
                billingMode: mode,
                depositAddress: address,
                walletBalanceMicroUSD: walletMicro,
                apiCreditMicroUSD: apiMicro,
                totalMicroUSD: total,
                canRefill: address != nil
            )
        }()

        let venice: CloakCompanionWalletsSummary.Venice = {
            guard cloudAllowed else {
                return .init(status: .disabled, billingMode: .wallet, depositAddress: nil, walletBalanceMicroUSD: 0, usdCreditMicroUSD: 0, diemCreditMicroUSD: 0, totalMicroUSD: 0, canRefill: false)
            }
            let mode: CloakCompanionWalletsSummary.BillingMode = settings.venicePays == .key ? .apiKey : .wallet
            let walletMicro = chat.veniceMode.funds?.units ?? 0
            let usdCredit: UInt64 = mode == .apiKey
                ? UnifiedBalanceSummary.microUSD(fromDecimal: chat.veniceMode.keyAccount?.usd)
                : UnifiedBalanceSummary.microUSD(fromDecimal: chat.veniceMode.credit?.usd)
            let diemCredit: UInt64 = mode == .apiKey
                ? UnifiedBalanceSummary.microUSD(fromDecimal: chat.veniceMode.keyAccount?.diem)
                : 0
            let total = walletMicro &+ usdCredit &+ diemCredit
            let address = sanitizedAddress(chat.veniceMode.presence.address)
            let status: CloakCompanionWalletsSummary.WalletStatus = {
                if mode == .apiKey {
                    switch chat.veniceMode.accountReadiness() {
                    case .ready: return .ready
                    case .zeroCredit: return .low
                    case .noKey: return .notCreated
                    case .uncheckedSaved: return .checking
                    case .expired, .accessDenied, .checkFailed, .keychainUnreadable: return .error
                    }
                }
                switch chat.veniceMode.presence {
                case .held: return total < 1_000_000 ? .low : .ready
                case .absent: return .notCreated
                case .creating, .looking: return .checking
                case .unreadable: return .error
                }
            }()
            return .init(
                status: status,
                billingMode: mode,
                depositAddress: address,
                walletBalanceMicroUSD: walletMicro,
                usdCreditMicroUSD: usdCredit,
                diemCreditMicroUSD: diemCredit,
                totalMicroUSD: total,
                canRefill: address != nil
            )
        }()

        let arc: CloakCompanionWalletsSummary.Arc = {
            guard cloudAllowed else {
                return .init(status: .disabled, depositAddress: nil, erc20BalanceMicroUSD: 0, gatewayBalanceMicroUSD: 0, totalMicroUSD: 0, pendingCCTPBurns: 0, bridgeAvailable: false, canRefill: false)
            }
            let erc20 = chat.arcMode.status?.erc20Units.units ?? 0
            let gateway = (chat.arcMode.status?.gatewayArcUnits.units ?? 0)
                &+ (chat.arcMode.status?.gatewayBaseUnits.units ?? 0)
                &+ (chat.arcMode.status?.gatewayEthUnits.units ?? 0)
            let total = erc20 &+ gateway
            let address = sanitizedAddress(chat.arcMode.presence.address)
            let pendingBurns = chat.arcMode.queuedCCTPBurns.count
            let status: CloakCompanionWalletsSummary.ArcStatus = {
                if case .absent = chat.arcMode.presence { return .notCreated }
                if chat.arcMode.activeAction != nil { return .bridging }
                if pendingBurns > 0 { return .pendingAttestation }
                return .idle
            }()
            return .init(
                status: status,
                depositAddress: address,
                erc20BalanceMicroUSD: erc20,
                gatewayBalanceMicroUSD: gateway,
                totalMicroUSD: total,
                pendingCCTPBurns: pendingBurns,
                bridgeAvailable: address != nil,
                canRefill: address != nil
            )
        }()

        let shielded: CloakCompanionWalletsSummary.Shielded = {
            #if CLOAK_SHIELDED_WALLET_DEV
            let sw = ShieldedWallet.shared
            let tor: CloakCompanionWalletsSummary.TorPosture = switch sw.torPosture {
            case .offline, .failed: .offline
            case .bootstrapping: .bootstrapping
            case .connected: .connected
            case .directClearnet: .direct
            }
            let (status, available): (CloakCompanionWalletsSummary.ShieldedStatus, Bool) = switch sw.phase {
            case .ready: (.ready, true)
            case .closed, .opening, .needsTestChain: (.locked, false)
            case .noWallet, .failed: (.notConfigured, false)
            }
            let noteCount = sw.notesSnapshot?.notes.count ?? 0
            let balanceText: String? = sw.snapshot?.privateTokens.first.map { token in
                "\(token.symbol) shielded"
            }
            return .init(
                status: status,
                network: sw.network.title,
                chainID: sw.network.chainId,
                torPosture: tor,
                noteCount: noteCount,
                shieldedBalanceText: balanceText,
                isAvailable: available
            )
            #else
            return .init(status: .notConfigured, network: "Ethereum", chainID: 1, torPosture: .offline, noteCount: 0, shieldedBalanceText: nil, isAvailable: false)
            #endif
        }()

        return CloakCompanionWalletsSummary(
            generatedAt: generatedAt,
            deviceName: deviceName,
            securityProfile: profile,
            totalSpendableMicroUSD: unified.totalSpendableMicroUSD,
            formattedTotalUSD: unified.formattedTotalUSD,
            isLowBalance: unified.isLowBalance,
            boundless: boundless,
            surplus: surplus,
            venice: venice,
            arc: arc,
            shielded: shielded
        )
    }

    private func sanitizedAddress(_ raw: String?) -> String? {
        guard let raw, CloakCompanionRedactor.isValidEVMAddress(raw) else { return nil }
        return raw
    }
}

struct PhoneHandoffView: View {
    @Bindable var chat: Chat
    @Environment(\.dismiss) private var dismiss
    @AppStorage("phoneHandoffTailscaleOrigin") private var origin = ""
    @State private var outgoing: PhoneTranscript?
    @State private var destinationID: String?
    @State private var selectedIncoming: PhoneTranscript?
    @State private var confirmDisconnect = false
    @State private var showingGuardianBackup = false
    @State private var note: String?

    private var phone: PhoneHandoff { chat.phone }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("iPhone companion").font(.title2.bold())
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let snap = outgoing {
                        Text("Send to \(phone.state.name ?? "iPhone")").font(.headline)
                        transcript(snap)
                        HStack {
                            Button("Back") { outgoing = nil }
                            Button("Send reviewed chat") {
                                action {
                                    try await phone.perform(.init("send", id: destinationID, transfer: snap))
                                    outgoing = nil; note = "Waiting for your iPhone to receive this chat."
                                }
                            }.disabled(destinationID != phone.state.requestID || phone.state.name == nil)
                        }
                    } else if let snap = selectedIncoming {
                        Text("From \(phone.state.name ?? "iPhone")").font(.headline)
                        transcript(snap)
                        HStack {
                            Button("Back") { selectedIncoming = nil }
                            Button(snap.messages.last?.role == "user" ? "Answer on this Mac" : "Continue on this Mac") {
                                action {
                                    guard destinationID == phone.state.requestID, phone.state.inbox?.contains(snap) == true else {
                                        throw PhoneHandoff.Failure("This chat is no longer waiting.")
                                    }
                                    try chat.continueOnMac(snap, answer: snap.messages.last?.role == "user")
                                    try await phone.perform(.init("ack", id: snap.id.uuidString))
                                    selectedIncoming = nil; dismiss()
                                }
                            }
                        }
                    } else if let device = phone.state.name {
                        HStack {
                            Label(device, systemImage: "iphone")
                            Spacer()
                            if phone.bonjourActive {
                                Label("LAN Bonjour active", systemImage: "wifi")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        companionSecuritySection
                        if let pair = phone.state.requestID {
                            Text("Share folders with iPhone").font(.headline)
                            let folders = PhoneHandoff.collections(chat.settings)
                            if folders.isEmpty { Text("Choose a folder in Library first.").foregroundStyle(.secondary) }
                            ForEach(folders) { folder in
                                Toggle(folder.name, isOn: Binding(
                                    get: { phone.state.sharedFolders?.contains(folder.id) == true },
                                    set: { enabled in action { try await phone.share(folder, with: pair, enabled: enabled) } }
                                )).help(folder.url.path)
                            }
                        }
                        if let selected = chat.selected, selected.isLlama,
                           let complete = PhoneTranscript(reviewing: selected, compareLast: false) {
                            Button("Review chat to send") { destinationID = phone.state.requestID; outgoing = complete }
                            if let question = PhoneTranscript(reviewing: selected, compareLast: true) {
                                Button("Compare last question on iPhone") {
                                    destinationID = phone.state.requestID; outgoing = question
                                }
                            }
                        }
                        if phone.state.outbox > 0 { Text("Waiting for iPhone · \(phone.state.outbox)").font(.caption) }
                        ForEach(phone.state.inbox ?? []) { snap in
                            Button("Review received chat · \(snap.title)") {
                                destinationID = phone.state.requestID; selectedIncoming = snap
                            }
                        }
                        comparisons
                        Button("Disconnect iPhone", role: .destructive) { confirmDisconnect = true }
                    } else if let pending = phone.state.pending, let id = phone.state.requestID {
                        Text("Allow \(pending) to connect as your Cloak companion?")
                        HStack {
                            Button("Decline") { action { try await phone.perform(.init("revoke")) } }
                            Button("Allow iPhone") { action { try await phone.perform(.init("approve", id: id)) } }
                        }
                    } else {
                        Text("Scan once with Regents Mobile on the same Wi-Fi. Optionally add your Mac’s Tailscale HTTPS address for automatic failover away from home.")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                        if let lan = phone.detectedLANOrigin {
                            Label("LAN Bonjour ready · \(lan)", systemImage: "wifi")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        TextField("Optional Tailscale HTTPS address (https://mac.tailnet.ts.net:8443)", text: $origin)
                        Button("Create five-minute pairing QR") { action { try await phone.invite(at: origin) } }
                            .buttonStyle(.borderedProminent)
                        if let url = phone.invitation {
                            if let image = phone.qrImage {
                                Image(nsImage: image).interpolation(.none).resizable().scaledToFit()
                                    .frame(width: 208, height: 208).accessibilityLabel("Scan this pairing code with Regents Mobile")
                            }
                            Button("Copy pairing link") {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(url.absoluteString, forType: .string)
                                note = "Paste the pairing link in Regents Mobile."
                            }
                        }
                    }
                    if let problem = phone.problem { Text(problem).foregroundStyle(.red).textSelection(.enabled) }
                    if let note { Text(note).font(.callout) }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(20).frame(minWidth: 480, idealWidth: 540, minHeight: 380, idealHeight: 500)
        .confirmationDialog("Disconnect this iPhone and remove waiting transfers?", isPresented: $confirmDisconnect) {
            Button("Disconnect", role: .destructive) { action { try await phone.perform(.init("revoke")) } }
        }
        .sheet(isPresented: $showingGuardianBackup) {
            WalletRecoverySheet(
                wallet: chat.wallet,
                veniceMode: chat.veniceMode,
                surplusMode: chat.surplusMode,
                arcMode: chat.arcMode
            ) { sealedData, addresses in
                do {
                    try await phone.stageGuardianVault(encryptedVaultData: sealedData, walletAddresses: addresses)
                    note = "Encrypted .cloakvault recovery envelope synced to iPhone Guardian."
                } catch {
                    phone.problem = error.localizedDescription
                }
            }
        }
        .task {
            while !Task.isCancelled {
                await phone.refresh()
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
            }
        }
        .disabled(phone.working)
    }

    @ViewBuilder private var companionSecuritySection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label(
                    phone.state.hasGuardianBundle == true ? "iPhone Guardian backup synced" : "iPhone Guardian backup not synced",
                    systemImage: phone.state.hasGuardianBundle == true ? "lock.shield.fill" : "lock.shield"
                )
                .font(.callout)
                Spacer()
                Button(phone.state.hasGuardianBundle == true ? "Update Guardian…" : "Sync .cloakvault…") {
                    showingGuardianBackup = true
                }
                .controlSize(.small)
            }
            let pendingApprovals = (phone.state.approvals ?? []).filter { $0.status == .pending }
            if !pendingApprovals.isEmpty {
                Text("Waiting for Face ID on iPhone").font(.headline)
                ForEach(pendingApprovals) { req in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(req.title).font(.callout.weight(.medium))
                            Text("\(req.formattedAmount) · \(req.reason)").font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button("Cancel") {
                            action { try await phone.cancelRemoteApproval(id: req.id) }
                        }
                        .controlSize(.small)
                    }
                }
            }
        }
    }

    @ViewBuilder private var comparisons: some View {
        if let current = chat.selected {
            let thread = current.handoffThreadID ?? current.id
            let siblings = chat.conversations.filter { ($0.handoffThreadID ?? $0.id) == thread && $0.id != current.id }
            if let match = current.turns.reversed().first(where: { distinctAnswers(for: $0, in: [current] + siblings).count > 1 }) {
                Text("Compare answers").font(.headline)
                Text(match.original)
                ScrollView(.horizontal) {
                    HStack(alignment: .top, spacing: 18) {
                        ForEach(distinctAnswers(for: match, in: [current] + siblings)) { conversation in
                            if let turn = conversation.turns.first(where: { $0.id == match.id }), let answer = turn.answer {
                                VStack(alignment: .leading, spacing: 6) {
                                    Text(turn.handoffSourceDevice.map { "Via " + $0 } ?? "This Mac").font(.caption.bold())
                                    if let model = turn.handoffModel { Text(model).font(.caption) }
                                    Text(answer).textSelection(.enabled)
                                    Button("Continue with this answer") {
                                        guard chat.draft.isEmpty, chat.localAttachments.isEmpty, !chat.voice.isListening else {
                                            phone.problem = "Finish your draft before switching branches."; return
                                        }
                                        chat.selection = conversation.id; dismiss()
                                    }
                                }.frame(width: 218, alignment: .leading)
                            }
                        }
                    }
                }
            }
        }
    }

    private func distinctAnswers(for question: Turn, in conversations: [Conversation]) -> [Conversation] {
        var seen = Set<UUID>()
        return conversations.filter { conversation in
            guard let turn = conversation.turns.first(where: { $0.id == question.id }),
                  let answer = turn.answer else { return false }
            return seen.insert(PhoneTranscript.answerID(for: turn, answer: answer)).inserted
        }
    }

    @ViewBuilder private func transcript(_ snap: PhoneTranscript) -> some View {
        Text(snap.title).font(.headline)
        ForEach(snap.messages) { message in
            VStack(alignment: .leading, spacing: 3) {
                Text(message.role == "user" ? "You" : message.model ?? "Assistant").font(.caption.bold())
                Text(message.text).textSelection(.enabled)
            }
        }
    }

    private func action(_ operation: @escaping @MainActor () async throws -> Void) {
        guard !phone.working else { return }
        phone.working = true
        phone.problem = nil; note = nil
        Task {
            defer { phone.working = false }
            do { try await operation() } catch { phone.problem = error.localizedDescription }
        }
    }
}
