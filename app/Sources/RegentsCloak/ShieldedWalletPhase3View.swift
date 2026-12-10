import CloakChat
import LocalAuthentication
import OSLog
import SwiftUI

private enum ShieldedPhase3Telemetry {
    static let logger = Logger(subsystem: "sh.regents.cloak", category: "ShieldedWalletPhase3")
    static let signposter = OSSignposter(logger: logger)
}

@MainActor
enum ShieldedOwnerAuthenticator {
    static func authenticate(reason: String) async -> Bool {
        (try? await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)) ?? false
    }
}

struct ShieldedChainPickerStrip: View {
    let chains: [SupportedChainInfo]; @Binding var selectedChainId: ShieldedChainId; let includeTestnets: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    init(chains: [SupportedChainInfo], selectedChainId: Binding<ShieldedChainId>, includeTestnets: Bool = true) {
        self.chains = chains; self._selectedChainId = selectedChainId; self.includeTestnets = includeTestnets
    }
    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(chains.filter { $0.enabled && (includeTestnets || !$0.isTestnet) }) { chain in
                    let sel = chain.chainId == selectedChainId, rails = chain.availableRails.map(\.shortBadge).joined(separator: " · ")
                    Button {
                        withAnimation(reduceMotion ? .easeOut(duration: 0.12) : .spring(response: 0.25, dampingFraction: 1.0)) { selectedChainId = chain.chainId }
                    } label: {
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 5) {
                                if sel { Image(systemName: "checkmark.circle.fill").font(.caption).foregroundStyle(Color.accentColor).accessibilityHidden(true) }
                                else if chain.hasNativeRailgunPool { Image(systemName: "lock.shield").font(.caption).foregroundStyle(.secondary).accessibilityHidden(true) }
                                Text(chain.name).font(.callout.weight(sel ? .semibold : .medium))
                                if chain.isTestnet { ShieldedWalletPill.testFunds }
                            }
                            if !rails.isEmpty { Text(rails).font(.caption2).foregroundStyle(.secondary) }
                        }.padding(.horizontal, 10).padding(.vertical, 7)
                            .background(sel ? Color.accentColor.opacity(0.12) : Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(sel ? Color.accentColor.opacity(0.55) : Color.primary.opacity(0.09), lineWidth: sel ? 1.5 : 1))
                    }.buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.97, hoverOpacity: 0.07, suppressHover: sel)).accessibilityElement(children: .ignore).accessibilityLabel(chain.name)
                        .accessibilityValue("\(chain.hasNativeRailgunPool ? "Native shielded pool" : "Cross-chain destination"), rails \(rails)\(chain.isTestnet ? ", test funds" : "")")
                        .accessibilityAddTraits(sel ? [.isSelected] : [])
                }
            }.padding(.vertical, 2)
        }.accessibilityLabel("Select blockchain network")
    }
}

struct ShieldedPrivateSwapView: View {
    let dataSource: any ShieldedWalletPhase3DataSource; let securityProfile: SecurityProfile; let ledger: ConsumedSwapQuoteLedger
    let poolSnapshot: PoolAnonymitySnapshot?; let recentActivity: [ShieldedActivityEntry]; let spendableNotes: [ShieldedNoteRecord]
    let transport: ShieldedTransportPosture; let networkHeader: AnyView?; let onAuthenticateOwner: (@MainActor (_ reason: String) async -> Bool)?
    let onSubmitted: ((PrivateSwapExecuteResponse) -> Void)?

    @State private var chains: [SupportedChainInfo] = []; @State private var chainsError: String?
    @State private var sourceChainId: ShieldedChainId = .ethereum; @State private var destinationChainId: ShieldedChainId = .base
    @State private var sellTokenSymbol = "USDC"; @State private var buyTokenSymbol = "ETH"; @State private var sellAmount = "100"
    @State private var maxSlippageBps = 50; @State private var preferredRail: ShieldedBridgeRail = .across
    @State private var activeRequest: PrivateSwapQuoteRequest?; @State private var activeQuote: PrivateSwapQuote?
    @State private var consumedHashesSnapshot: Set<String> = []
    @State private var isLoadingQuote = false; @State private var isSubmitting = false; @State private var isAuthenticating = false
    @State private var errorMessage: String?; @State private var submittedResponse: PrivateSwapExecuteResponse?
    @State private var quoteSeq = 0

