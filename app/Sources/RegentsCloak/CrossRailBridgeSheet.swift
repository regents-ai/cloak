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
    @State private var quoteExpiresAtUnix: Int64?
    @State private var quoteTask: Task<Void, Never>?
    @State private var checkingIDs: Set<String> = []; @State private var pollTasks: [String: Task<Void, Never>] = [:]
    @State private var errorMessage: String?; @State private var successNotice: String?; @State private var successNoticeTone: Tone = .attention
    @State private var records: [CrossRailBridgeJournal.Record] = []; @State private var journalCorruption: CorruptLedgerState?
    @State private var transfersLimit = 6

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

    private func exchange(forOrigin o: BridgeAsset, destination d: BridgeAsset) -> Exchange {
        supervisor.tokenExchange(useTor: settings.tokenTor || involvesZkAPI(origin: o, destination: d))
    }

    private func address(for asset: BridgeAsset) -> String? {
        switch asset { case .arcUSDC: arcMode.presence.address; case .baseUSDC: veniceMode.presence.address; case .tempoUSDCe: wallet.presence.address; case .ethereumETH: payer.funding?.address }
    }
    private func balanceLabel(for asset: BridgeAsset) -> String {
        switch asset {
        case .arcUSDC: arcMode.status.map { "\($0.erc20USDC.formattedUSD) USDC" } ?? (arcMode.presence.address != nil ? "Refresh to read" : "No Arc wallet yet")
        case .baseUSDC:
            veniceMode.funds.map { $0.usdcText }
                ?? (veniceMode.presence.address != nil ? "Refresh to read" : "No Base wallet yet")
        case .tempoUSDCe:
            wallet.look.map { $0.balance.text }
                ?? (wallet.presence.address != nil ? "Refresh to read" : "No Tempo wallet yet")
        case .ethereumETH: payer.funding.flatMap { Ether.text(wei: $0.ethBalance) } ?? (payer.funding?.address != nil ? "Refresh to read" : "Start Cloak to read")
        }
    }
    private var effectiveRecipient: String { useCustomRecipient ? customRecipient.trimmingCharacters(in: .whitespacesAndNewlines) : (address(for: destination) ?? "") }
    private var originAddress: String? { address(for: origin) }
    private var amountExceedsOriginBalance: Bool {
        let micros: UInt64? = switch origin {
        case .arcUSDC: arcMode.status?.erc20USDC.microUnits
        case .baseUSDC: veniceMode.funds?.units
        case .tempoUSDCe: wallet.look?.balance.units
        case .ethereumETH: nil
        }
        return origin.exceedsOriginBalance(amountText, availableMicros: micros, availableWei: payer.funding?.ethBalance)
    }
    private var canQuote: Bool {
        settings.effectiveSecurityProfile == .privateCloud && settings.walletTermsAccepted && journalCorruption == nil && !needsTorRunning && !zkAPIClearnetBlocked
            && origin != destination && originAddress != nil && ArcClient.isValidEVMAddress(effectiveRecipient)
            && origin.isValidAmount(amountText) && !amountExceedsOriginBalance && !quoting && !executing
    }

    var body: some View {
        ActionSheetChrome(title: "Bridge", subtitle: "Move funds between Arc USDC, Venice Base USDC, Boundless Tempo USDC.e, and Anon Inference ETH.", symbol: "arrow.left.arrow.right.circle.fill", width: 620, height: 640, onDismissRequest: onClose) {
            if settings.effectiveSecurityProfile != .privateCloud {
                Form {
                    Section {
                        Label(CrossRailBridgePolicy.Violation.profileDisabled(settings.effectiveSecurityProfile).message, systemImage: settings.effectiveSecurityProfile.symbol)
                            .fixedSize(horizontal: false, vertical: true).foregroundStyle(.orange)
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
                    if let successNotice { Section { InlineNoticeBanner(successNotice, tone: successNoticeTone) } }
                    if !records.isEmpty { recentTransfersSection }
                }.formStyle(.grouped).scrollContentBackground(.hidden)
            }
        } footer: {
            Text("Powered by Relay.link · 1–5s settlement · Zero arbitrary calldata").font(.caption).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button("Done", action: onClose).keyboardShortcut(.cancelAction).fixedSize().layoutPriority(1)
        }
        .textSelection(.enabled)
        .modalEditingGuard(quoting || executing || quoteState.activeQuote != nil || !customRecipient.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        .onAppear {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if let ov = BreakUIStore.shared.cloudBridgeOverlay {
                records = ov.records; errorMessage = ov.error; successNotice = ov.notice; journalCorruption = nil
                pickBestInitialOrigin()
                return
            }
            #endif
            let loaded = journal.loadChecked(); records = loaded.records; journalCorruption = loaded.corruption
            pickBestInitialOrigin()
            resumePollingForPendingRecords()
        }
        .onDisappear { cancelAllTasks() }
        .onChange(of: origin) {
            if origin == destination { destination = BridgeAsset.allCases.first { $0 != origin } ?? .baseUSDC }
            amountText = origin.defaultPresets.first ?? "5"; invalidateQuote(clearError: true)
        }
        .onChange(of: destination) { invalidateQuote(clearError: true) }
        .onChange(of: amountText) { invalidateQuote(clearError: false) }
        .onChange(of: useCustomRecipient) { invalidateQuote(clearError: true) }
        .onChange(of: customRecipient) { invalidateQuote(clearError: true) }
        .onChange(of: settings.effectiveSecurityProfile) { _, next in
            guard next != .privateCloud else { return }
            cancelAllTasks()
            if !executing { quoteState = .idle; quoteExpiresAtUnix = nil }
        }
    }

    private var routeSection: some View {
        Section("Route & Amount") {
            let fromPicker = Picker("From", selection: $origin) { ForEach(BridgeAsset.allCases) { Text($0.displayName).tag($0) } }.disabled(executing)
            let toPicker = Picker("To", selection: $destination) { ForEach(BridgeAsset.allCases.filter { $0 != origin }) { Text($0.displayName).tag($0) } }.disabled(executing)
            let swapButton = Button { let prev = origin; origin = destination; destination = prev } label: { Label("Swap", systemImage: "arrow.left.arrow.right").labelStyle(.iconOnly) }
                .controlSize(.small).fixedSize().help("Swap source and destination rails").disabled(executing)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { fromPicker.fixedSize(); swapButton; toPicker.fixedSize() }
                VStack(alignment: .leading, spacing: 8) { fromPicker; HStack(spacing: 8) { toPicker; swapButton.layoutPriority(1) } }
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
                let presets = ForEach(origin.defaultPresets, id: \.self) { p in
                    Button(origin.isUSDStablecoin ? "$\(p)" : "\(p) ETH") { amountText = p }.controlSize(.small).buttonStyle(.cloakPush).tint(amountText == p ? .accentColor : nil).fixedSize().disabled(executing)
                }
                let field = TextField("Amount", text: $amountText, prompt: Text(origin.defaultPresets[0])).labelsHidden().textFieldStyle(.roundedBorder).multilineTextAlignment(.leading).font(.callout.monospacedDigit()).disabled(executing)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) { presets; field.frame(minWidth: 88, idealWidth: 108, maxWidth: 140) }
                    VStack(alignment: .trailing, spacing: 6) { TMFlowLayout(spacing: 6) { presets }; field.frame(minWidth: 96, idealWidth: 120, maxWidth: 180) }
                }
            }
            Toggle(isOn: $useCustomRecipient) {
                Text("Send to a custom EVM address instead of my Cloak \(destination.shortLabel) wallet")
                    .font(.caption).fixedSize(horizontal: false, vertical: true)
            }.disabled(executing)
            if useCustomRecipient {
                LabeledContent("Recipient (0x)") {
                    TextField("Recipient address", text: $customRecipient, prompt: Text("0x…"))
                        .labelsHidden().font(.caption.monospaced()).textFieldStyle(.roundedBorder).multilineTextAlignment(.leading).disabled(executing)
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
                    Button("Enable & Start Tor") { settings.tokenTor = true; _ = supervisor.send(.start) }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(settings.effectiveSecurityProfile == .localOnly)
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
                                        : (!origin.isValidAmount(amountText) ? "Enter a valid amount greater than 0."
                                            : (amountExceedsOriginBalance ? (origin.requiresNativeGasReserve ? "Amount exceeds spendable \(origin.shortLabel) balance (leave ~$0.01 for gas)." : "Amount exceeds available \(origin.shortLabel) balance.") : nil))))))))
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
        TimelineView(.periodic(from: .now, by: 1)) { ctx in
            let now = Int64(ctx.date.timeIntervalSince1970)
            let rem = quoteExpiresAtUnix.map { max(0, $0 - now) } ?? 60
            let expired = rem == 0
            Section("Quote") {
                LabeledContent("You send") { Text(verbatim: "\(quote.amountInFormatted) \(quote.amountInSymbol)").font(.callout.weight(.semibold).monospacedDigit()) }
                LabeledContent("Estimated receive") { Text(verbatim: "\(quote.amountOutFormatted) \(quote.amountOutSymbol)").font(.callout.weight(.semibold).monospacedDigit()).foregroundStyle(.green) }
                LabeledContent("Estimated arrival") { Text(verbatim: quote.formattedETA).font(.callout.monospacedDigit()) }
                LabeledContent("Relay fee + gas") {
                    VStack(alignment: .trailing, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(verbatim: quote.formattedTotalFeeUSD).font(.callout.monospacedDigit())
                            if quote.executionKind == .baseEip3009Permit { CalmStatusLabel("Gasless", .ready, truncatable: false, sep: true) }
                        }
                        if let detail = quote.feeDetailSummary { Text(verbatim: detail).font(.caption2).foregroundStyle(.secondary).monospacedDigit() }
                    }
                }
                LabeledContent("Quote expires") {
                    Text(expired ? "Expired — fetch a fresh quote" : "In \(rem)s").font(.callout.monospacedDigit()).foregroundStyle(expired ? .red : .secondary)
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
                    let primaryAction = Button(expired ? "Refresh Quote" : (boundParams.origin == .ethereumETH ? "Quote in Anon Inference…" : "Confirm & Bridge")) {
                        if expired { startFetchQuote() } else { Task { await executeBoundQuote() } }
                    }.buttonStyle(.cloakProminent).fixedSize().disabled(expired ? !canQuote : (executing || needsTorRunning || zkAPIClearnetBlocked || journalCorruption != nil || amountExceedsOriginBalance))
                    TMFlowLayout(spacing: 8) {
                        Button("Discard") { invalidateQuote(clearError: false) }.fixedSize().disabled(executing)
                        primaryAction
                    }
                    .frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
        }
    }

    private var recentTransfersSection: some View {
        Section("Recent Transfers") {
            ForEach(records.prefix(transfersLimit)) { r in
                let refHash = r.originTxHash ?? r.destinationTxHash ?? r.requestId
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(r.origin.shortLabel) → \(r.destination.shortLabel)").font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                        Text(verbatim: "\(r.amountInDisplay) → \(r.amountOutDisplay) · fee \(r.feeUSD) · \(CloakDateFormat.relative(r.createdAt))")
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit().lineLimit(2).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 6)
                    CopyButton("Copy transfer reference", side: 20, text: refHash).help(refHash)
                    statusLabel(r.status).layoutPriority(1)
                    Button { Task { await refreshStatus(for: r.requestId) } } label: {
                        if checkingIDs.contains(r.requestId) { ProgressView().controlSize(.mini) } else { Text("Check") }
                    }.controlSize(.small).fixedSize().layoutPriority(1).disabled(checkingIDs.contains(r.requestId))
                }
            }
            if records.count > 6 {
                PagedListFooter(total: records.count, visible: $transfersLimit, step: 6, style: .pushFullWidth)
            }
        }
    }

    private func statusLabel(_ status: String) -> CalmStatusLabel {
        let cleaned = status.trimmingCharacters(in: .whitespacesAndNewlines)
        switch cleaned.lowercased() {
        case "": return CalmStatusLabel("Pending", .working, truncatable: false)
        case "success": return CalmStatusLabel("Success", .ready, truncatable: false)
        case "failure", "failed": return CalmStatusLabel("Failed", .blocked, truncatable: false)
        case "refund", "refunded": return CalmStatusLabel("Refunded", .attention, truncatable: false)
        case "awaiting_eth_confirm": return CalmStatusLabel("To confirm", .attention, truncatable: false)
        case "submitting", "submitted_unconfirmed": return CalmStatusLabel("Unconfirmed", .attention, truncatable: false)
        default: return CalmStatusLabel(cleaned.replacingOccurrences(of: "_", with: " ").capitalized, .working, truncatable: false)
        }
    }

    private func pickBestInitialOrigin() {
        if let st = arcMode.status, st.erc20Units.units > 0 { origin = .arcUSDC; destination = .baseUSDC }
        else if let f = veniceMode.funds, f.units > 0 { origin = .baseUSDC; destination = .tempoUSDCe }
        else if let b = wallet.look?.balance, b.units > 0 { origin = .tempoUSDCe; destination = .baseUSDC }
        else if let w = payer.funding?.ethBalance, (Decimal(string: w) ?? 0) > 0 { origin = .ethereumETH; destination = .baseUSDC }
    }

    private func cancelAllTasks() {
        quoteTask?.cancel(); quoteTask = nil
        pollTasks.values.forEach { $0.cancel() }; pollTasks.removeAll()
    }

    private func invalidateQuote(clearError: Bool) {
        guard !executing else { return }
        quoteTask?.cancel(); quoteTask = nil
        quoteState = .idle; quoteExpiresAtUnix = nil
        if clearError { errorMessage = nil }
    }

    private func resumePollingForPendingRecords() {
        for r in records.prefix(6) {
            let st = r.status.lowercased()
            if ["submitting", "submitted_unconfirmed", "awaiting_eth_confirm", "submitted", "pending", "waiting"].contains(st) {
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
                switch CrossRailBridgePolicy.validate(quote: quote, origin: params.origin, destination: params.destination, profile: settings.effectiveSecurityProfile, spendPolicy: AppSettings.spendPolicy(in: .standard)) {
                case .success:
                    if quoteState.acceptQuote(quote, id: quoteID, params: params) {
                        let baseExp = Int64(Date().timeIntervalSince1970) + Int64(CrossRailQuoteState.maxQuoteAgeSeconds)
                        let permitCap = quote.basePermit.map { Int64(min($0.validBefore, UInt64(Int64.max))) }
                        quoteExpiresAtUnix = permitCap.map { min(baseExp, $0) } ?? baseExp
                    }
                case .failure(let v):
                    if quoteState.failQuoting(id: quoteID) { errorMessage = v.message }
                }
            } catch {
                if !Task.isCancelled, quoteState.failQuoting(id: quoteID) { errorMessage = error.detail }
            }
        }
    }

    private func validateExecutionPosture(quote: RelayBridgeQuote, params: CrossRailQuoteParams) -> String? {
        guard journalCorruption == nil else {
            return "Bridge history is quarantined. Reset the corrupt journal before starting a new bridge."
        }
        guard settings.walletTermsAccepted else {
            return "Accept wallet terms before submitting a bridge transfer."
        }
        let needsZkTor = involvesZkAPI(origin: params.origin, destination: params.destination)
        if needsZkTor && !settings.tokenTor {
            return "Bridging to or from Anon Inference (zkAPI ETH) requires Tor to stay enabled."
        }
        if (settings.tokenTor || needsZkTor) && supervisor.phase != .running {
            return "Start Cloak (Tor) before submitting this bridge."
        }
        if case .failure(let v) = CrossRailBridgePolicy.validate(
            quote: quote,
            origin: params.origin,
            destination: params.destination,
            profile: settings.effectiveSecurityProfile,
            spendPolicy: AppSettings.spendPolicy(in: .standard)
        ) {
            return v.message
        }
        guard address(for: params.origin) != nil else {
            return "Create your \(params.origin.shortLabel) wallet first."
        }
        return nil
    }

    private func executeBoundQuote() async {
        guard journalCorruption == nil else { errorMessage = "Bridge history is quarantined. Reset the corrupt journal before starting a new bridge."; return }
        let bound: (id: UUID, params: CrossRailQuoteParams, quote: RelayBridgeQuote)
        switch quoteState.beginExecuting(currentParams: currentParams) {
        case .success(let b): bound = b
        case .failure(let reason): errorMessage = reason.message; return
        }
        let params = bound.params, quote = bound.quote
        if records.contains(where: { $0.requestId == quote.requestId && !["failed", "failure"].contains($0.status.lowercased()) }) {
            quoteState = .idle
            errorMessage = "This bridge request (\(quote.requestId)) was already submitted. Check status below before requesting a new quote."
            return
        }
        if let blocked = validateExecutionPosture(quote: quote, params: params) {
            quoteState = .idle; errorMessage = blocked; return
        }
        do {
            try await OwnerAuth.authenticateForSigning(reason: "Authenticate to sign and submit your \(params.origin.shortLabel) → \(params.destination.shortLabel) bridge transfer.", bypassGrace: true)
        } catch {
            quoteState = .idle
            if error != .cancelled { errorMessage = error.localizedDescription }
            return
        }
        guard currentParams == params else {
            quoteState = .idle; errorMessage = CrossRailQuoteState.ExecutionRejection.inputsChanged.message; return
        }
        if let blocked = validateExecutionPosture(quote: quote, params: params) {
            quoteState = .idle; errorMessage = blocked; return
        }
        if let exp = quoteExpiresAtUnix, Int64(Date().timeIntervalSince1970) >= exp {
            quoteState = .idle; quoteExpiresAtUnix = nil; errorMessage = CrossRailQuoteState.ExecutionRejection.expired.message; return
        }
        if let permit = quote.basePermit, UInt64(max(0, Date().timeIntervalSince1970)) >= permit.validBefore {
            quoteState = .idle; quoteExpiresAtUnix = nil; errorMessage = CrossRailQuoteState.ExecutionRejection.permitExpired.message; return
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
                guard saveRecordForPreBroadcast(quote: quote, params: params, status: "submitting") else { return }
                journaled = true
                if params.origin == .arcUSDC {
                    originTxHash = try await CrossRailBridgeClient.executeArcDeposit(to: dep, amountMicros: micros, key: { try ArcWalletKeychain.key() }, exchange: ex).txHash
                    await arcMode.refresh()
                } else {
                    originTxHash = try await CrossRailBridgeClient.executeTempoDeposit(to: dep, amountMicros: micros, key: { try WalletKeychain.key() }, exchange: ex).txHash
                    await wallet.refresh()
                }
            case .baseUSDC:
                guard let permit = quote.basePermit, let micros = params.origin.parseStablecoinMicros(params.amountText) else { errorMessage = "Missing Base EIP-3009 permit payload or invalid USDC amount."; return }
                guard saveRecordForPreBroadcast(quote: quote, params: params, status: "submitting") else { return }
                journaled = true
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
                successNoticeTone = .attention
                successNotice = "Prepared an Anon Inference ETH transfer over Tor to Relay deposit \(dep.prefix(10))…. Confirm the quote in Funds → Anon Inference to complete; Cloak will poll Relay status automatically."
                quoteState = .idle
                scheduleBoundedStatusPolling(for: quote.requestId)
                openZkAPITab?(); return
            }
            saveRecord(quote: quote, params: params, status: initialStatus, originTxHash: originTxHash)
            quoteState = .idle
            let isSettled = initialStatus.lowercased() == "success"
            successNoticeTone = isSettled ? .ready : .attention
            successNotice = isSettled
                ? "Bridge settled (\(quote.amountInFormatted) \(quote.amountInSymbol) → \(quote.amountOutFormatted) \(quote.amountOutSymbol))."
                : "Bridge submitted — awaiting settlement (\(quote.amountInFormatted) \(quote.amountInSymbol) → ~\(quote.amountOutFormatted) \(quote.amountOutSymbol), \(quote.formattedETA)). Check status below before retrying."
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

    private func persistRecords() {
        guard journalCorruption == nil else { return }
        do { try journal.saveChecked(records) }
        catch { errorMessage = "Couldn't save bridge history on disk: \(error.localizedDescription)" }
    }

    private func saveRecordForPreBroadcast(quote: RelayBridgeQuote, params: CrossRailQuoteParams, status: String) -> Bool {
        guard journalCorruption == nil else { return false }
        let r = CrossRailBridgeJournal.Record(
            requestId: quote.requestId, origin: params.origin, destination: params.destination, recipient: params.recipient,
            amountInDisplay: "\(quote.amountInFormatted) \(quote.amountInSymbol)", amountOutDisplay: "\(quote.amountOutFormatted) \(quote.amountOutSymbol)",
            feeUSD: quote.formattedTotalFeeUSD, status: status, originTxHash: nil)
        let previous = records
        records.removeAll { $0.requestId == r.requestId }; records.insert(r, at: 0)
        do {
            try journal.saveChecked(records)
            return true
        } catch {
            records = previous
            errorMessage = "Couldn't save pre-broadcast bridge recovery record on disk, so nothing was sent: \(error.localizedDescription)"
            return false
        }
    }

    private func saveRecord(quote: RelayBridgeQuote, params: CrossRailQuoteParams, status: String, originTxHash: String?) {
        guard journalCorruption == nil else { return }
        let r = CrossRailBridgeJournal.Record(
            requestId: quote.requestId, origin: params.origin, destination: params.destination, recipient: params.recipient,
            amountInDisplay: "\(quote.amountInFormatted) \(quote.amountInSymbol)", amountOutDisplay: "\(quote.amountOutFormatted) \(quote.amountOutSymbol)",
            feeUSD: quote.formattedTotalFeeUSD, status: status, originTxHash: originTxHash)
        records.removeAll { $0.requestId == r.requestId }; records.insert(r, at: 0); persistRecords()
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
            let ex = existing.map { exchange(forOrigin: $0.origin, destination: $0.destination) } ?? supervisor.tokenExchange(useTor: settings.tokenTor)
            let live = try await CrossRailBridgeClient.status(requestId: requestId, exchange: ex)
            if let idx = records.firstIndex(where: { $0.requestId == requestId }) {
                records[idx].status = live.status
                if let inTx = live.inTxHashes.first { records[idx].originTxHash = inTx }
                if let outTx = live.txHashes.first { records[idx].destinationTxHash = outTx }
                persistRecords()
            }
            if live.isTerminalSuccess { await arcMode.refresh(); await veniceMode.refresh(); await wallet.refresh(); payer.follow() }
            return live.isTerminalSuccess || ["failure", "failed", "refund", "refunded"].contains(live.status.lowercased())
        } catch { errorMessage = error.detail; return false }
    }
}
