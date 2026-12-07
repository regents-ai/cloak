import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// 1-Tap Cross-Rail Bridge sheet connecting all 4 Cloak self-custodial rails:
/// - Arc Mainnet (`USDC`, native USDC gas)
/// - Venice (`Base USDC`, gasless EIP-3009 permit — $0 Base ETH needed!)
/// - Boundless (`Tempo USDC.e`, native USDC.e gas)
/// - zkAPI (`Ethereum ETH`, routed via zkAPI Tor Transfer to Relay deposit address)
///
/// Backed by Relay.link (1–5s fast solver bridge across all 12 directed pairs)
/// with fail-closed safety guardrails and zero arbitrary calldata signing.
struct CrossRailBridgeSheet: View {
    let supervisor: Supervisor
    let settings: AppSettings
    let wallet: Wallet
    let veniceMode: VeniceMode
    let arcMode: ArcMode
    let payer: Payer
    let openZkAPITab: (() -> Void)?
    let onClose: () -> Void

    @State private var origin: BridgeAsset = .arcUSDC
    @State private var destination: BridgeAsset = .baseUSDC
    @State private var amountText = "5"
    @State private var customRecipient = ""
    @State private var useCustomRecipient = false

    @State private var liveQuote: RelayBridgeQuote?
    @State private var quoting = false
    @State private var executing = false
    @State private var checkingIDs: Set<String> = []
    @State private var pollTasks: [String: Task<Void, Never>] = [:]
    @State private var errorMessage: String?
    @State private var successNotice: String?
    @State private var records: [CrossRailBridgeJournal.Record] = []
    @State private var journalCorruption: CorruptLedgerState?

    private var journal: CrossRailBridgeJournal {
        CrossRailBridgeJournal(
            file: Places.support.appending(path: "wallet/cross-rail-bridge-journal.json"))
    }

    /// True whenever either side touches the Tor-isolated `zkAPI` Ethereum address;
    /// such routes MUST travel over Tor so the zkAPI address is never exposed over clearnet.
    private var involvesZkAPIAddress: Bool {
        origin == .ethereumETH || destination == .ethereumETH
    }

    private var needsTorRunning: Bool {
        (settings.tokenTor || involvesZkAPIAddress) && supervisor.phase != .running
    }

    private var zkAPIClearnetBlocked: Bool {
        involvesZkAPIAddress && !settings.tokenTor
    }

    private var exchange: Exchange {
        let useTor = settings.tokenTor || involvesZkAPIAddress
        return { [supervisor] request, keep in
            if useTor {
                try await supervisor.exchange(request: request, keep: keep)
            } else {
                try await supervisor.exchangeDirect(request: request, keep: keep)
            }
        }
    }

    private func exchangeForRecord(_ record: CrossRailBridgeJournal.Record?) -> Exchange {
        let recordInvolvesEth = record.map { $0.origin == .ethereumETH || $0.destination == .ethereumETH } ?? false
        let useTor = settings.tokenTor || recordInvolvesEth
        return { [supervisor] request, keep in
            if useTor {
                try await supervisor.exchange(request: request, keep: keep)
            } else {
                try await supervisor.exchangeDirect(request: request, keep: keep)
            }
        }
    }

    private func address(for asset: BridgeAsset) -> String? {
        switch asset {
        case .arcUSDC: arcMode.presence.address
        case .baseUSDC: veniceMode.presence.address
        case .tempoUSDCe: wallet.presence.address
        case .ethereumETH: payer.funding?.address
        }
    }

    private func balanceLabel(for asset: BridgeAsset) -> String {
        switch asset {
        case .arcUSDC:
            if let st = arcMode.status { return "\(st.erc20USDC.formattedUSD) USDC" }
            return arcMode.presence.address != nil ? "Refresh to read" : "No Arc wallet yet"
        case .baseUSDC:
            if let f = veniceMode.funds { return "\(f.text) USDC" }
            return veniceMode.presence.address != nil ? "Refresh to read" : "No Base wallet yet"
        case .tempoUSDCe:
            if let b = wallet.look?.balance { return "\(b.text) USDC.e" }
            return wallet.presence.address != nil ? "Refresh to read" : "No Tempo wallet yet"
        case .ethereumETH:
            if let wei = payer.funding?.ethBalance, let text = Ether.text(wei: wei) { return text }
            return payer.funding?.address != nil ? "Refresh to read" : "Start Cloak to read"
        }
    }