    private static let slippagePresets: [(label: String, bps: Int)] = [("0.3%", 30), ("0.5%", 50), ("1.0%", 100)]

    init(
        dataSource: any ShieldedWalletPhase3DataSource, securityProfile: SecurityProfile = .privateCloud,
        ledger: ConsumedSwapQuoteLedger = ConsumedSwapQuoteLedger(), poolSnapshot: PoolAnonymitySnapshot? = nil,
        recentActivity: [ShieldedActivityEntry] = [], spendableNotes: [ShieldedNoteRecord] = [],
        transport: ShieldedTransportPosture = .tor, initialSourceChainId: ShieldedChainId = .ethereum,
        networkHeader: AnyView? = nil,
        onAuthenticateOwner: (@MainActor (_ reason: String) async -> Bool)? = ShieldedOwnerAuthenticator.authenticate,
        onSubmitted: ((PrivateSwapExecuteResponse) -> Void)? = nil
    ) {
        self.dataSource = dataSource; self.securityProfile = securityProfile; self.ledger = ledger
        self.poolSnapshot = poolSnapshot; self.recentActivity = recentActivity; self.spendableNotes = spendableNotes
        self.transport = transport; self.networkHeader = networkHeader; self._sourceChainId = State(initialValue: initialSourceChainId)
        if initialSourceChainId == .localTestchain { self._destinationChainId = State(initialValue: .localTestchain); self._preferredRail = State(initialValue: .cow) }
        self.onAuthenticateOwner = onAuthenticateOwner; self.onSubmitted = onSubmitted
    }

    private var availableDestinationChains: [ShieldedChainId] { let l = chains.filter(\.enabled).map(\.chainId); return l.isEmpty ? [.ethereum, .arbitrum, .polygon, .base, .arc] : l }
    private var currentRequest: PrivateSwapQuoteRequest {
        PrivateSwapQuoteRequest(sourceChainId: sourceChainId, destinationChainId: destinationChainId, sellTokenSymbol: sellTokenSymbol, buyTokenSymbol: buyTokenSymbol,
            sellAmountDecimal: sellAmount.trimmingCharacters(in: .whitespacesAndNewlines), maxSlippageBps: maxSlippageBps, preferredRail: preferredRail)
    }

    var body: some View {
        TimelineView(.everyMinute) { content(nowUnix: Int64($0.date.timeIntervalSince1970)) }
            .task { if chains.isEmpty { await reloadChains() } }
    }

    private func reloadChains() async {
        chainsError = nil
        do { chains = try await dataSource.loadSupportedChains().chains }
        catch { chainsError = ShieldedWallet.message(for: error) ?? error.localizedDescription }
    }

