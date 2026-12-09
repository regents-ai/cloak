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
    @State private var liveQuote: RelayBridgeQuote?; @State private var quotedRecipient: String?; @State private var quoting = false; @State private var executing = false
    @State private var checkingIDs: Set<String> = []; @State private var pollTasks: [String: Task<Void, Never>] = [:]
    @State private var errorMessage: String?; @State private var successNotice: String?
    @State private var records: [CrossRailBridgeJournal.Record] = []; @State private var journalCorruption: CorruptLedgerState?

    private var journal: CrossRailBridgeJournal { CrossRailBridgeJournal(file: Places.support.appending(path: "wallet/cross-rail-bridge-journal.json")) }
    private var involvesZkAPIAddress: Bool { origin == .ethereumETH || destination == .ethereumETH }
    private var needsTorRunning: Bool { (settings.tokenTor || involvesZkAPIAddress) && supervisor.phase != .running }
    private var zkAPIClearnetBlocked: Bool { involvesZkAPIAddress && !settings.tokenTor }

    private func makeExchange(useTor: Bool) -> Exchange {
        { [supervisor] request, keep in useTor ? try await supervisor.exchange(request: request, keep: keep) : try await supervisor.exchangeDirect(request: request, keep: keep) }
    }
    private var exchange: Exchange { makeExchange(useTor: settings.tokenTor || involvesZkAPIAddress) }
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
        ActionSheetChrome(title: "Bridge", subtitle: "Move funds between Arc USDC, Venice Base USDC, Boundless Tempo USDC.e, and Anon Inference ETH.", symbol: "arrow.left.arrow.right.circle.fill", width: 620, height: 640) {
            if settings.securityProfile != .privateCloud {
                Form { Section { Label(CrossRailBridgePolicy.Violation.profileDisabled(settings.securityProfile).message, systemImage: settings.securityProfile.symbol).foregroundStyle(.orange) } }
                    .formStyle(.grouped).scrollContentBackground(.hidden)
            } else {
                Form {
                    if let c = journalCorruption {
                        Section {
                            VStack(alignment: .leading, spacing: 8) {
                                InlineNoticeBanner("Cloak couldn't read your saved bridge history on this Mac (\(c.reason)). " + (c.quarantinedFile.map { "The unreadable file was kept as \($0.lastPathComponent). " } ?? "") + "The corrupt journal stays preserved on disk until you reset it.", title: "Bridge History Quarantined", tone: .attention)
                                HStack(spacing: 8) {
                                    if let backup = c.quarantinedFile { Button("Reveal Backup") { NSWorkspace.shared.activateFileViewerSelecting([backup]) }.controlSize(.small) }
                                    Button("Reset Journal & Resume") {
                                        _ = journal.acknowledgeAndResetCorruptJournal()
                                        let loaded = journal.loadChecked(); records = loaded.records; journalCorruption = loaded.corruption
                                        if loaded.corruption != nil { errorMessage = "Couldn't reset the corrupt bridge journal on disk." }
                                    }.controlSize(.small).buttonStyle(.cloakProminent)
                                }
                            }
                        }
                    }
                    routeSection
                    if let quote = liveQuote { quoteReviewSection(quote) }
                    if let errorMessage { Section { InlineNoticeBanner(errorMessage, tone: .attention, onDismiss: { self.errorMessage = nil }) } }
                    if let successNotice { Section { InlineNoticeBanner(successNotice, tone: .ready) } }
                    if !records.isEmpty { recentTransfersSection }
                }.formStyle(.grouped).scrollContentBackground(.hidden)
            }
        } footer: {
            Text("Powered by Relay.link · 1–5s settlement · Zero arbitrary calldata").font(.caption).foregroundStyle(.secondary)
            Spacer(minLength: 0)
            Button("Done", action: onClose).keyboardShortcut(.cancelAction)
        }
        .textSelection(.enabled)
        .onAppear { let loaded = journal.loadChecked(); records = loaded.records; journalCorruption = loaded.corruption; pickBestInitialOrigin() }
        .onDisappear { pollTasks.values.forEach { $0.cancel() }; pollTasks.removeAll() }
        .onChange(of: origin) {
            if origin == destination { destination = BridgeAsset.allCases.first { $0 != origin } ?? .baseUSDC }
            amountText = origin.defaultPresets.first ?? "5"; liveQuote = nil; quotedRecipient = nil; errorMessage = nil
        }
        .onChange(of: destination) { liveQuote = nil; quotedRecipient = nil; errorMessage = nil }
        .onChange(of: amountText) { liveQuote = nil; quotedRecipient = nil }
        .onChange(of: useCustomRecipient) { liveQuote = nil; quotedRecipient = nil; errorMessage = nil }
        .onChange(of: customRecipient) { liveQuote = nil; quotedRecipient = nil; errorMessage = nil }
    }

    private var routeSection: some View {
        Section("Route & Amount") {
            HStack(spacing: 8) {
                Picker("From", selection: $origin) { ForEach(BridgeAsset.allCases) { Text($0.displayName).tag($0) } }.frame(maxWidth: .infinity)
                Button { let prev = origin; origin = destination; destination = prev } label: { Label("Swap", systemImage: "arrow.left.arrow.right").labelStyle(.iconOnly) }
                    .controlSize(.small).help("Swap source and destination rails")
                Picker("To", selection: $destination) { ForEach(BridgeAsset.allCases.filter { $0 != origin }) { Text($0.displayName).tag($0) } }.frame(maxWidth: .infinity)
            }
            LabeledContent("Available on \(origin.shortLabel)") {
                HStack(spacing: 8) {
                    Text(balanceLabel(for: origin)).font(.callout.monospacedDigit()).foregroundStyle(originAddress == nil ? Color.orange : .primary)
                    if originAddress == nil { Text("(create wallet in its rail tab first)").font(.caption).foregroundStyle(.secondary) }
                }
            }
            LabeledContent("Origin gas") { Text(origin.gasSummary).font(.caption).foregroundStyle(origin == .baseUSDC ? Color.green : .secondary) }
            LabeledContent("Amount (\(origin.symbol))") {
                HStack(spacing: 6) {
                    ForEach(origin.defaultPresets, id: \.self) { p in
                        Button(origin.isUSDStablecoin ? "$\(p)" : "\(p) ETH") { amountText = p }.controlSize(.small).buttonStyle(.cloakPush).tint(amountText == p ? .accentColor : nil)
                    }
                    TextField("Amount", text: $amountText, prompt: Text(origin.defaultPresets[0])).labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospacedDigit()).frame(width: 82)
                }
            }
            Toggle("Send to a custom EVM address instead of my Cloak \(destination.shortLabel) wallet", isOn: $useCustomRecipient).font(.caption)
            if useCustomRecipient {
                LabeledContent("Recipient (0x)") { TextField("0x…", text: $customRecipient).labelsHidden().font(.caption.monospaced()).textFieldStyle(.roundedBorder) }
            } else {
                LabeledContent("Destination wallet") {
                    if let dest = address(for: destination) { Text(dest).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).frame(maxWidth: 260, alignment: .trailing) }
                    else { Text("Create or open \(destination.shortLabel) wallet first, or enter a custom address").font(.caption).foregroundStyle(.orange) }
                }
            }
            if let note = CrossRailBridgePolicy.circleAlternativeNote(from: origin, to: destination) { Text(note).font(.caption).foregroundStyle(.secondary) }
            if zkAPIClearnetBlocked {
                Label("Bridging to or from Anon Inference (zkAPI ETH) requires Tor to be enabled so your zkAPI address is never exposed over clearnet.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            } else if needsTorRunning {
                Label("Start Cloak (Tor) from the menu bar to quote or bridge over Tor.", systemImage: "network.badge.shield.half.filled").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            let quoteDisabledTip: String? = quoting ? "Fetching quote…"
                : (executing ? "Bridge transfer in progress."
                    : (journalCorruption != nil ? "Reset the quarantined bridge journal above first."
                        : (zkAPIClearnetBlocked ? "Enable Tor to bridge with Anon Inference."
                            : (needsTorRunning ? "Start Cloak (Tor) first."
                                : (originAddress == nil ? "Create your \(origin.shortLabel) wallet first."
                                    : (!ArcClient.isValidEVMAddress(effectiveRecipient) ? "Enter a valid 0x destination address or create the destination wallet."
                                        : (origin.parseAtomicAmount(amountText) == nil ? "Enter a valid amount greater than 0." : nil)))))))
            HStack {
                if quoting { ProgressView().controlSize(.small); Text("Fetching live Relay.link quote…").font(.callout).foregroundStyle(.secondary) }
                Spacer()
                Button(quoting ? "Quoting…" : "Get Live Quote") { Task { await fetchQuote() } }.buttonStyle(.cloakProminent).disabled(!canQuote)
                    .tip(quoteDisabledTip ?? "Fetch a live Relay.link bridge quote.")
            }
        }
    }

    private func quoteReviewSection(_ quote: RelayBridgeQuote) -> some View {
        Section("Quote") {
            LabeledContent("You send") { Text("\(quote.amountInFormatted) \(quote.amountInSymbol)").font(.callout.weight(.semibold).monospacedDigit()) }
            LabeledContent("Estimated receive") { Text("\(quote.amountOutFormatted) \(quote.amountOutSymbol)").font(.callout.weight(.semibold).monospacedDigit()).foregroundStyle(.green) }
            LabeledContent("Estimated arrival") { Text(quote.formattedETA).font(.callout.monospacedDigit()) }
            LabeledContent("Relay fee + gas") {
                HStack(spacing: 6) {
                    Text(quote.formattedTotalFeeUSD).font(.callout.monospacedDigit())
                    if quote.executionKind == .baseEip3009Permit { StatusPill("Gasless", .ready) }
                }
            }
            if let quotedRecipient { CopyableAddressRow("Recipient", value: quotedRecipient, copyTitle: "Copy recipient address") }
            if let depAddr = quote.depositAddress { CopyableAddressRow("Relay deposit address", value: depAddr, copyTitle: "Copy deposit address") }
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "eye").foregroundStyle(.orange).padding(.top, 1).accessibilityHidden(true)
                Text(CrossRailBridgePolicy.privacyNotice(from: origin, to: destination)).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)
            HStack(spacing: 8) {
                if executing { ProgressView().controlSize(.small); Text(origin == .baseUSDC ? "Signing gasless EIP-3009 permit…" : "Signing & broadcasting on \(origin.network.name)…").font(.callout).foregroundStyle(.secondary) }
                Spacer()
                Button("Discard") { liveQuote = nil; quotedRecipient = nil }.disabled(executing)
                Button(origin == .ethereumETH ? "Quote in Anon Inference…" : "Confirm & Bridge") { Task { await execute(quote) } }.buttonStyle(.cloakProminent).disabled(executing)
            }
        }
    }

    private var recentTransfersSection: some View {
        Section("Recent Transfers") {
            ForEach(records.prefix(6)) { r in
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(r.origin.shortLabel) → \(r.destination.shortLabel)").font(.callout.weight(.medium))
                        Text("\(r.amountInDisplay) → \(r.amountOutDisplay) · fee \(r.feeUSD) · \(r.createdAt.formatted(.relative(presentation: .named)))").font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 6)
                    statusPill(r.status)
                    Button { Task { await refreshStatus(for: r.requestId) } } label: {
                        if checkingIDs.contains(r.requestId) { ProgressView().controlSize(.mini) } else { Text("Check") }
                    }.controlSize(.small).disabled(checkingIDs.contains(r.requestId))
                }
            }
        }
    }

    private func statusPill(_ status: String) -> StatusPill {
        switch status.lowercased() {
        case "success": StatusPill("Success", .ready); case "failure", "failed": StatusPill("Failed", .blocked)
        case "refund", "refunded": StatusPill("Refunded", .attention); case "awaiting_eth_confirm": StatusPill("To confirm", .attention)
        default: StatusPill(status.capitalized, .working)
        }
    }

    private func pickBestInitialOrigin() {
        if let st = arcMode.status, st.erc20Units.units > 0 { origin = .arcUSDC; destination = .baseUSDC }
        else if let f = veniceMode.funds, f.units > 0 { origin = .baseUSDC; destination = .tempoUSDCe }
        else if let b = wallet.look?.balance, b.units > 0 { origin = .tempoUSDCe; destination = .baseUSDC }
        else if let w = payer.funding?.ethBalance, (Decimal(string: w) ?? 0) > 0 { origin = .ethereumETH; destination = .baseUSDC }
    }

    private func fetchQuote() async {
        guard let userAddr = originAddress, let atomic = origin.parseAtomicAmount(amountText) else { return }
        let requestedRecipient = effectiveRecipient
        errorMessage = nil; successNotice = nil; quoting = true; defer { quoting = false }
        do throws(RemoteStop) {
            let quote = try await CrossRailBridgeClient.quote(from: origin, to: destination, user: userAddr, recipient: requestedRecipient, amountAtomic: atomic, exchange: exchange)
            switch CrossRailBridgePolicy.validate(quote: quote, origin: origin, destination: destination, profile: settings.securityProfile, spendPolicy: AppSettings.spendPolicy(in: .standard)) {
            case .success:
                guard requestedRecipient.caseInsensitiveCompare(effectiveRecipient) == .orderedSame else {
                    liveQuote = nil; quotedRecipient = nil; errorMessage = "Recipient changed while fetching the quote. Request a fresh quote."; return
                }
                liveQuote = quote; quotedRecipient = requestedRecipient
            case .failure(let v): liveQuote = nil; quotedRecipient = nil; errorMessage = v.message
            }
        } catch { liveQuote = nil; quotedRecipient = nil; errorMessage = error.detail }
    }

    private func execute(_ quote: RelayBridgeQuote) async {
        guard journalCorruption == nil else { errorMessage = "Bridge history is quarantined. Reset the corrupt journal before starting a new bridge."; return }
        guard !zkAPIClearnetBlocked else { errorMessage = "Bridging to or from Anon Inference (zkAPI ETH) requires Tor to stay enabled."; return }
        guard !needsTorRunning else { errorMessage = "Start Cloak (Tor) before submitting this bridge."; return }
        let recipient = effectiveRecipient
        guard let quoted = quotedRecipient, quoted.caseInsensitiveCompare(recipient) == .orderedSame else {
            liveQuote = nil; quotedRecipient = nil
            errorMessage = "The recipient address changed after this quote was fetched. Get a fresh live quote before sending."; return
        }
        if case .failure(let v) = CrossRailBridgePolicy.validate(quote: quote, origin: origin, destination: destination, profile: settings.securityProfile, spendPolicy: AppSettings.spendPolicy(in: .standard)) {
            errorMessage = v.message; return
        }
        errorMessage = nil; successNotice = nil; executing = true; defer { executing = false }
        var journaled = false
        do throws(RemoteStop) {
            var originTxHash: String?; var initialStatus = "submitted"
            switch origin {
            case .arcUSDC, .tempoUSDCe:
                guard let dep = quote.depositAddress, let micros = origin.parseStablecoinMicros(amountText) else {
                    errorMessage = origin == .arcUSDC ? "Missing Arc deposit target or invalid USDC amount." : "Missing Tempo deposit target or invalid USDC.e amount."; return
                }
                saveRecord(quote: quote, recipient: recipient, status: "submitting", originTxHash: nil); journaled = true
                if origin == .arcUSDC {
                    originTxHash = try await CrossRailBridgeClient.executeArcDeposit(to: dep, amountMicros: micros, key: { try ArcWalletKeychain.key() }, exchange: exchange).txHash
                    await arcMode.refresh()
                } else {
                    originTxHash = try await CrossRailBridgeClient.executeTempoDeposit(to: dep, amountMicros: micros, key: { try WalletKeychain.key() }, exchange: exchange).txHash
                    await wallet.refresh()
                }
            case .baseUSDC:
                guard let permit = quote.basePermit, let micros = origin.parseStablecoinMicros(amountText) else { errorMessage = "Missing Base EIP-3009 permit payload or invalid USDC amount."; return }
                saveRecord(quote: quote, recipient: recipient, status: "submitting", originTxHash: nil); journaled = true
                initialStatus = try await CrossRailBridgeClient.executeBasePermit(requestId: quote.requestId, permit: permit, amountMicros: micros, key: { try VeniceWalletKeychain.key() }, exchange: exchange).status
                await veniceMode.refresh()
            case .ethereumETH:
                guard let dep = quote.depositAddress else { errorMessage = "Missing Relay Ethereum deposit address."; return }
                await payer.quoteTransfer(to: dep, wei: quote.amountInAtomic)
                guard payer.transferBlock == nil, payer.stop == nil, let review = payer.review, case .transfer = review else {
                    let msg: String? = switch payer.stop { case .quote(let s), .approve(let s): s.detail; case .unread: "Anon Inference wallet hasn't finished loading yet."; case nil: nil }
                    errorMessage = msg ?? payer.transferBlock?.words ?? "Could not prepare an Anon Inference ETH transfer quote over Tor."; return
                }
                saveRecord(quote: quote, recipient: recipient, status: "awaiting_eth_confirm", originTxHash: nil)
                successNotice = "Prepared an Anon Inference ETH transfer over Tor to Relay deposit \(dep.prefix(10))…. Confirm the quote in Funds → Anon Inference to complete."
                liveQuote = nil; quotedRecipient = nil; openZkAPITab?(); return
            }
            saveRecord(quote: quote, recipient: recipient, status: initialStatus, originTxHash: originTxHash)
            liveQuote = nil; quotedRecipient = nil
            successNotice = "Bridge submitted (\(quote.amountInFormatted) \(quote.amountInSymbol) → ~\(quote.amountOutFormatted) \(quote.amountOutSymbol), \(quote.formattedETA)). Check status below or refresh balances shortly."
            scheduleBoundedStatusPolling(for: quote.requestId)
        } catch {
            if journaled { saveRecord(quote: quote, recipient: recipient, status: (error.code == .noFunds || error.code == .walletRefused) ? "failed" : "submitted_unconfirmed", originTxHash: nil) }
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

    private func saveRecord(quote: RelayBridgeQuote, recipient: String, status: String, originTxHash: String?) {
        guard journalCorruption == nil else { return }
        let r = CrossRailBridgeJournal.Record(
            requestId: quote.requestId, origin: origin, destination: destination, recipient: recipient,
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