    private var effectiveRecipient: String {
        if useCustomRecipient {
            return customRecipient.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return address(for: destination) ?? ""
    }

    private var originAddress: String? {
        address(for: origin)
    }

    private var canQuote: Bool {
        settings.securityProfile == .privateCloud
            && settings.walletTermsAccepted
            && journalCorruption == nil
            && !needsTorRunning
            && !zkAPIClearnetBlocked
            && origin != destination
            && originAddress != nil
            && ArcClient.isValidEVMAddress(effectiveRecipient)
            && origin.parseAtomicAmount(amountText) != nil
            && !quoting
            && !executing
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if settings.securityProfile != .privateCloud {
                Form {
                    Section {
                        Label(
                            CrossRailBridgePolicy.Violation.profileDisabled(settings.securityProfile).message,
                            systemImage: settings.securityProfile.symbol
                        )
                        .foregroundStyle(.orange)
                    }
                }
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
            } else {
                Form {
                    if let corruption = journalCorruption {
                        Section {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack(alignment: .top, spacing: 8) {
                                    Image(systemName: "exclamationmark.triangle.fill")
                                        .foregroundStyle(.orange)
                                        .accessibilityHidden(true)
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text("Bridge History Quarantined")
                                            .font(.callout.weight(.semibold))
                                        Text(
                                            "Cloak couldn't read your saved bridge history on this Mac (\(corruption.reason)). "
                                                + (corruption.quarantinedFile.map { "The unreadable file was kept as \($0.lastPathComponent). " } ?? "")
                                                + "The corrupt journal stays preserved on disk until you reset it."
                                        )
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                                HStack(spacing: 8) {
                                    if let backup = corruption.quarantinedFile {
                                        Button("Reveal Backup") {
                                            NSWorkspace.shared.activateFileViewerSelecting([backup])
                                        }
                                        .controlSize(.small)
                                    }
                                    Button("Reset Journal & Resume") {
                                        _ = journal.acknowledgeAndResetCorruptJournal()
                                        let reloaded = journal.loadChecked()
                                        records = reloaded.records
                                        journalCorruption = reloaded.corruption
                                    }
                                    .controlSize(.small)
                                    .buttonStyle(.borderedProminent)
                                }
                            }
                            .padding(10)
                            .background(.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                    routeSection
                    if let quote = liveQuote {
                        quoteReviewSection(quote)
                    }
                    if let errorMessage {
                        Section {
                            HStack(alignment: .top, spacing: 8) {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.orange)
                                    .accessibilityHidden(true)
                                Text(errorMessage)
                                    .font(.callout)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                Spacer()
                                Button("Dismiss") { self.errorMessage = nil }
                                    .controlSize(.small)
                            }
                        }
                    }
                    if let successNotice {
                        Section {
                            HStack(alignment: .top, spacing: 8) {
                                Image(systemName: "checkmark.circle.fill")
                                    .foregroundStyle(.green)
                                    .accessibilityHidden(true)
                                Text(successNotice)
                                    .font(.callout)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                    if !records.isEmpty {
                        recentTransfersSection
                    }
                }
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
            }
            Divider()
            HStack {
                Text("Powered by Relay.link · 1–5s settlement · Zero arbitrary calldata")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
                Button("Done", action: onClose)
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(width: 620, height: 640)
        .textSelection(.enabled)
        .onAppear {
            let loaded = journal.loadChecked()
            records = loaded.records
            journalCorruption = loaded.corruption
            pickBestInitialOrigin()
        }
        .onDisappear {
            for task in pollTasks.values {
                task.cancel()
            }
            pollTasks.removeAll()
        }
        .onChange(of: origin) {
            if origin == destination {
                destination = BridgeAsset.allCases.first(where: { $0 != origin }) ?? .baseUSDC
            }
            amountText = origin.defaultPresets.first ?? "5"
            liveQuote = nil
            errorMessage = nil
        }
        .onChange(of: destination) {
            liveQuote = nil
            errorMessage = nil
        }
        .onChange(of: amountText) {
            liveQuote = nil
        }
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(systemName: "arrow.left.arrow.right.circle.fill")
                .font(.title2)
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Bridge")
                    .font(.headline)
                Text("Move funds between Arc USDC, Venice Base USDC, Boundless Tempo USDC.e, and Anon Inference ETH.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    @ViewBuilder
    private var routeSection: some View {
        Section {
            HStack(spacing: 8) {
                Picker("From", selection: $origin) {
                    ForEach(BridgeAsset.allCases) { asset in
                        Text(asset.displayName).tag(asset)
                    }
                }
                .frame(maxWidth: .infinity)

                Button {
                    let prevOrigin = origin
                    origin = destination
                    destination = prevOrigin
                } label: {
                    Label("Swap", systemImage: "arrow.left.arrow.right")
                        .labelStyle(.iconOnly)
                }
                .controlSize(.small)
                .help("Swap source and destination rails")

                Picker("To", selection: $destination) {
                    ForEach(BridgeAsset.allCases.filter { $0 != origin }) { asset in
                        Text(asset.displayName).tag(asset)
                    }
                }
                .frame(maxWidth: .infinity)
            }

            LabeledContent("Available on \(origin.shortLabel)") {
                HStack(spacing: 8) {
                    Text(balanceLabel(for: origin))
                        .font(.callout.monospacedDigit())
                        .foregroundStyle(originAddress == nil ? Color.orange : Color.primary)
                    if originAddress == nil {
                        Text("(create wallet in its rail tab first)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            LabeledContent("Origin gas") {
                Text(origin.gasSummary)
                    .font(.caption)
                    .foregroundStyle(origin == .baseUSDC ? Color.green : Color.secondary)
            }

            LabeledContent("Amount (\(origin.symbol))") {
                HStack(spacing: 6) {
                    ForEach(origin.defaultPresets, id: \.self) { preset in
                        Button(origin.isUSDStablecoin ? "$\(preset)" : "\(preset) ETH") {
                            amountText = preset
                        }
                        .controlSize(.small)
                        .buttonStyle(.bordered)
                        .tint(amountText == preset ? .accentColor : nil)
                    }
                    TextField("Amount", text: $amountText, prompt: Text(origin.defaultPresets[0]))
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.callout.monospacedDigit())
                        .frame(width: 82)
                }
            }

            Toggle("Send to a custom EVM address instead of my Cloak \(destination.shortLabel) wallet", isOn: $useCustomRecipient)
                .font(.caption)

            if useCustomRecipient {
                LabeledContent("Recipient (0x)") {
                    TextField("0x…", text: $customRecipient)
                        .labelsHidden()
                        .font(.caption.monospaced())
                        .textFieldStyle(.roundedBorder)
                }
            } else {
                LabeledContent("Destination wallet") {
                    if let destAddr = address(for: destination) {
                        Text(destAddr)
                            .font(.caption.monospaced())
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .frame(maxWidth: 260, alignment: .trailing)
                    } else {
                        Text("Create or open \(destination.shortLabel) wallet first, or enter a custom address")
                            .font(.caption)
                            .foregroundStyle(.orange)
                    }
                }
            }

            if let circleNote = CrossRailBridgePolicy.circleAlternativeNote(from: origin, to: destination) {
                Text(circleNote)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            if zkAPIClearnetBlocked {
                Label(
                    "Bridging to or from Anon Inference (zkAPI ETH) requires Tor to be enabled so your zkAPI address is never exposed over clearnet.",
                    systemImage: "exclamationmark.triangle.fill"
                )
                .font(.caption)
                .foregroundStyle(.orange)
                .fixedSize(horizontal: false, vertical: true)
            } else if needsTorRunning {
                Label(
                    "Start Cloak (Tor) from the menu bar to quote or bridge over Tor.",
                    systemImage: "network.badge.shield.half.filled"
                )
                .font(.caption)
                .foregroundStyle(.orange)
                .fixedSize(horizontal: false, vertical: true)
            }

            HStack {
                if quoting {
                    ProgressView().controlSize(.small)
                    Text("Fetching live Relay.link quote…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button(quoting ? "Quoting…" : "Get Live Quote") {
                    Task { await fetchQuote() }
                }
                .buttonStyle(.borderedProminent)
                .disabled(!canQuote)
            }
        } header: {
            Text("Route & Amount")
        }
    }

    @ViewBuilder
    private func quoteReviewSection(_ quote: RelayBridgeQuote) -> some View {
        Section {
            LabeledContent("You send") {
                Text("\(quote.amountInFormatted) \(quote.amountInSymbol)")
                    .font(.callout.weight(.semibold).monospacedDigit())
            }
            LabeledContent("Estimated receive") {
                Text("\(quote.amountOutFormatted) \(quote.amountOutSymbol)")
                    .font(.callout.weight(.semibold).monospacedDigit())
                    .foregroundStyle(.green)
            }
            LabeledContent("Estimated arrival") {
                Text(quote.formattedETA)
                    .font(.callout.monospacedDigit())
            }
            LabeledContent("Relay fee + gas") {
                HStack(spacing: 6) {
                    Text(quote.formattedTotalFeeUSD)
                        .font(.callout.monospacedDigit())
                    if quote.executionKind == .baseEip3009Permit {
                        StatusPill("Gasless", .ready)
                    }
                }
            }
            if let depAddr = quote.depositAddress {
                LabeledContent("Relay deposit address") {
                    HStack(spacing: 4) {
                        Text(depAddr)
                            .font(.caption.monospaced())
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .frame(maxWidth: 230, alignment: .trailing)
                        CopyButton("Copy deposit address", side: 22, text: depAddr)
                    }
                }
            }

            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "eye")
                    .foregroundStyle(.orange)
                    .padding(.top, 1)
                    .accessibilityHidden(true)
                Text(CrossRailBridgePolicy.privacyNotice(from: origin, to: destination))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.vertical, 2)

            HStack(spacing: 8) {
                if executing {
                    ProgressView().controlSize(.small)
                    Text(origin == .baseUSDC ? "Signing gasless EIP-3009 permit…" : "Signing & broadcasting on \(origin.network.name)…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Discard") { liveQuote = nil }
                    .disabled(executing)
                Button(origin == .ethereumETH ? "Quote in Anon Inference…" : "Confirm & Bridge") {
                    Task { await execute(quote) }
                }
                .buttonStyle(.borderedProminent)
                .disabled(executing)
            }
        } header: {
            Text("Quote")
        }
    }

    @ViewBuilder
    private var recentTransfersSection: some View {
        Section("Recent Transfers") {
            ForEach(records.prefix(6)) { record in
                HStack(alignment: .center, spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(record.origin.shortLabel) → \(record.destination.shortLabel)")
                            .font(.callout.weight(.medium))
                        Text("\(record.amountInDisplay) → \(record.amountOutDisplay) · fee \(record.feeUSD) · \(record.createdAt.formatted(.relative(presentation: .named)))")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 6)
                    statusPill(record.status)
                    Button {
                        Task { await refreshStatus(for: record.requestId) }
                    } label: {
                        if checkingIDs.contains(record.requestId) {
                            ProgressView().controlSize(.mini)
                        } else {
                            Text("Check")
                        }
                    }
                    .controlSize(.small)
                    .disabled(checkingIDs.contains(record.requestId))
                }
            }
        }
    }

    /// A transfer's state, in Relay's own word, coloured by what it means:
    /// one waiting on the person's confirm in Funds wants attention.
    private func statusPill(_ status: String) -> StatusPill {
        switch status.lowercased() {
        case "success": StatusPill("Success", .ready)
        case "failure", "failed": StatusPill("Failed", .blocked)
        case "refund", "refunded": StatusPill("Refunded", .attention)
        case "awaiting_eth_confirm": StatusPill("To confirm", .attention)
        default: StatusPill(status.capitalized, .working)
        }
    }

    private func pickBestInitialOrigin() {
        if let st = arcMode.status, st.erc20Units.units > 0 {
            origin = .arcUSDC
            destination = .baseUSDC
        } else if let f = veniceMode.funds, f.units > 0 {
            origin = .baseUSDC
            destination = .tempoUSDCe
        } else if let b = wallet.look?.balance, b.units > 0 {
            origin = .tempoUSDCe
            destination = .baseUSDC
        } else if let wei = payer.funding?.ethBalance, (Decimal(string: wei) ?? 0) > 0 {
            origin = .ethereumETH
            destination = .baseUSDC
        }
    }

    private func fetchQuote() async {
        guard let userAddr = originAddress,
            let atomic = origin.parseAtomicAmount(amountText)
        else { return }
        let recipient = effectiveRecipient
        errorMessage = nil
        successNotice = nil
        quoting = true
        defer { quoting = false }

        do throws(RemoteStop) {
            let quote = try await CrossRailBridgeClient.quote(
                from: origin,
                to: destination,
                user: userAddr,
                recipient: recipient,
                amountAtomic: atomic,
                exchange: exchange)
            switch CrossRailBridgePolicy.validate(
                quote: quote,
                origin: origin,
                destination: destination,
                profile: settings.securityProfile,
                spendPolicy: AppSettings.spendPolicy(in: .standard)
            ) {
            case .success:
                liveQuote = quote
            case .failure(let violation):
                liveQuote = nil
                errorMessage = violation.message
            }
        } catch {
            liveQuote = nil
            errorMessage = error.detail
        }
    }

    private func execute(_ quote: RelayBridgeQuote) async {
        guard journalCorruption == nil else {
            errorMessage = "Bridge history is quarantined. Reset the corrupt journal before starting a new bridge."
            return
        }
        guard !zkAPIClearnetBlocked else {
            errorMessage = "Bridging to or from Anon Inference (zkAPI ETH) requires Tor to stay enabled."
            return
        }
        guard !needsTorRunning else {
            errorMessage = "Start Cloak (Tor) before submitting this bridge."
            return
        }
        // Re-validate deterministically before touching any private key.
        if case .failure(let violation) = CrossRailBridgePolicy.validate(
            quote: quote,
            origin: origin,
            destination: destination,
            profile: settings.securityProfile,
            spendPolicy: AppSettings.spendPolicy(in: .standard)
        ) {
            errorMessage = violation.message
            return
        }

        let recipient = effectiveRecipient
        errorMessage = nil
        successNotice = nil
        executing = true
        defer { executing = false }

        var journaledPreBroadcast = false
        do throws(RemoteStop) {
            var originTxHash: String?
            var initialStatus = "pending"

            switch origin {
            case .arcUSDC:
                guard let depAddr = quote.depositAddress,
                    let micros = origin.parseStablecoinMicros(amountText)
                else {
                    errorMessage = "Missing Arc deposit target or invalid USDC amount."
                    return
                }
                // Journal requestId BEFORE broadcast so a mid-flight crash/timeout never strands tracking.
                saveRecord(quote: quote, recipient: recipient, status: "submitting", originTxHash: nil)
                journaledPreBroadcast = true
                let receipt = try await CrossRailBridgeClient.executeArcDeposit(
                    to: depAddr,
                    amountMicros: micros,
                    key: { try ArcWalletKeychain.key() },
                    exchange: exchange)
                originTxHash = receipt.txHash
                initialStatus = "submitted"
                await arcMode.refresh()

            case .tempoUSDCe:
                guard let depAddr = quote.depositAddress,
                    let micros = origin.parseStablecoinMicros(amountText)
                else {
                    errorMessage = "Missing Tempo deposit target or invalid USDC.e amount."
                    return
                }
                saveRecord(quote: quote, recipient: recipient, status: "submitting", originTxHash: nil)
                journaledPreBroadcast = true
                let receipt = try await CrossRailBridgeClient.executeTempoDeposit(
                    to: depAddr,
                    amountMicros: micros,
                    key: { try WalletKeychain.key() },
                    exchange: exchange)
                originTxHash = receipt.txHash
                initialStatus = "submitted"
                await wallet.refresh()

            case .baseUSDC:
                guard let permit = quote.basePermit,
                    let micros = origin.parseStablecoinMicros(amountText)
                else {
                    errorMessage = "Missing Base EIP-3009 permit payload or invalid USDC amount."
                    return
                }
                saveRecord(quote: quote, recipient: recipient, status: "submitting", originTxHash: nil)
                journaledPreBroadcast = true
                let receipt = try await CrossRailBridgeClient.executeBasePermit(
                    requestId: quote.requestId,
                    permit: permit,
                    amountMicros: micros,
                    key: { try VeniceWalletKeychain.key() },
                    exchange: exchange)
                initialStatus = receipt.status
                await veniceMode.refresh()

            case .ethereumETH:
                guard let depAddr = quote.depositAddress else {
                    errorMessage = "Missing Relay Ethereum deposit address."
                    return
                }
                await payer.quoteTransfer(to: depAddr, wei: quote.amountInAtomic)
                guard payer.transferBlock == nil,
                    payer.stop == nil,
                    let review = payer.review,
                    case .transfer = review
                else {
                    let stopMessage: String? = switch payer.stop {
                    case .quote(let payStop), .approve(let payStop): payStop.detail
                    case .unread: "Anon Inference wallet hasn't finished loading yet."
                    case nil: nil
                    }
                    errorMessage = stopMessage
                        ?? payer.transferBlock?.words
                        ?? "Could not prepare an Anon Inference ETH transfer quote over Tor."
                    return
                }
                saveRecord(quote: quote, recipient: recipient, status: "awaiting_eth_confirm", originTxHash: nil)
                successNotice = "Prepared an Anon Inference ETH transfer over Tor to Relay deposit \(depAddr.prefix(10))…. Confirm the quote in Funds → Anon Inference to complete."
                liveQuote = nil
                openZkAPITab?()
                return
            }

            saveRecord(quote: quote, recipient: recipient, status: initialStatus, originTxHash: originTxHash)
            liveQuote = nil
            successNotice = "Bridge submitted (\(quote.amountInFormatted) \(quote.amountInSymbol) → ~\(quote.amountOutFormatted) \(quote.amountOutSymbol), \(quote.formattedETA)). Check status below or refresh balances shortly."

            // Bounded stepped polling to catch fast 1-5s settlements as well as slower L1/L2 fills.
            scheduleBoundedStatusPolling(for: quote.requestId)
        } catch {
            if journaledPreBroadcast {
                let definitePreBroadcast = error.code == .noFunds || error.code == .walletRefused
                saveRecord(
                    quote: quote,
                    recipient: recipient,
                    status: definitePreBroadcast ? "failed" : "submitted_unconfirmed",
                    originTxHash: nil)
            }
            errorMessage = error.detail
        }
    }

    private func scheduleBoundedStatusPolling(for requestId: String) {
        pollTasks[requestId]?.cancel()
        pollTasks[requestId] = Task {
            defer { pollTasks.removeValue(forKey: requestId) }
            for delaySeconds in [3, 6, 12, 20, 30] {
                try? await Task.sleep(for: .seconds(delaySeconds))
                guard !Task.isCancelled else { return }
                let terminal = await refreshStatus(for: requestId)
                if terminal { return }
            }
        }
    }

    private func saveRecord(quote: RelayBridgeQuote, recipient: String, status: String, originTxHash: String?) {
        guard journalCorruption == nil else { return }
        let record = CrossRailBridgeJournal.Record(
            requestId: quote.requestId,
            origin: origin,
            destination: destination,
            recipient: recipient,
            amountInDisplay: "\(quote.amountInFormatted) \(quote.amountInSymbol)",
            amountOutDisplay: "\(quote.amountOutFormatted) \(quote.amountOutSymbol)",
            feeUSD: quote.formattedTotalFeeUSD,
            status: status,
            originTxHash: originTxHash)
        records.removeAll { $0.requestId == record.requestId }
        records.insert(record, at: 0)
        journal.save(records)
    }

    @discardableResult
    private func refreshStatus(for requestId: String) async -> Bool {
        guard !checkingIDs.contains(requestId) else { return false }
        let existing = records.first { $0.requestId == requestId }
        if let existing, (existing.origin == .ethereumETH || existing.destination == .ethereumETH) && (!settings.tokenTor || supervisor.phase != .running) {
            errorMessage = "Start Cloak with Tor enabled to check status for an Anon Inference ETH bridge."
            return false
        }
        checkingIDs.insert(requestId)
        defer { checkingIDs.remove(requestId) }
        do throws(RemoteStop) {
            let live = try await CrossRailBridgeClient.status(requestId: requestId, exchange: exchangeForRecord(existing))
            if let idx = records.firstIndex(where: { $0.requestId == requestId }) {
                records[idx].status = live.status
                if let inTx = live.inTxHashes.first { records[idx].originTxHash = inTx }
                if let outTx = live.txHashes.first { records[idx].destinationTxHash = outTx }
                if journalCorruption == nil {
                    journal.save(records)
                }
            }
            if live.isTerminalSuccess {
                await arcMode.refresh()
                await veniceMode.refresh()
                await wallet.refresh()
                payer.follow()
            }
            let normalized = live.status.lowercased()
            return live.isTerminalSuccess || ["failure", "failed", "refund", "refunded"].contains(normalized)
        } catch {
            errorMessage = error.detail
            return false
        }
    }
}
