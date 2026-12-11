import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct CrossRailBridgeSheet: View {
    let supervisor: Supervisor; let settings: AppSettings; let wallet: Wallet; let veniceMode: VeniceMode
    let arcMode: ArcMode; let payer: Payer; let openZkAPITab: (() -> Void)?; let onClose: () -> Void

    @State private var origin: BridgeAsset = .arcUSDC
    @State private var destination: BridgeAsset = .baseUSDC
    @State private var amountText = "5"; @State private var customRecipient = ""; @State private var useCustomRecipient = false
    @State private var quoteState: CrossRailQuoteState = .idle
    @State private var quoteTask: Task<Void, Never>?
    @State private var checkingIDs: Set<String> = []; @State private var pollTasks: [String: Task<Void, Never>] = [:]
    @State private var errorMessage: String?; @State private var successNotice: String?
    @State private var records: [CrossRailBridgeJournal.Record] = []; @State private var journalCorruption: CorruptLedgerState?

    private var journal: CrossRailBridgeJournal { CrossRailBridgeJournal(file: Places.support.appending(path: "wallet/cross-rail-bridge-journal.json")) }
    private var currentParams: CrossRailQuoteParams {
        CrossRailQuoteParams(origin: origin, destination: destination, amountText: amountText.trimmingCharacters(in: .whitespacesAndNewlines), recipient: effectiveRecipient)
    }
    private var quoting: Bool { quoteState.isQuoting }
    private var executing: Bool { quoteState.isExecuting }
    private func involvesZkAPI(origin: BridgeAsset, destination: BridgeAsset) -> Bool { origin == .ethereumETH || destination == .ethereumETH }
    private var involvesZkAPIAddress: Bool { involvesZkAPI(origin: origin, destination: destination) }
    private var needsTorRunning: Bool { (settings.tokenTor || involvesZkAPIAddress) && supervisor.phase != .running }
    private var zkAPIClearnetBlocked: Bool { involvesZkAPIAddress && !settings.tokenTor }

    private func makeExchange(useTor: Bool) -> Exchange {
        { [supervisor] request, keep in useTor ? try await supervisor.exchange(request: request, keep: keep) : try await supervisor.exchangeDirect(request: request, keep: keep) }
    }
    private func exchange(forOrigin o: BridgeAsset, destination d: BridgeAsset) -> Exchange {
        makeExchange(useTor: settings.tokenTor || involvesZkAPI(origin: o, destination: d))
    }
    private var exchange: Exchange { exchange(forOrigin: origin, destination: destination) }
    private func exchangeForRecord(_ r: CrossRailBridgeJournal.Record?) -> Exchange {
        makeExchange(useTor: settings.tokenTor || (r.map { $0.origin == .ethereumETH || $0.destination == .ethereumETH } ?? false))
    }

    private func address(for asset: BridgeAsset) -> String? {
        switch asset { case .arcUSDC: arcMode.presence.address; case .baseUSDC: veniceMode.presence.address; case .tempoUSDCe: wallet.presence.address; case .ethereumETH: payer.funding?.address }
    }
    private func balanceLabel(for asset: BridgeAsset) -> String {
        switch asset {
        case .arcUSDC: arcMode.status.map { "\($0.erc20USDC.formattedUSD) USDC" } ?? (arcMode.presence.address != nil ? "Refresh to read" : "No Arc wallet yet")
        case .baseUSDC: veniceMode.funds.map { "\($0.text) USDC" } ?? (veniceMode.presence.address != nil ? "Refresh to read" : "No Base wallet yet")
        case .tempoUSDCe: wallet.look.map { "\($0.balance.text) USDC.e" } ?? (wallet.presence.address != nil ? "Refresh to read" : "No Tempo wallet yet")
        case .ethereumETH: payer.funding.flatMap { Ether.text(wei: $0.ethBalance) } ?? (payer.funding?.address != nil ? "Refresh to read" : "Start Cloak to read")
        }
    }
    private var effectiveRecipient: String { useCustomRecipient ? customRecipient.trimmingCharacters(in: .whitespacesAndNewlines) : (address(for: destination) ?? "") }
    private var originAddress: String? { address(for: origin) }
    private var canQuote: Bool {
        settings.securityProfile == .privateCloud && settings.walletTermsAccepted && journalCorruption == nil && !needsTorRunning && !zkAPIClearnetBlocked
            && origin != destination && originAddress != nil && ArcClient.isValidEVMAddress(effectiveRecipient) && origin.parseAtomicAmount(amountText) != nil && !quoting && !executing
    }

    var body: some View {
        ActionSheetChrome(title: "Bridge", subtitle: "Move funds between Arc USDC, Venice Base USDC, Boundless Tempo USDC.e, and Anon Inference ETH.", symbol: "arrow.left.arrow.right.circle.fill", width: 620, height: 640, onDismissRequest: onClose) {
            if settings.securityProfile != .privateCloud {
                Form {
                    Section {
                        Label {
                            Text(CrossRailBridgePolicy.Violation.profileDisabled(settings.securityProfile).message)
                                .fixedSize(horizontal: false, vertical: true)
                        } icon: {
                            Image(systemName: settings.securityProfile.symbol)
                        }
                        .foregroundStyle(.orange)
                    }
                }
                .formStyle(.grouped).scrollContentBackground(.hidden)
            } else {
                Form {
                    if let c = journalCorruption {
                        Section {
                            VStack(alignment: .leading, spacing: 8) {
                                InlineNoticeBanner("Cloak couldn't read your saved bridge history on this Mac (\(c.reason)). " + (c.quarantinedFile.map { "The unreadable file was kept as \($0.lastPathComponent). " } ?? "") + "The corrupt journal stays preserved on disk until you reset it.", title: "Bridge History Quarantined", tone: .attention)
                                TMFlowLayout(spacing: 8) {
                                    if let backup = c.quarantinedFile { Button("Reveal Backup") { NSWorkspace.shared.activateFileViewerSelecting([backup]) }.controlSize(.small).fixedSize() }
                                    Button("Reset Journal & Resume") {
                                        _ = journal.acknowledgeAndResetCorruptJournal()
                                        let loaded = journal.loadChecked(); records = loaded.records; journalCorruption = loaded.corruption
                                        if loaded.corruption != nil { errorMessage = "Couldn't reset the corrupt bridge journal on disk." }
                                    }.controlSize(.small).buttonStyle(.cloakProminent).fixedSize()
                                }
                            }
                        }
                    }
                    routeSection
                    if let active = quoteState.activeQuote { quoteReviewSection(active.quote, boundParams: active.params) }
                    if let errorMessage { Section { InlineNoticeBanner(errorMessage, tone: .attention, onDismiss: { self.errorMessage = nil }) } }
                    if let successNotice { Section { InlineNoticeBanner(successNotice, tone: .ready) } }
                    if !records.isEmpty { recentTransfersSection }
                }.formStyle(.grouped).scrollContentBackground(.hidden)
            }
        } footer: {
            Text("Powered by Relay.link · 1–5s settlement · Zero arbitrary calldata").font(.caption).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button("Done", action: onClose).keyboardShortcut(.cancelAction).fixedSize().layoutPriority(1)
        }
        .textSelection(.enabled)
        .modalEditingGuard(quoting || executing || !customRecipient.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        .onAppear {
            let loaded = journal.loadChecked(); records = loaded.records; journalCorruption = loaded.corruption
            pickBestInitialOrigin()
            resumePollingForPendingRecords()
        }
        .onDisappear { quoteTask?.cancel(); quoteTask = nil; pollTasks.values.forEach { $0.cancel() }; pollTasks.removeAll() }
        .onChange(of: origin) {
            if origin == destination { destination = BridgeAsset.allCases.first { $0 != origin } ?? .baseUSDC }
            amountText = origin.defaultPresets.first ?? "5"; invalidateQuote(clearError: true)
        }
        .onChange(of: destination) { invalidateQuote(clearError: true) }
        .onChange(of: amountText) { invalidateQuote(clearError: false) }
        .onChange(of: useCustomRecipient) { invalidateQuote(clearError: true) }
        .onChange(of: customRecipient) { invalidateQuote(clearError: true) }
    }

    private var routeSection: some View {
        Section("Route & Amount") {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    Picker("From", selection: $origin) { ForEach(BridgeAsset.allCases) { Text($0.displayName).tag($0) } }.fixedSize().disabled(executing)
                    Button { let prev = origin; origin = destination; destination = prev } label: { Label("Swap", systemImage: "arrow.left.arrow.right").labelStyle(.iconOnly) }
                        .controlSize(.small).fixedSize().help("Swap source and destination rails").disabled(executing)
                    Picker("To", selection: $destination) { ForEach(BridgeAsset.allCases.filter { $0 != origin }) { Text($0.displayName).tag($0) } }.fixedSize().disabled(executing)
                }
                VStack(alignment: .leading, spacing: 8) {
                    Picker("From", selection: $origin) { ForEach(BridgeAsset.allCases) { Text($0.displayName).tag($0) } }.disabled(executing)
                    HStack(spacing: 8) {
                        Picker("To", selection: $destination) { ForEach(BridgeAsset.allCases.filter { $0 != origin }) { Text($0.displayName).tag($0) } }.disabled(executing)
                        Button { let prev = origin; origin = destination; destination = prev } label: { Label("Swap", systemImage: "arrow.left.arrow.right").labelStyle(.iconOnly) }
                            .controlSize(.small).fixedSize().layoutPriority(1).help("Swap source and destination rails").disabled(executing)
                    }
                }
            }
            LabeledContent("Available on \(origin.shortLabel)") {
                VStack(alignment: .trailing, spacing: 2) {
                    Text(balanceLabel(for: origin)).font(.callout.monospacedDigit()).foregroundStyle(originAddress == nil ? Color.orange : .primary).fixedSize(horizontal: false, vertical: true)
                    if originAddress == nil { Text("Create wallet in its rail tab first").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                }
            }
            LabeledContent("Origin gas") {
                Text(origin.gasSummary).font(.caption).foregroundStyle(origin == .baseUSDC ? Color.green : .secondary)
                    .multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true)
            }
            LabeledContent("Amount (\(origin.symbol))") {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) {
                        ForEach(origin.defaultPresets, id: \.self) { p in
                            Button(origin.isUSDStablecoin ? "$\(p)" : "\(p) ETH") { amountText = p }.controlSize(.small).buttonStyle(.cloakPush).tint(amountText == p ? .accentColor : nil).fixedSize().disabled(executing)
                        }
                        TextField("Amount", text: $amountText, prompt: Text(origin.defaultPresets[0])).labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospacedDigit()).frame(minWidth: 88, idealWidth: 108, maxWidth: 140).disabled(executing)
                    }
                    VStack(alignment: .trailing, spacing: 6) {
                        TMFlowLayout(spacing: 6) {
                            ForEach(origin.defaultPresets, id: \.self) { p in
                                Button(origin.isUSDStablecoin ? "$\(p)" : "\(p) ETH") { amountText = p }.controlSize(.small).buttonStyle(.cloakPush).tint(amountText == p ? .accentColor : nil).fixedSize().disabled(executing)
                            }
                        }
                        TextField("Amount", text: $amountText, prompt: Text(origin.defaultPresets[0])).labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospacedDigit()).frame(minWidth: 96, idealWidth: 120, maxWidth: 180).disabled(executing)
                    }
                }
            }
            Toggle(isOn: $useCustomRecipient) {
                Text("Send to a custom EVM address instead of my Cloak \(destination.shortLabel) wallet")
                    .font(.caption).fixedSize(horizontal: false, vertical: true)
            }.disabled(executing)
            if useCustomRecipient {
                LabeledContent("Recipient (0x)") {
                    TextField("Recipient address", text: $customRecipient, prompt: Text("0x…"))
                        .labelsHidden().font(.caption.monospaced()).textFieldStyle(.roundedBorder).disabled(executing)
                }
            } else {
                LabeledContent("Destination wallet") {
                    if let dest = address(for: destination) {
                        Text(dest).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                            .frame(maxWidth: 260, alignment: .trailing).help(dest)
                    } else {
                        Text("Create or open \(destination.shortLabel) wallet first, or enter a custom address")
                            .font(.caption).foregroundStyle(.orange).multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            if let note = CrossRailBridgePolicy.circleAlternativeNote(from: origin, to: destination) {
                Text(note).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if zkAPIClearnetBlocked {
                HStack(spacing: 8) {
                    Label("Bridging to or from Anon Inference (zkAPI ETH) requires Tor to be enabled so your zkAPI address is never exposed over clearnet.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button("Enable & Start Tor") { settings.tokenTor = true; _ = supervisor.send(.start) }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(settings.securityProfile == .localOnly)
                }
            } else if needsTorRunning {
                InlineStartTorBanner(message: "Start Tor to quote or bridge over Tor.", supervisor: supervisor, settings: settings)
            }
            let quoteDisabledTip: String? = quoting ? "Fetching quote…"
                : (executing ? "Bridge transfer in progress."
                    : (journalCorruption != nil ? "Reset the quarantined bridge journal above first."
                        : (zkAPIClearnetBlocked ? "Enable Tor to bridge with Anon Inference."
                            : (needsTorRunning ? "Start Cloak (Tor) first."
                                : (originAddress == nil ? "Create your \(origin.shortLabel) wallet first."
                                    : (!ArcClient.isValidEVMAddress(effectiveRecipient) ? "Enter a valid 0x destination address or create the destination wallet."
                                        : (origin.parseAtomicAmount(amountText) == nil ? "Enter a valid amount greater than 0." : nil)))))))
            HStack(spacing: 8) {
                if quoting {
                    ProgressView().controlSize(.small)
                    Text("Fetching live Relay.link quote…").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Button(quoting ? "Quoting…" : "Get Live Quote") { startFetchQuote() }.buttonStyle(.cloakProminent).fixedSize().layoutPriority(1).disabled(!canQuote)
                    .tip(quoteDisabledTip ?? "Fetch a live Relay.link bridge quote.")
            }
        }
    }

    private func quoteReviewSection(_ quote: RelayBridgeQuote, boundParams: CrossRailQuoteParams) -> some View {
        Section("Quote") {
            LabeledContent("You send") { Text("\(quote.amountInFormatted) \(quote.amountInSymbol)").font(.callout.weight(.semibold).monospacedDigit()) }
            LabeledContent("Estimated receive") { Text("\(quote.amountOutFormatted) \(quote.amountOutSymbol)").font(.callout.weight(.semibold).monospacedDigit()).foregroundStyle(.green) }
            LabeledContent("Estimated arrival") { Text(quote.formattedETA).font(.callout.monospacedDigit()) }
            LabeledContent("Relay fee + gas") {
                HStack(spacing: 6) {
                    Text(quote.formattedTotalFeeUSD).font(.callout.monospacedDigit())
                    if quote.executionKind == .baseEip3009Permit { StatusPill("Gasless", .ready).fixedSize() }
                }
            }
            if !boundParams.recipient.isEmpty { CopyableAddressRow("Recipient", value: boundParams.recipient, copyTitle: "Copy recipient address") }
            if let depAddr = quote.depositAddress { CopyableAddressRow("Relay deposit address", value: depAddr, copyTitle: "Copy deposit address") }
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "eye").foregroundStyle(.orange).padding(.top, 1).accessibilityHidden(true)
                Text(CrossRailBridgePolicy.privacyNotice(from: boundParams.origin, to: boundParams.destination)).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)
            VStack(alignment: .leading, spacing: 8) {
                if executing {
                    HStack(alignment: .top, spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text(boundParams.origin == .baseUSDC ? "Signing gasless EIP-3009 permit…" : "Signing & broadcasting on \(boundParams.origin.network.name)…")
                            .font(.callout).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                    }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        Spacer(minLength: 0)
                        Button("Discard") { invalidateQuote(clearError: false) }.fixedSize().layoutPriority(1).disabled(executing)
                        Button(boundParams.origin == .ethereumETH ? "Quote in Anon Inference…" : "Confirm & Bridge") { Task { await executeBoundQuote() } }
                            .buttonStyle(.cloakProminent).fixedSize().layoutPriority(1).disabled(executing)
                    }
                    VStack(alignment: .trailing, spacing: 6) {
                        Button(boundParams.origin == .ethereumETH ? "Quote in Anon Inference…" : "Confirm & Bridge") { Task { await executeBoundQuote() } }
                            .buttonStyle(.cloakProminent).fixedSize().disabled(executing)
                        Button("Discard") { invalidateQuote(clearError: false) }.fixedSize().disabled(executing)
                    }
                    .frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
        }
    }

    private var recentTransfersSection: some View {
        Section("Recent Transfers") {
            ForEach(records.prefix(6)) { r in
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(r.origin.shortLabel) → \(r.destination.shortLabel)").font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                        Text("\(r.amountInDisplay) → \(r.amountOutDisplay) · fee \(r.feeUSD) · \(r.createdAt.formatted(.relative(presentation: .named)))")
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit().lineLimit(2).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 6)
                    statusPill(r.status).fixedSize().layoutPriority(1)
                    Button { Task { await refreshStatus(for: r.requestId) } } label: {
                        if checkingIDs.contains(r.requestId) { ProgressView().controlSize(.mini) } else { Text("Check") }
                    }.controlSize(.small).fixedSize().layoutPriority(1).disabled(checkingIDs.contains(r.requestId))
                }
            }
        }
    }

    private func statusPill(_ status: String) -> StatusPill {
        let cleaned = status.trimmingCharacters(in: .whitespacesAndNewlines)
        switch cleaned.lowercased() {
        case "": return StatusPill("Pending", .working)
        case "success": return StatusPill("Success", .ready)
        case "failure", "failed": return StatusPill("Failed", .blocked)
        case "refund", "refunded": return StatusPill("Refunded", .attention)
        case "awaiting_eth_confirm": return StatusPill("To confirm", .attention)
        case "submitted_unconfirmed": return StatusPill("Unconfirmed", .attention)
        default: return StatusPill(cleaned.replacingOccurrences(of: "_", with: " ").capitalized, .working)
        }
    }

    private func pickBestInitialOrigin() {
        if let st = arcMode.status, st.erc20Units.units > 0 { origin = .arcUSDC; destination = .baseUSDC }
        else if let f = veniceMode.funds, f.units > 0 { origin = .baseUSDC; destination = .tempoUSDCe }
        else if let b = wallet.look?.balance, b.units > 0 { origin = .tempoUSDCe; destination = .baseUSDC }
        else if let w = payer.funding?.ethBalance, (Decimal(string: w) ?? 0) > 0 { origin = .ethereumETH; destination = .baseUSDC }
    }

    private func invalidateQuote(clearError: Bool) {
        guard !executing else { return }
        quoteTask?.cancel(); quoteTask = nil
        quoteState = .idle
        if clearError { errorMessage = nil }
    }

    private func resumePollingForPendingRecords() {
        for r in records.prefix(6) {
            let st = r.status.lowercased()
            if ["submitted_unconfirmed", "awaiting_eth_confirm", "submitted", "pending", "waiting"].contains(st) {
                if (r.origin == .ethereumETH || r.destination == .ethereumETH) && (!settings.tokenTor || supervisor.phase != .running) { continue }
                scheduleBoundedStatusPolling(for: r.requestId)
            }
        }
    }

    private func startFetchQuote() {
        guard !executing else { return }
        let params = currentParams
        guard let userAddr = address(for: params.origin), let atomic = params.origin.parseAtomicAmount(params.amountText) else { return }
        quoteTask?.cancel()
        errorMessage = nil; successNotice = nil
        let quoteID = quoteState.beginQuoting(params)
        let ex = exchange(forOrigin: params.origin, destination: params.destination)
        quoteTask = Task {
            do throws(RemoteStop) {
                let quote = try await CrossRailBridgeClient.quote(from: params.origin, to: params.destination, user: userAddr, recipient: params.recipient, amountAtomic: atomic, exchange: ex)
                guard !Task.isCancelled else { return }
                switch CrossRailBridgePolicy.validate(quote: quote, origin: params.origin, destination: params.destination, profile: settings.securityProfile, spendPolicy: AppSettings.spendPolicy(in: .standard)) {
                case .success:
                    _ = quoteState.acceptQuote(quote, id: quoteID, params: params)
                case .failure(let v):
                    if quoteState.failQuoting(id: quoteID) { errorMessage = v.message }
                }
            } catch {
                if !Task.isCancelled, quoteState.failQuoting(id: quoteID) { errorMessage = error.detail }
            }
        }
    }

    private func executeBoundQuote() async {
        guard journalCorruption == nil else { errorMessage = "Bridge history is quarantined. Reset the corrupt journal before starting a new bridge."; return }
        let bound: (id: UUID, params: CrossRailQuoteParams, quote: RelayBridgeQuote)
        switch quoteState.beginExecuting(currentParams: currentParams) {
        case .success(let b): bound = b
        case .failure(let reason): errorMessage = reason.message; return
        }
        let params = bound.params, quote = bound.quote
        let needsZkTor = involvesZkAPI(origin: params.origin, destination: params.destination)
        if needsZkTor && !settings.tokenTor {
            quoteState = .idle; errorMessage = "Bridging to or from Anon Inference (zkAPI ETH) requires Tor to stay enabled."; return
        }
        if (settings.tokenTor || needsZkTor) && supervisor.phase != .running {
            quoteState = .idle; errorMessage = "Start Cloak (Tor) before submitting this bridge."; return
        }
        if case .failure(let v) = CrossRailBridgePolicy.validate(quote: quote, origin: params.origin, destination: params.destination, profile: settings.securityProfile, spendPolicy: AppSettings.spendPolicy(in: .standard)) {
            quoteState = .idle; errorMessage = v.message; return
        }
        do {
            try await OwnerAuth.authenticateForSigning(reason: "Authenticate to sign and submit your \(params.origin.shortLabel) → \(params.destination.shortLabel) bridge transfer.")
        } catch {
            quoteState = .idle
            if error != .cancelled { errorMessage = error.localizedDescription }
            return
        }
        let ex = exchange(forOrigin: params.origin, destination: params.destination)
        errorMessage = nil; successNotice = nil
        var journaled = false
        defer { if quoteState.isExecuting { quoteState = .idle } }
        do throws(RemoteStop) {
            var originTxHash: String?; var initialStatus = "submitted"
            switch params.origin {
            case .arcUSDC, .tempoUSDCe:
                guard let dep = quote.depositAddress, let micros = params.origin.parseStablecoinMicros(params.amountText) else {
                    errorMessage = params.origin == .arcUSDC ? "Missing Arc deposit target or invalid USDC amount." : "Missing Tempo deposit target or invalid USDC.e amount."; return
                }
                saveRecord(quote: quote, params: params, status: "submitting", originTxHash: nil); journaled = true
                if params.origin == .arcUSDC {
                    originTxHash = try await CrossRailBridgeClient.executeArcDeposit(to: dep, amountMicros: micros, key: { try ArcWalletKeychain.key() }, exchange: ex).txHash
                    await arcMode.refresh()
                } else {
                    originTxHash = try await CrossRailBridgeClient.executeTempoDeposit(to: dep, amountMicros: micros, key: { try WalletKeychain.key() }, exchange: ex).txHash
                    await wallet.refresh()
                }
            case .baseUSDC:
                guard let permit = quote.basePermit, let micros = params.origin.parseStablecoinMicros(params.amountText) else { errorMessage = "Missing Base EIP-3009 permit payload or invalid USDC amount."; return }
                saveRecord(quote: quote, params: params, status: "submitting", originTxHash: nil); journaled = true
                initialStatus = try await CrossRailBridgeClient.executeBasePermit(requestId: quote.requestId, permit: permit, amountMicros: micros, key: { try VeniceWalletKeychain.key() }, exchange: ex).status
                await veniceMode.refresh()
            case .ethereumETH:
                guard let dep = quote.depositAddress else { errorMessage = "Missing Relay Ethereum deposit address."; return }
                await payer.quoteTransfer(to: dep, wei: quote.amountInAtomic)
                guard payer.transferBlock == nil, payer.stop == nil, let review = payer.review, case .transfer = review else {
                    let msg: String? = switch payer.stop { case .quote(let s), .approve(let s): s.detail; case .unread: "Anon Inference wallet hasn't finished loading yet."; case nil: nil }
                    errorMessage = msg ?? payer.transferBlock?.words ?? "Could not prepare an Anon Inference ETH transfer quote over Tor."; return
                }
                saveRecord(quote: quote, params: params, status: "awaiting_eth_confirm", originTxHash: nil)
                successNotice = "Prepared an Anon Inference ETH transfer over Tor to Relay deposit \(dep.prefix(10))…. Confirm the quote in Funds → Anon Inference to complete; Cloak will poll Relay status automatically."
                quoteState = .idle
                scheduleBoundedStatusPolling(for: quote.requestId)
                openZkAPITab?(); return
            }
            saveRecord(quote: quote, params: params, status: initialStatus, originTxHash: originTxHash)
            quoteState = .idle
            successNotice = "Bridge submitted (\(quote.amountInFormatted) \(quote.amountInSymbol) → ~\(quote.amountOutFormatted) \(quote.amountOutSymbol), \(quote.formattedETA)). Check status below or refresh balances shortly."
            scheduleBoundedStatusPolling(for: quote.requestId)
        } catch {
            if journaled {
                let unconfirmed = error.code != .noFunds && error.code != .walletRefused
                saveRecord(quote: quote, params: params, status: unconfirmed ? "submitted_unconfirmed" : "failed", originTxHash: nil)
                if unconfirmed {
                    scheduleBoundedStatusPolling(for: quote.requestId)
                    errorMessage = "\(error.detail) Because submission may have broadcast, Cloak marked this transfer as unconfirmed and is checking Relay status before you retry."
                    return
                }
            }
            errorMessage = error.detail
        }
    }

    private func scheduleBoundedStatusPolling(for requestId: String) {
        pollTasks[requestId]?.cancel()
        pollTasks[requestId] = Task {
            defer { pollTasks.removeValue(forKey: requestId) }
            for delay in [3, 6, 12, 20, 30] {
                try? await Task.sleep(for: .seconds(delay)); guard !Task.isCancelled else { return }
                if await refreshStatus(for: requestId) { return }
            }
        }
    }

    private func saveRecord(quote: RelayBridgeQuote, params: CrossRailQuoteParams, status: String, originTxHash: String?) {
        guard journalCorruption == nil else { return }
        let r = CrossRailBridgeJournal.Record(
            requestId: quote.requestId, origin: params.origin, destination: params.destination, recipient: params.recipient,
            amountInDisplay: "\(quote.amountInFormatted) \(quote.amountInSymbol)", amountOutDisplay: "\(quote.amountOutFormatted) \(quote.amountOutSymbol)",
            feeUSD: quote.formattedTotalFeeUSD, status: status, originTxHash: originTxHash)
        records.removeAll { $0.requestId == r.requestId }; records.insert(r, at: 0); journal.save(records)
    }

    @discardableResult
    private func refreshStatus(for requestId: String) async -> Bool {
        guard !checkingIDs.contains(requestId) else { return false }
        let existing = records.first { $0.requestId == requestId }
        if let existing, (existing.origin == .ethereumETH || existing.destination == .ethereumETH) && (!settings.tokenTor || supervisor.phase != .running) {
            errorMessage = "Start Cloak with Tor enabled to check status for an Anon Inference ETH bridge."; return false
        }
        checkingIDs.insert(requestId); defer { checkingIDs.remove(requestId) }
        do throws(RemoteStop) {
            let live = try await CrossRailBridgeClient.status(requestId: requestId, exchange: exchangeForRecord(existing))
            if let idx = records.firstIndex(where: { $0.requestId == requestId }) {
                records[idx].status = live.status
                if let inTx = live.inTxHashes.first { records[idx].originTxHash = inTx }
                if let outTx = live.txHashes.first { records[idx].destinationTxHash = outTx }
                if journalCorruption == nil { journal.save(records) }
            }
            if live.isTerminalSuccess { await arcMode.refresh(); await veniceMode.refresh(); await wallet.refresh(); payer.follow() }
            return live.isTerminalSuccess || ["failure", "failed", "refund", "refunded"].contains(live.status.lowercased())
        } catch { errorMessage = error.detail; return false }
    }
}
