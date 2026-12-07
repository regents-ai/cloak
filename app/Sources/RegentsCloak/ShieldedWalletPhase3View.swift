#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import LocalAuthentication
import OSLog
import SwiftUI

private enum ShieldedPhase3Telemetry {
    static let logger = Logger(subsystem: "sh.regents.cloak", category: "ShieldedWalletPhase3")
    static let signposter = OSSignposter(logger: logger)
}

/// Default macOS owner confirmation using Touch ID / device password (`LAContext`).
@MainActor
enum ShieldedOwnerAuthenticator {
    static func authenticate(reason: String) async -> Bool {
        let context = LAContext()
        do {
            return try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
        } catch {
            return false
        }
    }
}

// MARK: - 1. Multi-Chain Picker Strip

/// Horizontal native macOS chain selector displaying supported shielded pools
/// and cross-chain swap/bridge rails (`CoW`, `Across`, `CCTP`, `Direct`).
struct ShieldedChainPickerStrip: View {
    let chains: [SupportedChainInfo]
    @Binding var selectedChainId: ShieldedChainId
    let includeTestnets: Bool

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(
        chains: [SupportedChainInfo],
        selectedChainId: Binding<ShieldedChainId>,
        includeTestnets: Bool = true
    ) {
        self.chains = chains
        self._selectedChainId = selectedChainId
        self.includeTestnets = includeTestnets
    }

    private var visibleChains: [SupportedChainInfo] {
        chains.filter { chain in
            chain.enabled && (includeTestnets || !chain.isTestnet)
        }
    }

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(visibleChains) { chain in
                    let isSelected = chain.chainId == selectedChainId
                    ChainChipButton(chain: chain, isSelected: isSelected) {
                        withAnimation(
                            reduceMotion ? .easeOut(duration: 0.12) : .spring(response: 0.25, dampingFraction: 1.0)
                        ) {
                            selectedChainId = chain.chainId
                        }
                    }
                }
            }
            .padding(.vertical, 2)
        }
        .accessibilityLabel("Select blockchain network")
    }
}

private struct ChainChipButton: View {
    let chain: SupportedChainInfo
    let isSelected: Bool
    let action: () -> Void

    private var railSummary: String {
        chain.availableRails.map(\.shortBadge).joined(separator: " · ")
    }

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    if isSelected {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.caption)
                            .foregroundStyle(Color.accentColor)
                            .accessibilityHidden(true)
                    } else if chain.hasNativeRailgunPool {
                        Image(systemName: "lock.shield")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                    }
                    Text(chain.name)
                        .font(.callout.weight(isSelected ? .semibold : .medium))
                    if chain.isTestnet {
                        ShieldedWalletPill.testFunds
                    }
                }

                if !railSummary.isEmpty {
                    Text(railSummary)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(
                isSelected ? Color.accentColor.opacity(0.12) : Color.primary.opacity(0.04),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .strokeBorder(
                        isSelected ? Color.accentColor.opacity(0.55) : Color.primary.opacity(0.09),
                        lineWidth: isSelected ? 1.5 : 1
                    )
            )
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(chain.name)
        .accessibilityValue(
            "\(chain.hasNativeRailgunPool ? "Native shielded pool" : "Cross-chain destination"), rails \(railSummary)\(chain.isTestnet ? ", test funds" : "")"
        )
        .accessibilityAddTraits(isSelected ? [.isSelected] : [])
    }
}

// MARK: - 2. Verified Private Swap View (CoW / Across / CCTP)

/// Native macOS Private Swap composer & fail-closed review card.
///
/// Displays Chainlink reference rate, price impact, minimum received, isolated Tor
/// circuit badge, inline `ShieldedPrivacyHintsBanner`, and disables confirmation
/// whenever `PrivateSwapQuoteVerifier` rejects any invariant or a send is in flight.
struct ShieldedPrivateSwapView: View {
    let dataSource: any ShieldedWalletPhase3DataSource
    let securityProfile: SecurityProfile
    let ledger: ConsumedSwapQuoteLedger
    let poolSnapshot: PoolAnonymitySnapshot?
    let recentActivity: [ShieldedActivityEntry]
    let spendableNotes: [ShieldedNoteRecord]
    let transport: ShieldedTransportPosture
    /// Injectable owner confirmation hook (defaults to macOS Touch ID / password via `LAContext`).
    let onAuthenticateOwner: @MainActor (_ reason: String) async -> Bool
    let onSubmitted: ((PrivateSwapExecuteResponse) -> Void)?