    @ViewBuilder private func content(nowUnix: Int64) -> some View {
        Form {
            if let networkHeader { networkHeader }
            if !chains.isEmpty { Section("Source shielded pool") { ShieldedChainPickerStrip(chains: chains.filter(\.hasNativeRailgunPool), selectedChainId: $sourceChainId).disabled(isSubmitting) } }
            else if let chainsError {
                Section("Source shielded pool") {
                    ShieldedWalletProblemText(message: chainsError)
                    Button("Retry") { Task { await reloadChains() } }.controlSize(.small)
                }
            }
            Section {
                Picker("Destination", selection: $destinationChainId) { ForEach(availableDestinationChains) { Text($0.displayName).tag($0) } }.disabled(isSubmitting)
                Picker("Sell", selection: $sellTokenSymbol) { Text("USDC").tag("USDC"); Text("ETH").tag("ETH") }.disabled(isSubmitting)
                LabeledContent("Amount") { TextField("", text: $sellAmount, prompt: Text("100")).labelsHidden().monospacedDigit().textFieldStyle(.roundedBorder).frame(width: 140).disabled(isSubmitting) }
                Picker("Receive", selection: $buyTokenSymbol) { Text("ETH").tag("ETH"); Text("USDC").tag("USDC") }.disabled(isSubmitting)
                Picker("Venue rail", selection: $preferredRail) { ForEach(ShieldedBridgeRail.allCases) { Text($0.title).tag($0) } }.disabled(isSubmitting)
                Picker("Max slippage", selection: $maxSlippageBps) { ForEach(Self.slippagePresets, id: \.bps) { Text($0.label).tag($0.bps) } }.pickerStyle(.segmented).disabled(isSubmitting)
                HStack {
                    Spacer(); if isLoadingQuote { ProgressView().controlSize(.small) }
                    Button(activeQuote == nil ? "Get quote" : "Refresh quote", action: fetchQuote)
                        .buttonStyle(.cloakProminent)
                        .disabled(!securityProfile.allowsAnyCloud || isLoadingQuote || isSubmitting || ShieldedDecimalParser.parsePositiveAmount(sellAmount) == nil)
                }
            } header: { Text("Private swap") } footer: { if !securityProfile.allowsAnyCloud { Text(securityProfile.refusalMessage(for: "Private swaps")) } }

            let hints = ShieldedPrivacyHintEngine.evaluate(ShieldedHintContext(action: .unshield, tokenSymbol: sellTokenSymbol, amountDecimal: sellAmount, poolSnapshot: poolSnapshot, recentActivity: recentActivity, spendableNotes: spendableNotes, transport: transport, nowUnix: nowUnix))
            if !hints.isEmpty {
                Section("Privacy guidance") { ShieldedPrivacyHintsBanner(hints: hints, tokenSymbol: sellTokenSymbol) { sellAmount = $0; invalidateQuote() } }
            }
            if let errorMessage { Section { ShieldedWalletProblemText(message: errorMessage) } }
            if let quote = activeQuote, let request = activeRequest {
                let v = PrivateSwapQuoteVerifier.verify(quote: quote, against: request, securityProfile: securityProfile, consumedQuoteHashes: consumedHashesSnapshot, nowUnix: nowUnix)
                quoteReviewSection(quote: quote, request: request, verification: v, nowUnix: nowUnix)
            }
            if let submitted = submittedResponse {
                Section("Submitted") {
                    LabeledContent("Status") { ShieldedWalletPill(words: submitted.status.title, color: .green) }
                    LabeledContent("Transaction") { ShieldedWalletAddress(address: submitted.txHash) }
                }
            }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
            .onChange(of: "\(sourceChainId)-\(destinationChainId)-\(sellTokenSymbol)-\(buyTokenSymbol)-\(sellAmount)-\(maxSlippageBps)-\(preferredRail)") { invalidateQuote() }
    }

    private func quoteReviewSection(quote: PrivateSwapQuote, request: PrivateSwapQuoteRequest, verification: PrivateSwapVerificationResult, nowUnix: Int64) -> some View {
        Section("Review") {
            HStack(spacing: 8) {
                Label(quote.rail.title, systemImage: quote.rail.systemImage).font(.headline); Spacer()
                if !verification.isApproved { ShieldedWalletPill(words: "Blocked", color: .red) }
            }
            if let c = quote.isolatedTorCircuitId, !c.isEmpty { LabeledContent("Transport") { ShieldedIsolatedTorBadge(circuitId: c) } }
            LabeledContent("Expected receive") { Text("\(ShieldedDecimalParser.formattedDisplay(quote.expectedBuyAmountDecimal)) \(quote.buyTokenSymbol)").fontWeight(.medium).monospacedDigit() }
            LabeledContent("Minimum received") { Text("\(ShieldedDecimalParser.formattedDisplay(quote.minBuyAmountDecimal)) \(quote.buyTokenSymbol)").monospacedDigit() }
            LabeledContent("Chainlink reference") {
                VStack(alignment: .trailing, spacing: 2) {
                    Text("\(ShieldedDecimalParser.formattedDisplay(quote.chainlinkOracle.referenceRateDecimal)) (\(quote.chainlinkOracle.pairLabel))").monospacedDigit()
                    Text("Oracle updated \(NoteLockReason.formatCountdown(quote.chainlinkOracle.ageSeconds(nowUnix: nowUnix))) ago").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                }
            }
            LabeledContent("Price impact") { Text(String(format: "%.2f%%", Double(quote.priceImpactBps) / 100.0)).monospacedDigit() }
            LabeledContent("Fee") { Text("\(ShieldedDecimalParser.formattedDisplay(quote.feeDecimal)) \(quote.sellTokenSymbol)").monospacedDigit() }
            LabeledContent("Expires") {
                let rem = max(0, quote.expiresAtUnix - nowUnix)
                Text(rem == 0 ? "Expired" : "In \(NoteLockReason.formatCountdown(rem))").monospacedDigit().foregroundStyle(rem == 0 ? .red : .secondary)
            }
            LabeledContent("Quote SHA-256") {
                let sha = quote.exactQuoteSha256
                HStack(spacing: 4) {
                    Text(sha.count > 16 ? "\(sha.prefix(8))…\(sha.suffix(6))" : sha).font(.caption.monospaced()).foregroundStyle(.secondary).tip(sha)
                    ShieldedCopyButton(text: sha, sensitive: true).buttonStyle(.borderless).accessibilityLabel("Copy quote SHA-256")
                }
            }
            if !verification.isApproved { VStack(alignment: .leading, spacing: 6) { ForEach(verification.reasons) { ShieldedWalletProblemText(message: $0.message) } }.padding(.vertical, 4) }
            HStack {
                if isSubmitting { ProgressView().controlSize(.small); Text(isAuthenticating ? "Waiting for Touch ID…" : "Submitting verified swap…").font(.callout).foregroundStyle(.secondary) }
                Spacer()
                Button("Confirm with Touch ID") { confirmSwap(quote: quote, request: request) }.buttonStyle(.cloakProminent).disabled(!verification.isApproved || isSubmitting)
            }
        }
    }

    private func invalidateQuote() { quoteSeq += 1; activeQuote = nil; activeRequest = nil; errorMessage = nil }

    private func fetchQuote() {
        quoteSeq += 1; let seq = quoteSeq
        errorMessage = nil; submittedResponse = nil; let req = currentRequest; isLoadingQuote = true
        Task {
            let iv = ShieldedPhase3Telemetry.signposter.beginInterval("PrivateSwapQuote")
            defer { ShieldedPhase3Telemetry.signposter.endInterval("PrivateSwapQuote", iv); if quoteSeq == seq { isLoadingQuote = false } }
            do {
                let q = try await dataSource.requestPrivateSwapQuote(req)
                guard quoteSeq == seq else { return }
                consumedHashesSnapshot = await ledger.snapshotConsumedHashes(); activeRequest = req; activeQuote = q
            } catch {
                guard quoteSeq == seq else { return }
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }

    private static func isConfirmedPreBroadcastRefusal(_ error: any Error) -> Bool {
        if error is CancellationError { return true }
        if let p = error as? ShieldedWalletProblem {
            return p == .authenticationCancelled || p == .offline || p == .noWallet || p == .cannotStart
        }
        return false
    }

    private func confirmSwap(quote: PrivateSwapQuote, request: PrivateSwapQuoteRequest) {
        guard !isSubmitting else { return }
        errorMessage = nil; isSubmitting = true; isAuthenticating = (onAuthenticateOwner != nil)
        Task {
            defer { isSubmitting = false; isAuthenticating = false }
            if let authenticate = onAuthenticateOwner {
                let authed = await authenticate("confirm private swap of \(ShieldedDecimalParser.formattedDisplay(quote.sellAmountDecimal)) \(quote.sellTokenSymbol) to \(quote.buyTokenSymbol)")
                isAuthenticating = false
                guard authed else { return }
            }
            let preCheck = await ledger.verifyAndConsumeSwap(quote: quote, against: request, securityProfile: securityProfile, nowUnix: Int64(Date().timeIntervalSince1970))
            consumedHashesSnapshot = await ledger.snapshotConsumedHashes()
            guard preCheck.isApproved, let sha = preCheck.verifiedQuoteSha256 else { errorMessage = preCheck.reasons.first?.message ?? "Quote failed fail-closed verification."; return }
            do {
                let res = try await dataSource.executePrivateSwap(PrivateSwapExecuteRequest(quoteId: quote.quoteId, exactQuoteSha256: sha, isolatedTorCircuitId: quote.isolatedTorCircuitId))
                activeQuote = nil; activeRequest = nil
                submittedResponse = res; onSubmitted?(res)
            } catch let p as ShieldedWalletProblem where p.message == ShieldedWalletProblem.authenticationCancelled.message {
                await ledger.releaseQuoteHash(sha); consumedHashesSnapshot = await ledger.snapshotConsumedHashes(); return
            } catch {
                if Self.isConfirmedPreBroadcastRefusal(error) {
                    await ledger.releaseQuoteHash(sha); consumedHashesSnapshot = await ledger.snapshotConsumedHashes()
                }
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }
}

struct ShieldedFundPrivateAIView: View {
    let dataSource: any ShieldedWalletPhase3DataSource; let securityProfile: SecurityProfile; let ledger: ConsumedSwapQuoteLedger
    let knownPublicEOAs: Set<String>; let sourceChainId: ShieldedChainId; let networkHeader: AnyView?
    let suggestedDestination: (@MainActor (PrivateAIFundingTarget) async -> String?)?
    let onAuthenticateOwner: (@MainActor (_ reason: String) async -> Bool)?
    let onFunded: ((PrivateAIFundingExecuteResponse) -> Void)?

    @State private var selectedTarget: PrivateAIFundingTarget = .zkapiEth; @State private var amountText = "0.025"; @State private var destinationDepositAddress = ""
    @State private var activeRequest: PrivateAIFundingQuoteRequest?; @State private var activeQuote: PrivateAIFundingQuote?
    @State private var consumedHashesSnapshot: Set<String> = []; @State private var usedEphemeralsSnapshot: Set<String> = []
    @State private var isLoadingQuote = false; @State private var isSubmitting = false; @State private var isAuthenticating = false
    @State private var errorMessage: String?; @State private var fundedResponse: PrivateAIFundingExecuteResponse?
    @State private var quoteSeq = 0

    init(
        dataSource: any ShieldedWalletPhase3DataSource, securityProfile: SecurityProfile = .privateCloud,
        ledger: ConsumedSwapQuoteLedger = ConsumedSwapQuoteLedger(), knownPublicEOAs: Set<String> = [],
        sourceChainId: ShieldedChainId = .ethereum, networkHeader: AnyView? = nil, suggestedDestination: (@MainActor (PrivateAIFundingTarget) async -> String?)? = nil,
        onAuthenticateOwner: (@MainActor (_ reason: String) async -> Bool)? = ShieldedOwnerAuthenticator.authenticate,
        onFunded: ((PrivateAIFundingExecuteResponse) -> Void)? = nil
    ) {
        self.dataSource = dataSource; self.securityProfile = securityProfile; self.ledger = ledger; self.knownPublicEOAs = knownPublicEOAs
        self.sourceChainId = sourceChainId; self.networkHeader = networkHeader; self.suggestedDestination = suggestedDestination; self.onAuthenticateOwner = onAuthenticateOwner; self.onFunded = onFunded
        let initTarget: PrivateAIFundingTarget = sourceChainId == .localTestchain ? .boundlessTempoUsdce : .zkapiEth
        self._selectedTarget = State(initialValue: initTarget); self._amountText = State(initialValue: initTarget.presetSourceAmounts[1])
    }

    private var sourceSymbol: String { selectedTarget == .zkapiEth ? "ETH" : "USDC" }
    private var currentRequest: PrivateAIFundingQuoteRequest {
        let dest = destinationDepositAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        return PrivateAIFundingQuoteRequest(target: selectedTarget, sourceChainId: sourceChainId, sourceTokenSymbol: sourceSymbol,
            sourceAmountDecimal: amountText.trimmingCharacters(in: .whitespacesAndNewlines), maxSlippageBps: 50, requireIsolatedTorCircuit: true, destinationDepositAddress: dest.isEmpty ? nil : dest)
    }

    var body: some View {
        TimelineView(.everyMinute) { content(nowUnix: Int64($0.date.timeIntervalSince1970)) }
            .task(id: selectedTarget) { if let s = await suggestedDestination?(selectedTarget) { destinationDepositAddress = s } }
    }

    @ViewBuilder private func content(nowUnix: Int64) -> some View {
        Form {
            if let networkHeader { networkHeader }
            Section {
                let targets = Array(PrivateAIFundingTarget.allCases)
                VStack(spacing: 0) {
                    ForEach(Array(targets.enumerated()), id: \.element.id) { idx, t in
                        if idx > 0 { Divider() }
                        PrivateAITargetCard(target: t, isSelected: selectedTarget == t, isAllowed: t.isAllowed(under: securityProfile)) {
                            selectedTarget = t; amountText = t.presetSourceAmounts[1]; destinationDepositAddress = ""; invalidateQuote()
                        }
                    }
                }.disabled(isSubmitting)
            } header: { Text("Destination") } footer: { Text("Uses a fresh one-time address so funding is not linked to your public wallet.") }

            Section {
                HStack(spacing: 8) {
                    ForEach(selectedTarget.presetSourceAmounts, id: \.self) { p in
                        if amountText.trimmingCharacters(in: .whitespacesAndNewlines) == p {
                            Button("\(p) \(sourceSymbol)") { amountText = p; invalidateQuote() }.controlSize(.small).buttonStyle(.cloakProminent)
                        } else {
                            Button("\(p) \(sourceSymbol)") { amountText = p; invalidateQuote() }.controlSize(.small).buttonStyle(.cloakPush)
                        }
                    }
                    Spacer()
                }.disabled(isSubmitting)
                LabeledContent("Amount") { TextField("", text: $amountText, prompt: Text(selectedTarget.presetSourceAmounts.first ?? "25")).labelsHidden().monospacedDigit().textFieldStyle(.roundedBorder).frame(width: 140).disabled(isSubmitting).onChange(of: amountText) { invalidateQuote() } }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Provider deposit address (optional · 2-hop auto-activate)").font(.caption).foregroundStyle(.secondary)
                    TextField("Provider deposit address", text: $destinationDepositAddress, prompt: Text("0x… EIP-55 (leave empty for ephemeral-only)"))
                        .labelsHidden().font(.system(.callout, design: .monospaced)).textFieldStyle(.roundedBorder).disabled(isSubmitting).onChange(of: destinationDepositAddress) { invalidateQuote() }
                }
                HStack {
                    Spacer(); if isLoadingQuote { ProgressView().controlSize(.small) }
                    Button(activeQuote == nil ? "Get quote" : "Refresh quote", action: fetchFundingQuote)
                        .buttonStyle(.cloakProminent)
                        .disabled(!selectedTarget.isAllowed(under: securityProfile) || isLoadingQuote || isSubmitting || ShieldedDecimalParser.parsePositiveAmount(amountText) == nil)
                }
            } header: { Text("Amount (\(sourceSymbol))") } footer: { if !selectedTarget.isAllowed(under: securityProfile) { Text(securityProfile.refusalMessage(for: selectedTarget.title)) } }

            if let errorMessage { Section { ShieldedWalletProblemText(message: errorMessage) } }
            if let quote = activeQuote, let request = activeRequest {
                let v = PrivateAIFundingVerifier.verify(quote: quote, against: request, securityProfile: securityProfile, previouslyUsedEphemeralAddresses: usedEphemeralsSnapshot, knownPublicEOAs: knownPublicEOAs, consumedQuoteHashes: consumedHashesSnapshot, nowUnix: nowUnix)
                fundingReviewSection(quote: quote, request: request, verification: v, nowUnix: nowUnix)
            }
            if let f = fundedResponse {
                Section("Funding submitted") {
                    LabeledContent("Status") {
                        HStack(spacing: 6) {
                            ShieldedWalletPill(words: f.status.title, color: .green)
                            ShieldedWalletPill(words: f.isActivated ? "2-Hop Activated" : "Funded (Ephemeral)", color: f.isActivated ? .green : .blue)
                        }
                    }
                    LabeledContent("One-time address") { ShieldedWalletAddress(address: f.freshEphemeralAddress) }
                    if let d = f.destinationDepositAddress, !d.isEmpty { LabeledContent("Provider deposit") { ShieldedWalletAddress(address: d) } }
                    LabeledContent("Hop 1 (0zk → ephemeral)") { ShieldedWalletAddress(address: f.txHash) }
                    if let h = f.activationTxHash, !h.isEmpty { LabeledContent("Hop 2 (ephemeral → AI rail)") { ShieldedWalletAddress(address: h) } }
                }
            }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
    }

    private func fundingReviewSection(quote: PrivateAIFundingQuote, request: PrivateAIFundingQuoteRequest, verification: PrivateAIFundingVerificationResult, nowUnix: Int64) -> some View {
        Section("Review") {
            HStack(spacing: 8) {
                Label(quote.target.title, systemImage: quote.target.systemImage).font(.headline); Spacer()
                if !verification.isApproved { ShieldedWalletPill(words: "Blocked", color: .red) }
            }
            LabeledContent("One-time address") {
                VStack(alignment: .trailing, spacing: 4) {
                    ShieldedWalletAddress(address: quote.freshEphemeralAddress, sensitive: true, wrappedFull: true)
                    HStack(spacing: 6) {
                        Text("Address #\(quote.addressIndex)").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                        InfoButton("One-time ephemeral funding address", note: "Derived exclusively for this funding event. Cloak refuses reused addresses or any address matching your public wallet.")
                    }
                }
            }
            if let dest = quote.destinationDepositAddress, !dest.isEmpty {
                LabeledContent("Hop 2 provider deposit") {
                    VStack(alignment: .trailing, spacing: 4) { ShieldedWalletAddress(address: dest, sensitive: true, wrappedFull: true); ShieldedWalletPill(words: "Auto-activate", color: .blue) }
                }
            }
            LabeledContent("Network isolation") { ShieldedIsolatedTorBadge(circuitId: quote.isolatedTorCircuitId) }
            LabeledContent("Route") { Text(quote.routeSummary).font(.callout).multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true) }
            LabeledContent("Estimated AI credits") { Text("~$\(ShieldedDecimalParser.formattedDisplay(quote.estimatedAiCreditsUsd, maxFractionDigits: 2))").fontWeight(.semibold).monospacedDigit() }
            LabeledContent("Minimum received") { Text("\(ShieldedDecimalParser.formattedDisplay(quote.minReceivedDecimal)) \(quote.destinationTokenSymbol)").monospacedDigit() }
            LabeledContent("Chainlink reference") {
                Text("\(ShieldedDecimalParser.formattedDisplay(quote.chainlinkReferenceRateDecimal)) (\(quote.chainlinkOracle.pairLabel)) · \(NoteLockReason.formatCountdown(quote.chainlinkOracle.ageSeconds(nowUnix: nowUnix))) ago")
                    .font(.caption).monospacedDigit().foregroundStyle(.secondary)
            }
            LabeledContent("Fee") { Text("\(ShieldedDecimalParser.formattedDisplay(quote.feeDecimal)) \(quote.sourceTokenSymbol)").monospacedDigit() }
            LabeledContent("Expires") {
                let rem = max(0, quote.expiresAtUnix - nowUnix)
                Text(rem == 0 ? "Expired" : "In \(NoteLockReason.formatCountdown(rem))").monospacedDigit().foregroundStyle(rem == 0 ? .red : .secondary)
            }
            if !quote.privacyGuarantees.isEmpty { bulletBlock("What this protects", items: quote.privacyGuarantees, icon: "checkmark.shield", tint: .green, secondaryText: false) }
            if !quote.residualRisks.isEmpty { bulletBlock("Residual risks", items: quote.residualRisks, icon: "exclamationmark.triangle", tint: .orange, secondaryText: true) }
            if !verification.isApproved { VStack(alignment: .leading, spacing: 6) { ForEach(verification.reasons) { ShieldedWalletProblemText(message: $0.message) } }.padding(.vertical, 4) }
            HStack {
                if isSubmitting { ProgressView().controlSize(.small); Text(isAuthenticating ? "Waiting for Touch ID…" : "Funding \(quote.target.shortTitle)…").font(.callout).foregroundStyle(.secondary) }
                Spacer()
                Button("Fund \(quote.target.shortTitle) with Touch ID") { confirmFunding(quote: quote, request: request) }.buttonStyle(.cloakProminent).disabled(!verification.isApproved || isSubmitting)
            }
        }
    }

    private func bulletBlock(_ title: String, items: [String], icon: String, tint: Color, secondaryText: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            ForEach(items, id: \.self) { line in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: icon).font(.caption2).foregroundStyle(tint).accessibilityHidden(true)
                    Text(line).font(.caption).foregroundStyle(secondaryText ? .secondary : .primary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }.padding(.vertical, 2)
    }

    private func invalidateQuote() { quoteSeq += 1; activeQuote = nil; activeRequest = nil; errorMessage = nil }

    private func fetchFundingQuote() {
        quoteSeq += 1; let seq = quoteSeq
        errorMessage = nil; fundedResponse = nil; let req = currentRequest; isLoadingQuote = true
        Task {
            let iv = ShieldedPhase3Telemetry.signposter.beginInterval("PrivateAIFundQuote")
            defer { ShieldedPhase3Telemetry.signposter.endInterval("PrivateAIFundQuote", iv); if quoteSeq == seq { isLoadingQuote = false } }
            do {
                let q = try await dataSource.requestPrivateAIFundingQuote(req)
                guard quoteSeq == seq else { return }
                consumedHashesSnapshot = await ledger.snapshotConsumedHashes(); usedEphemeralsSnapshot = await ledger.snapshotUsedEphemeralAddresses()
                activeRequest = req; activeQuote = q
            } catch {
                guard quoteSeq == seq else { return }
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }

    private static func isConfirmedPreBroadcastRefusal(_ error: any Error) -> Bool {
        if error is CancellationError { return true }
        if let p = error as? ShieldedWalletProblem {
            return p == .authenticationCancelled || p == .offline || p == .noWallet || p == .cannotStart
        }
        return false
    }

    private func confirmFunding(quote: PrivateAIFundingQuote, request: PrivateAIFundingQuoteRequest) {
        guard !isSubmitting else { return }
        errorMessage = nil; isSubmitting = true; isAuthenticating = (onAuthenticateOwner != nil)
        Task {
            defer { isSubmitting = false; isAuthenticating = false }
            if let authenticate = onAuthenticateOwner {
                let authed = await authenticate("fund \(quote.target.title) with \(ShieldedDecimalParser.formattedDisplay(quote.sourceAmountDecimal)) \(quote.sourceTokenSymbol) from shielded pool")
                isAuthenticating = false
                guard authed else { return }
            }
            let preCheck = await ledger.verifyAndConsumePrivateAIFunding(quote: quote, against: request, securityProfile: securityProfile, knownPublicEOAs: knownPublicEOAs, nowUnix: Int64(Date().timeIntervalSince1970))
            consumedHashesSnapshot = await ledger.snapshotConsumedHashes(); usedEphemeralsSnapshot = await ledger.snapshotUsedEphemeralAddresses()
            guard preCheck.isApproved, let sha = preCheck.verifiedQuoteSha256 else { errorMessage = preCheck.reasons.first?.message ?? "Private AI funding quote failed verification."; return }
            do {
                let res = try await dataSource.executePrivateAIFunding(PrivateAIFundingExecuteRequest(quoteId: quote.quoteId, exactQuoteSha256: sha, freshEphemeralAddress: quote.freshEphemeralAddress, isolatedTorCircuitId: quote.isolatedTorCircuitId))
                activeQuote = nil; activeRequest = nil
                fundedResponse = res; onFunded?(res)
            } catch let p as ShieldedWalletProblem where p.message == ShieldedWalletProblem.authenticationCancelled.message {
                await ledger.releaseQuoteHash(sha)
                if let eph = preCheck.normalizedEphemeralAddress { await ledger.releaseEphemeralAddress(eph) }
                consumedHashesSnapshot = await ledger.snapshotConsumedHashes(); usedEphemeralsSnapshot = await ledger.snapshotUsedEphemeralAddresses()
                return
            } catch {
                if Self.isConfirmedPreBroadcastRefusal(error) {
                    await ledger.releaseQuoteHash(sha)
                    if let eph = preCheck.normalizedEphemeralAddress { await ledger.releaseEphemeralAddress(eph) }
                    consumedHashesSnapshot = await ledger.snapshotConsumedHashes(); usedEphemeralsSnapshot = await ledger.snapshotUsedEphemeralAddresses()
                }
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }
}

private struct PrivateAITargetCard: View {
    let target: PrivateAIFundingTarget; let isSelected, isAllowed: Bool; let action: () -> Void
    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: target.systemImage).font(.title3).foregroundStyle(isSelected ? Color.accentColor : .secondary).frame(width: 24).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(target.title).font(.body.weight(.semibold))
                        Text(target.destinationChainId.shortName).font(.caption).foregroundStyle(.secondary)
                        if !isAllowed { ShieldedWalletPill(words: "Blocked by profile", color: .orange) }
                        Spacer()
                        if isSelected { Image(systemName: "checkmark").font(.callout.weight(.semibold)).foregroundStyle(Color.accentColor).accessibilityHidden(true) }
                    }
                    Text(target.subtitle).font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                }
            }.padding(.horizontal, 8).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading).opacity(isAllowed ? 1 : 0.6)
        }.buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.985, hoverOpacity: 0.07)).accessibilityElement(children: .ignore).accessibilityLabel(target.title)
            .accessibilityValue(isAllowed ? target.subtitle : "Blocked by current security profile. \(target.subtitle)").accessibilityAddTraits(isSelected ? [.isSelected] : [])
    }
}

struct ShieldedIsolatedTorBadge: View {
    let circuitId: String
    private var shortCircuit: String { let t = circuitId.trimmingCharacters(in: .whitespacesAndNewlines); return t.count > 16 ? "\(t.prefix(10))…\(t.suffix(4))" : t }
    var body: some View {
        Text("Tor · \(shortCircuit)").font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1)
            .tip("Dedicated Tor circuit: \(circuitId)").accessibilityElement(children: .ignore).accessibilityLabel("Isolated Tor circuit \(shortCircuit)")
    }
}