    @State private var chains: [SupportedChainInfo] = []
    @State private var sourceChainId: ShieldedChainId = .ethereum
    @State private var destinationChainId: ShieldedChainId = .base
    @State private var sellTokenSymbol: String = "USDC"
    @State private var buyTokenSymbol: String = "ETH"
    @State private var sellAmount: String = "100"
    @State private var maxSlippageBps: Int = 50
    @State private var preferredRail: ShieldedBridgeRail = .across

    @State private var activeRequest: PrivateSwapQuoteRequest?
    @State private var activeQuote: PrivateSwapQuote?
    @State private var consumedHashesSnapshot: Set<String> = []
    @State private var isLoadingQuote = false
    @State private var isSubmitting = false
    @State private var errorMessage: String?
    @State private var submittedResponse: PrivateSwapExecuteResponse?

    private struct SlippagePreset: Identifiable {
        let label: String
        let bps: Int
        var id: Int { bps }
    }

    private static let slippagePresets: [SlippagePreset] = [
        SlippagePreset(label: "0.3%", bps: 30),
        SlippagePreset(label: "0.5%", bps: 50),
        SlippagePreset(label: "1.0%", bps: 100),
    ]

    init(
        dataSource: any ShieldedWalletPhase3DataSource,
        securityProfile: SecurityProfile = .privateCloud,
        ledger: ConsumedSwapQuoteLedger = ConsumedSwapQuoteLedger(),
        poolSnapshot: PoolAnonymitySnapshot? = nil,
        recentActivity: [ShieldedActivityEntry] = [],
        spendableNotes: [ShieldedNoteRecord] = [],
        transport: ShieldedTransportPosture = .tor,
        initialSourceChainId: ShieldedChainId = .ethereum,
        onAuthenticateOwner: @escaping @MainActor (_ reason: String) async -> Bool = ShieldedOwnerAuthenticator.authenticate,
        onSubmitted: ((PrivateSwapExecuteResponse) -> Void)? = nil
    ) {
        self.dataSource = dataSource
        self.securityProfile = securityProfile
        self.ledger = ledger
        self.poolSnapshot = poolSnapshot
        self.recentActivity = recentActivity
        self.spendableNotes = spendableNotes
        self.transport = transport
        self._sourceChainId = State(initialValue: initialSourceChainId)
        if initialSourceChainId == .localTestchain {
            self._destinationChainId = State(initialValue: .localTestchain)
            self._preferredRail = State(initialValue: .cow)
        }
        self.onAuthenticateOwner = onAuthenticateOwner
        self.onSubmitted = onSubmitted
    }

    private var availableDestinationChains: [ShieldedChainId] {
        let loaded = chains.filter(\.enabled).map(\.chainId)
        return loaded.isEmpty ? [.ethereum, .arbitrum, .polygon, .base, .arc] : loaded
    }

    private var currentRequest: PrivateSwapQuoteRequest {
        PrivateSwapQuoteRequest(
            sourceChainId: sourceChainId,
            destinationChainId: destinationChainId,
            sellTokenSymbol: sellTokenSymbol,
            buyTokenSymbol: buyTokenSymbol,
            sellAmountDecimal: sellAmount.trimmingCharacters(in: .whitespacesAndNewlines),
            maxSlippageBps: maxSlippageBps,
            preferredRail: preferredRail
        )
    }

    var body: some View {
        TimelineView(.everyMinute) { timeline in
            let nowUnix = Int64(timeline.date.timeIntervalSince1970)
            content(nowUnix: nowUnix)
        }
        .task {
            await loadChainsIfNeeded()
        }
    }

    @ViewBuilder
    private func content(nowUnix: Int64) -> some View {
        Form {
            if !chains.isEmpty {
                Section("Source shielded pool") {
                    ShieldedChainPickerStrip(
                        chains: chains.filter(\.hasNativeRailgunPool),
                        selectedChainId: $sourceChainId
                    )
                }
            }

            Section {
                Picker("Destination", selection: $destinationChainId) {
                    ForEach(availableDestinationChains) { chain in
                        Text(chain.displayName).tag(chain)
                    }
                }

                HStack(spacing: 10) {
                    Picker("Sell", selection: $sellTokenSymbol) {
                        Text("USDC").tag("USDC")
                        Text("ETH").tag("ETH")
                    }
                    .frame(width: 130)

                    TextField("Amount", text: $sellAmount, prompt: Text("100"))
                        .monospacedDigit()
                        .textFieldStyle(.roundedBorder)
                }

                Picker("Receive", selection: $buyTokenSymbol) {
                    Text("ETH").tag("ETH")
                    Text("USDC").tag("USDC")
                }

                Picker("Venue rail", selection: $preferredRail) {
                    ForEach(ShieldedBridgeRail.allCases) { rail in
                        Text(rail.title).tag(rail)
                    }
                }

                Picker("Max slippage", selection: $maxSlippageBps) {
                    ForEach(Self.slippagePresets) { preset in
                        Text(preset.label).tag(preset.bps)
                    }
                }
                .pickerStyle(.segmented)

                HStack {
                    Spacer()
                    if isLoadingQuote {
                        ProgressView()
                            .controlSize(.small)
                    }
                    Button(activeQuote == nil ? "Get Verified Quote" : "Refresh Quote") {
                        fetchQuote()
                    }
                    .disabled(!securityProfile.allowsAnyCloud || isLoadingQuote || isSubmitting || ShieldedDecimalParser.parsePositiveAmount(sellAmount) == nil)
                }
            } header: {
                Text("Private swap")
            } footer: {
                if !securityProfile.allowsAnyCloud {
                    Text(securityProfile.refusalMessage(for: "Private swaps"))
                }
            }

            let hintContext = ShieldedHintContext(
                action: .unshield,
                tokenSymbol: sellTokenSymbol,
                amountDecimal: sellAmount,
                poolSnapshot: poolSnapshot,
                recentActivity: recentActivity,
                spendableNotes: spendableNotes,
                transport: transport,
                nowUnix: nowUnix
            )
            let hints = ShieldedPrivacyHintEngine.evaluate(hintContext)
            if !hints.isEmpty {
                Section("Privacy guidance") {
                    ShieldedPrivacyHintsBanner(hints: hints, tokenSymbol: sellTokenSymbol) { suggested in
                        sellAmount = suggested
                        invalidateQuote()
                    }
                }
            }

            if let errorMessage {
                Section {
                    ShieldedWalletProblemText(message: errorMessage)
                }
            }

            if let quote = activeQuote, let request = activeRequest {
                let verification = PrivateSwapQuoteVerifier.verify(
                    quote: quote,
                    against: request,
                    securityProfile: securityProfile,
                    consumedQuoteHashes: consumedHashesSnapshot,
                    nowUnix: nowUnix
                )
                quoteReviewSection(quote: quote, verification: verification, nowUnix: nowUnix)
            }

            if let submitted = submittedResponse {
                Section("Submitted") {
                    LabeledContent("Status") {
                        ShieldedWalletPill(words: submitted.status.title, color: .green)
                    }
                    LabeledContent("Transaction") {
                        ShieldedWalletAddress(address: submitted.txHash)
                    }
                }
            }
        }
        .formStyle(.grouped)
        .onChange(of: sourceChainId) { invalidateQuote() }
        .onChange(of: destinationChainId) { invalidateQuote() }
        .onChange(of: sellTokenSymbol) { invalidateQuote() }
        .onChange(of: buyTokenSymbol) { invalidateQuote() }
        .onChange(of: sellAmount) { invalidateQuote() }
        .onChange(of: maxSlippageBps) { invalidateQuote() }
        .onChange(of: preferredRail) { invalidateQuote() }
    }

    @ViewBuilder
    private func quoteReviewSection(
        quote: PrivateSwapQuote,
        verification: PrivateSwapVerificationResult,
        nowUnix: Int64
    ) -> some View {
        Section {
            HStack(spacing: 8) {
                Label(quote.rail.title, systemImage: quote.rail.systemImage)
                    .font(.headline)
                Spacer()
                if verification.isApproved {
                    ShieldedWalletPill(words: "Quote verified", color: .green)
                } else {
                    ShieldedWalletPill(words: "Blocked", color: .red)
                }
            }

            if let circuit = quote.isolatedTorCircuitId, !circuit.isEmpty {
                LabeledContent("Transport") {
                    ShieldedIsolatedTorBadge(circuitId: circuit)
                }
            }

            LabeledContent("Expected receive") {
                Text("\(ShieldedDecimalParser.formattedDisplay(quote.expectedBuyAmountDecimal)) \(quote.buyTokenSymbol)")
                    .fontWeight(.medium)
                    .monospacedDigit()
            }

            LabeledContent("Minimum received") {
                Text("\(ShieldedDecimalParser.formattedDisplay(quote.minBuyAmountDecimal)) \(quote.buyTokenSymbol)")
                    .monospacedDigit()
            }

            LabeledContent("Chainlink reference") {
                let age = quote.chainlinkOracle.ageSeconds(nowUnix: nowUnix)
                VStack(alignment: .trailing, spacing: 2) {
                    Text("\(ShieldedDecimalParser.formattedDisplay(quote.chainlinkOracle.referenceRateDecimal)) (\(quote.chainlinkOracle.pairLabel))")
                        .monospacedDigit()
                    Text("Oracle updated \(NoteLockReason.formatCountdown(age)) ago")
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                }
            }

            LabeledContent("Price impact") {
                Text(String(format: "%.2f%%", Double(quote.priceImpactBps) / 100.0))
                    .monospacedDigit()
            }

            LabeledContent("Fee") {
                Text("\(ShieldedDecimalParser.formattedDisplay(quote.feeDecimal)) \(quote.sellTokenSymbol)")
                    .monospacedDigit()
            }

            LabeledContent("Expires") {
                let remaining = max(0, quote.expiresAtUnix - nowUnix)
                Text(remaining == 0 ? "Expired" : "In \(NoteLockReason.formatCountdown(remaining))")
                    .monospacedDigit()
                    .foregroundStyle(remaining == 0 ? .red : .secondary)
            }

            LabeledContent("Quote SHA-256") {
                let sha = quote.exactQuoteSha256
                let shortSha = sha.count > 16 ? "\(sha.prefix(8))…\(sha.suffix(6))" : sha
                HStack(spacing: 4) {
                    Text(shortSha)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .tip(sha)
                    ShieldedCopyButton(text: sha, sensitive: true)
                        .buttonStyle(.borderless)
                        .accessibilityLabel("Copy quote SHA-256")
                }
            }

            if !verification.isApproved {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(verification.reasons) { reason in
                        ShieldedWalletProblemText(message: reason.message)
                    }
                }
                .padding(.vertical, 4)
            }

            HStack {
                if isSubmitting {
                    ProgressView()
                        .controlSize(.small)
                    Text("Submitting verified swap…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Confirm with Touch ID") {
                    confirmSwap(quote: quote, request: currentRequest)
                }
                .buttonStyle(.borderedProminent)
                .disabled(!verification.isApproved || isSubmitting)
            }
        } header: {
            Text("Verified quote review")
        }
    }

    private func loadChainsIfNeeded() async {
        guard chains.isEmpty else { return }
        if let response = try? await dataSource.loadSupportedChains() {
            chains = response.chains
        }
    }

    private func invalidateQuote() {
        activeQuote = nil
        activeRequest = nil
        errorMessage = nil
    }

    private func fetchQuote() {
        errorMessage = nil
        submittedResponse = nil
        let request = currentRequest
        isLoadingQuote = true
        Task {
            let interval = ShieldedPhase3Telemetry.signposter.beginInterval("PrivateSwapQuote")
            defer {
                ShieldedPhase3Telemetry.signposter.endInterval("PrivateSwapQuote", interval)
                isLoadingQuote = false
            }
            do {
                let quote = try await dataSource.requestPrivateSwapQuote(request)
                consumedHashesSnapshot = await ledger.snapshotConsumedHashes()
                activeRequest = request
                activeQuote = quote
            } catch {
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }

    private func confirmSwap(quote: PrivateSwapQuote, request: PrivateSwapQuoteRequest) {
        guard !isSubmitting else { return }
        errorMessage = nil
        isSubmitting = true
        Task {
            defer { isSubmitting = false }
            let authenticated = await onAuthenticateOwner(
                "confirm private swap of \(ShieldedDecimalParser.formattedDisplay(quote.sellAmountDecimal)) \(quote.sellTokenSymbol) to \(quote.buyTokenSymbol)"
            )
            guard authenticated else { return }

            let nowUnix = Int64(Date().timeIntervalSince1970)
            let snapshotConsumed = await ledger.snapshotConsumedHashes()
            let preCheck = PrivateSwapQuoteVerifier.verify(
                quote: quote,
                against: request,
                securityProfile: securityProfile,
                consumedQuoteHashes: snapshotConsumed,
                nowUnix: nowUnix
            )
            guard preCheck.isApproved, let verifiedSha = preCheck.verifiedQuoteSha256 else {
                errorMessage = preCheck.reasons.first?.message ?? "Quote failed fail-closed verification."
                return
            }

            do {
                let response = try await dataSource.executePrivateSwap(
                    PrivateSwapExecuteRequest(
                        quoteId: quote.quoteId,
                        exactQuoteSha256: verifiedSha,
                        isolatedTorCircuitId: quote.isolatedTorCircuitId
                    )
                )
                // Only record consumption in the UI ledger after the engine accepts/broadcasts,
                // so a cancelled Touch ID prompt or pre-broadcast rejection does not lock the UI.
                _ = await ledger.consumeQuoteHash(verifiedSha)
                consumedHashesSnapshot = await ledger.snapshotConsumedHashes()
                submittedResponse = response
                onSubmitted?(response)
            } catch let problem as ShieldedWalletProblem
                where problem.message == ShieldedWalletProblem.authenticationCancelled.message
            {
                return
            } catch {
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }
}

// MARK: - 3. 1-Click "Fund Private AI From Shielded Pool" View

/// Native macOS 1-click Private AI funding screen supporting zkAPI ETH,
/// Venice Base USDC (USD/DIEM credits), and Boundless Tempo USDC.e via fresh
/// single-use ephemeral addresses over isolated Tor circuits.
struct ShieldedFundPrivateAIView: View {
    let dataSource: any ShieldedWalletPhase3DataSource
    let securityProfile: SecurityProfile
    let ledger: ConsumedSwapQuoteLedger
    let knownPublicEOAs: Set<String>
    let sourceChainId: ShieldedChainId
    let suggestedDestination: (@MainActor (PrivateAIFundingTarget) async -> String?)?
    let onAuthenticateOwner: @MainActor (_ reason: String) async -> Bool
    let onFunded: ((PrivateAIFundingExecuteResponse) -> Void)?

    @State private var selectedTarget: PrivateAIFundingTarget = .zkapiEth
    @State private var amountText: String = "0.025"
    @State private var destinationDepositAddress: String = ""
    @State private var activeRequest: PrivateAIFundingQuoteRequest?
    @State private var activeQuote: PrivateAIFundingQuote?
    @State private var consumedHashesSnapshot: Set<String> = []
    @State private var usedEphemeralsSnapshot: Set<String> = []
    @State private var isLoadingQuote = false
    @State private var isSubmitting = false
    @State private var errorMessage: String?
    @State private var fundedResponse: PrivateAIFundingExecuteResponse?

    init(
        dataSource: any ShieldedWalletPhase3DataSource,
        securityProfile: SecurityProfile = .privateCloud,
        ledger: ConsumedSwapQuoteLedger = ConsumedSwapQuoteLedger(),
        knownPublicEOAs: Set<String> = [],
        sourceChainId: ShieldedChainId = .ethereum,
        suggestedDestination: (@MainActor (PrivateAIFundingTarget) async -> String?)? = nil,
        onAuthenticateOwner: @escaping @MainActor (_ reason: String) async -> Bool = ShieldedOwnerAuthenticator.authenticate,
        onFunded: ((PrivateAIFundingExecuteResponse) -> Void)? = nil
    ) {
        self.dataSource = dataSource
        self.securityProfile = securityProfile
        self.ledger = ledger
        self.knownPublicEOAs = knownPublicEOAs
        self.sourceChainId = sourceChainId
        self.suggestedDestination = suggestedDestination
        self.onAuthenticateOwner = onAuthenticateOwner
        self.onFunded = onFunded
        let initialTarget: PrivateAIFundingTarget = sourceChainId == .localTestchain ? .boundlessTempoUsdce : .zkapiEth
        self._selectedTarget = State(initialValue: initialTarget)
        self._amountText = State(initialValue: initialTarget.presetSourceAmounts[1])
    }

    private var sourceSymbolForTarget: String {
        selectedTarget == .zkapiEth ? "ETH" : "USDC"
    }

    private var normalizedDestinationDeposit: String? {
        let trimmed = destinationDepositAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private var currentRequest: PrivateAIFundingQuoteRequest {
        PrivateAIFundingQuoteRequest(
            target: selectedTarget,
            sourceChainId: sourceChainId,
            sourceTokenSymbol: sourceSymbolForTarget,
            sourceAmountDecimal: amountText.trimmingCharacters(in: .whitespacesAndNewlines),
            maxSlippageBps: 50,
            requireIsolatedTorCircuit: true,
            destinationDepositAddress: normalizedDestinationDeposit
        )
    }

    var body: some View {
        TimelineView(.everyMinute) { timeline in
            let nowUnix = Int64(timeline.date.timeIntervalSince1970)
            content(nowUnix: nowUnix)
        }
        .task(id: selectedTarget) {
            if let suggested = await suggestedDestination?(selectedTarget) {
                destinationDepositAddress = suggested
            }
        }
    }

    @ViewBuilder
    private func content(nowUnix: Int64) -> some View {
        Form {
            Section {
                VStack(spacing: 8) {
                    ForEach(PrivateAIFundingTarget.allCases) { target in
                        PrivateAITargetCard(
                            target: target,
                            isSelected: selectedTarget == target,
                            isAllowed: target.isAllowed(under: securityProfile)
                        ) {
                            selectedTarget = target
                            amountText = target.presetSourceAmounts[1]
                            destinationDepositAddress = ""
                            invalidateQuote()
                        }
                    }
                }
                .padding(.vertical, 2)
            } header: {
                Text("Fund Private AI from shielded pool")
            } footer: {
                Text("Each funding transfer derives a fresh one-time ephemeral address so your Private AI rail cannot be linked to your main public wallet.")
            }

            Section {
                HStack(spacing: 8) {
                    ForEach(selectedTarget.presetSourceAmounts, id: \.self) { preset in
                        let selected = amountText.trimmingCharacters(in: .whitespacesAndNewlines) == preset
                        Button("\(preset) \(sourceSymbolForTarget)") {
                            amountText = preset
                            invalidateQuote()
                        }
                        .controlSize(.small)
                        .buttonStyle(.bordered)
                        .tint(selected ? .accentColor : .secondary)
                    }
                    Spacer()
                }

                TextField("Amount", text: $amountText, prompt: Text(selectedTarget.presetSourceAmounts.first ?? "25"))
                    .monospacedDigit()
                    .textFieldStyle(.roundedBorder)
                    .onChange(of: amountText) { invalidateQuote() }

                VStack(alignment: .leading, spacing: 4) {
                    Text("Provider deposit address (optional · 2-hop auto-activate)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    TextField(
                        "Provider deposit address",
                        text: $destinationDepositAddress,
                        prompt: Text("0x… EIP-55 (leave empty for ephemeral-only)")
                    )
                    .labelsHidden()
                    .font(.system(.callout, design: .monospaced))
                    .textFieldStyle(.roundedBorder)
                    .onChange(of: destinationDepositAddress) { invalidateQuote() }
                }

                HStack {
                    Spacer()
                    if isLoadingQuote {
                        ProgressView()
                            .controlSize(.small)
                    }
                    Button(activeQuote == nil ? "Prepare 1-Click Funding Quote" : "Refresh Quote") {
                        fetchFundingQuote()
                    }
                    .disabled(
                        !selectedTarget.isAllowed(under: securityProfile)
                            || isLoadingQuote
                            || isSubmitting
                            || ShieldedDecimalParser.parsePositiveAmount(amountText) == nil
                    )
                }
            } header: {
                Text("Amount (\(sourceSymbolForTarget))")
            } footer: {
                if !selectedTarget.isAllowed(under: securityProfile) {
                    Text(securityProfile.refusalMessage(for: selectedTarget.title))
                }
            }

            if let errorMessage {
                Section {
                    ShieldedWalletProblemText(message: errorMessage)
                }
            }

            if let quote = activeQuote, let request = activeRequest {
                let verification = PrivateAIFundingVerifier.verify(
                    quote: quote,
                    against: request,
                    securityProfile: securityProfile,
                    previouslyUsedEphemeralAddresses: usedEphemeralsSnapshot,
                    knownPublicEOAs: knownPublicEOAs,
                    consumedQuoteHashes: consumedHashesSnapshot,
                    nowUnix: nowUnix
                )
                fundingReviewSection(quote: quote, verification: verification, nowUnix: nowUnix)
            }

            if let funded = fundedResponse {
                Section("Funding submitted") {
                    LabeledContent("Status") {
                        HStack(spacing: 6) {
                            ShieldedWalletPill(words: funded.status.title, color: .green)
                            if funded.isActivated {
                                ShieldedWalletPill(words: "2-Hop Activated", color: .green)
                            } else {
                                ShieldedWalletPill(words: "Funded (Ephemeral)", color: .blue)
                            }
                        }
                    }
                    LabeledContent("One-time address") {
                        ShieldedWalletAddress(address: funded.freshEphemeralAddress)
                    }
                    if let dest = funded.destinationDepositAddress, !dest.isEmpty {
                        LabeledContent("Provider deposit") {
                            ShieldedWalletAddress(address: dest)
                        }
                    }
                    LabeledContent("Hop 1 (0zk → ephemeral)") {
                        ShieldedWalletAddress(address: funded.txHash)
                    }
                    if let actHash = funded.activationTxHash, !actHash.isEmpty {
                        LabeledContent("Hop 2 (ephemeral → AI rail)") {
                            ShieldedWalletAddress(address: actHash)
                        }
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    @ViewBuilder
    private func fundingReviewSection(
        quote: PrivateAIFundingQuote,
        verification: PrivateAIFundingVerificationResult,
        nowUnix: Int64
    ) -> some View {
        Section("Verified 1-click funding review") {
            HStack(spacing: 8) {
                Label(quote.target.title, systemImage: quote.target.systemImage)
                    .font(.headline)
                Spacer()
                if verification.isApproved {
                    ShieldedWalletPill(words: "Verified", color: .green)
                } else {
                    ShieldedWalletPill(words: "Blocked", color: .red)
                }
            }

            LabeledContent("Fresh one-time address") {
                VStack(alignment: .trailing, spacing: 4) {
                    ShieldedWalletAddress(address: quote.freshEphemeralAddress, sensitive: true, wrappedFull: true)
                    HStack(spacing: 6) {
                        ShieldedWalletPill(words: "Index #\(quote.addressIndex) · One-time", color: .green)
                        InfoButton(
                            "One-time ephemeral funding address",
                            note: "Derived exclusively for this funding event. Cloak hard-blocks address reuse and refuses any address matching your public EOA."
                        )
                    }
                }
            }

            if let dest = quote.destinationDepositAddress, !dest.isEmpty {
                LabeledContent("Hop 2 provider deposit") {
                    VStack(alignment: .trailing, spacing: 4) {
                        ShieldedWalletAddress(address: dest, sensitive: true, wrappedFull: true)
                        ShieldedWalletPill(words: "Auto-activate", color: .blue)
                    }
                }
            }

            LabeledContent("Network isolation") {
                ShieldedIsolatedTorBadge(circuitId: quote.isolatedTorCircuitId)
            }

            LabeledContent("Route") {
                Text(quote.routeSummary)
                    .font(.callout)
                    .multilineTextAlignment(.trailing)
                    .fixedSize(horizontal: false, vertical: true)
            }

            LabeledContent("Estimated AI credits") {
                Text("~$\(ShieldedDecimalParser.formattedDisplay(quote.estimatedAiCreditsUsd, maxFractionDigits: 2))")
                    .fontWeight(.semibold)
                    .monospacedDigit()
            }

            LabeledContent("Minimum received") {
                Text("\(ShieldedDecimalParser.formattedDisplay(quote.minReceivedDecimal)) \(quote.destinationTokenSymbol)")
                    .monospacedDigit()
            }

            LabeledContent("Chainlink reference") {
                let age = quote.chainlinkOracle.ageSeconds(nowUnix: nowUnix)
                Text("\(ShieldedDecimalParser.formattedDisplay(quote.chainlinkReferenceRateDecimal)) (\(quote.chainlinkOracle.pairLabel)) · \(NoteLockReason.formatCountdown(age)) ago")
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }

            LabeledContent("Fee") {
                Text("\(ShieldedDecimalParser.formattedDisplay(quote.feeDecimal)) \(quote.sourceTokenSymbol)")
                    .monospacedDigit()
            }

            LabeledContent("Expires") {
                let remaining = max(0, quote.expiresAtUnix - nowUnix)
                Text(remaining == 0 ? "Expired" : "In \(NoteLockReason.formatCountdown(remaining))")
                    .monospacedDigit()
                    .foregroundStyle(remaining == 0 ? .red : .secondary)
            }

            if !quote.privacyGuarantees.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("What this protects")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ForEach(quote.privacyGuarantees, id: \.self) { line in
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Image(systemName: "checkmark.shield")
                                .font(.caption2)
                                .foregroundStyle(.green)
                                .accessibilityHidden(true)
                            Text(line)
                                .font(.caption)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                .padding(.vertical, 2)
            }

            if !quote.residualRisks.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Residual risks")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ForEach(quote.residualRisks, id: \.self) { risk in
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Image(systemName: "exclamationmark.triangle")
                                .font(.caption2)
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            Text(risk)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                .padding(.vertical, 2)
            }

            if !verification.isApproved {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(verification.reasons) { reason in
                        ShieldedWalletProblemText(message: reason.message)
                    }
                }
                .padding(.vertical, 4)
            }

            HStack {
                if isSubmitting {
                    ProgressView()
                        .controlSize(.small)
                    Text("Funding \(quote.target.shortTitle)…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Fund \(quote.target.shortTitle) with Touch ID") {
                    confirmFunding(quote: quote, request: currentRequest)
                }
                .buttonStyle(.borderedProminent)
                .disabled(!verification.isApproved || isSubmitting)
            }
        }
    }

    private func invalidateQuote() {
        activeQuote = nil
        activeRequest = nil
        errorMessage = nil
    }

    private func fetchFundingQuote() {
        errorMessage = nil
        fundedResponse = nil
        let request = currentRequest
        isLoadingQuote = true
        Task {
            let interval = ShieldedPhase3Telemetry.signposter.beginInterval("PrivateAIFundQuote")
            defer {
                ShieldedPhase3Telemetry.signposter.endInterval("PrivateAIFundQuote", interval)
                isLoadingQuote = false
            }
            do {
                let quote = try await dataSource.requestPrivateAIFundingQuote(request)
                consumedHashesSnapshot = await ledger.snapshotConsumedHashes()
                usedEphemeralsSnapshot = await ledger.snapshotUsedEphemeralAddresses()
                activeRequest = request
                activeQuote = quote
            } catch {
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }

    private func confirmFunding(quote: PrivateAIFundingQuote, request: PrivateAIFundingQuoteRequest) {
        guard !isSubmitting else { return }
        errorMessage = nil
        isSubmitting = true
        Task {
            defer { isSubmitting = false }
            let authenticated = await onAuthenticateOwner(
                "fund \(quote.target.title) with \(ShieldedDecimalParser.formattedDisplay(quote.sourceAmountDecimal)) \(quote.sourceTokenSymbol) from shielded pool"
            )
            guard authenticated else { return }

            let nowUnix = Int64(Date().timeIntervalSince1970)
            let snapshotConsumed = await ledger.snapshotConsumedHashes()
            let snapshotUsedEphemerals = await ledger.snapshotUsedEphemeralAddresses()
            let preCheck = PrivateAIFundingVerifier.verify(
                quote: quote,
                against: request,
                securityProfile: securityProfile,
                previouslyUsedEphemeralAddresses: snapshotUsedEphemerals,
                knownPublicEOAs: knownPublicEOAs,
                consumedQuoteHashes: snapshotConsumed,
                nowUnix: nowUnix
            )
            guard preCheck.isApproved, let verifiedSha = preCheck.verifiedQuoteSha256 else {
                errorMessage = preCheck.reasons.first?.message ?? "Private AI funding quote failed verification."
                return
            }

            do {
                let response = try await dataSource.executePrivateAIFunding(
                    PrivateAIFundingExecuteRequest(
                        quoteId: quote.quoteId,
                        exactQuoteSha256: verifiedSha,
                        freshEphemeralAddress: quote.freshEphemeralAddress,
                        isolatedTorCircuitId: quote.isolatedTorCircuitId
                    )
                )
                _ = await ledger.consumeQuoteHash(verifiedSha)
                if let normalizedEph = preCheck.normalizedEphemeralAddress {
                    _ = await ledger.recordUsedEphemeralAddress(normalizedEph)
                }
                consumedHashesSnapshot = await ledger.snapshotConsumedHashes()
                usedEphemeralsSnapshot = await ledger.snapshotUsedEphemeralAddresses()
                fundedResponse = response
                onFunded?(response)
            } catch let problem as ShieldedWalletProblem
                where problem.message == ShieldedWalletProblem.authenticationCancelled.message
            {
                return
            } catch {
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }
}

private struct PrivateAITargetCard: View {
    let target: PrivateAIFundingTarget
    let isSelected: Bool
    let isAllowed: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: target.systemImage)
                    .font(.title3)
                    .foregroundStyle(isSelected ? Color.accentColor : .secondary)
                    .frame(width: 24)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(target.title)
                            .font(.body.weight(.semibold))
                        ShieldedWalletPill(words: target.destinationChainId.shortName, color: .secondary)
                        if !isAllowed {
                            ShieldedWalletPill(words: "Blocked by profile", color: .orange)
                        }
                        Spacer()
                        if isSelected {
                            Image(systemName: "checkmark.circle.fill")
                                .foregroundStyle(Color.accentColor)
                                .accessibilityHidden(true)
                        }
                    }

                    Text(target.subtitle)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                isSelected ? Color.accentColor.opacity(0.09) : Color.primary.opacity(0.03),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .strokeBorder(
                        isSelected ? Color.accentColor.opacity(0.55) : Color.primary.opacity(0.08),
                        lineWidth: isSelected ? 1.5 : 1
                    )
            )
            .opacity(isAllowed ? 1 : 0.65)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(target.title)
        .accessibilityValue(isAllowed ? target.subtitle : "Blocked by current security profile. \(target.subtitle)")
        .accessibilityAddTraits(isSelected ? [.isSelected] : [])
    }
}

/// Compact badge showing the dedicated isolated Tor circuit bound to a quote.
struct ShieldedIsolatedTorBadge: View {
    let circuitId: String
    @Environment(\.colorScheme) private var scheme

    private var shortCircuit: String {
        let trimmed = circuitId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > 16 else { return trimmed }
        return "\(trimmed.prefix(10))…\(trimmed.suffix(4))"
    }

    var body: some View {
        HStack(spacing: 5) {
            Image(systemName: "lock.shield.fill")
                .font(.caption2)
                .accessibilityHidden(true)
            Text("Isolated Tor · \(shortCircuit)")
                .font(.caption2.weight(.semibold).monospaced())
                .lineLimit(1)
        }
        .foregroundStyle(scheme == .dark ? Color.green.mix(with: .white, by: 0.25) : Color.green.mix(with: .black, by: 0.38))
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(Color.green.opacity(scheme == .dark ? 0.22 : 0.14), in: Capsule())
        .fixedSize()
        .tip("Dedicated Tor circuit: \(circuitId)")
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Isolated Tor circuit \(shortCircuit)")
    }
}
#endif
