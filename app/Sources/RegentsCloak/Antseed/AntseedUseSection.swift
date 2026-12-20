import CloakAntseed
import SwiftUI

/// Buying inference: run Antseed's buyer, try a model, and move USDC in and out of Antseed credits.
struct AntseedUseSection: View {
    let mode: AntseedMode
    let settings: AppSettings
    @Binding var selection: AntseedMarket.Offering.Key?
    let back: () -> Void
    let browseFree: () -> Void
    let openColony: () -> Void
    var openPrivateFunds: () -> Void = {}
    let refreshMarket: () -> Void
    let confirm: (AntseedConfirm) -> Void
    @State private var model = ""; @State private var prompt = ""; @State private var amount = ""
    @ScaledMetric(relativeTo: .body) private var replyMaxHeight: CGFloat = 240
    @AppStorage("antseedRequireVerifier") private var requireVerifier = false

    private func startBuyer() { mode.startBuyer(requireVerifier: requireVerifier) }

    private func confirmVerifierRepair(pinned: String, installed: String?) {
        let stateDesc = installed.map { "Currently \($0) is installed; " } ?? ""
        let cmd = "npm install --ignore-scripts \(AntseedVerifierDrift.packageName)@\(pinned)"
        let msg = "\(stateDesc)Cloak will run `\(cmd)` inside ~/.antseed/plugins "
            + "and verify version \(pinned) before restarting an owned buyer."
        confirm(AntseedConfirm(
            title: "Repair Antseed verifier (\(pinned))?",
            message: msg,
            button: "Repair Verifier",
            action: .repairVerifier(pinned: pinned, installed: installed),
            reason: "Authenticate to install pinned \(AntseedVerifierDrift.packageName)@\(pinned)."
        ))
    }

    private var running: Bool { mode.buyer == .on || mode.buyer == .outside }
    private var address: String? { if case .ready(let address) = mode.wallet { address } else { nil } }
    private var asking: Bool { mode.reply == .asking }

    var body: some View {
        if let pending = selection {
            Section("Network offer") {
                if mode.loadingMarket {
                    AntseedAdaptiveRow {
                        ProgressView("Checking offer…").controlSize(.small)
                    } trailing: {
                        Button("Stop waiting") { mode.cancelMarketRefresh() }.controlSize(.small).fixedSize()
                    }
                } else if mode.marketNeedsTor && settings.antseedTorUnavailable {
                    let torMsg = settings.effectiveSecurityProfile == .privateCloud
                        ? "Start Tor in Cloak to check this offer, or turn off Tor routing in Settings → Connected Apps → Firewall."
                        : "Start Tor in Cloak to check this offer."
                    InlineStartTorBanner(message: torMsg, settings: settings)
                } else if mode.marketFailure != nil || mode.market == nil {
                    AntseedAdaptiveRow {
                        Text(verbatim: mode.marketNeedsTor ? "Ready to check this offer again." : mode.marketFailure?.words ?? "Offer not checked yet.")
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    } trailing: {
                        Button("Check now", action: refreshMarket).controlSize(.small).fixedSize()
                    }
                } else if let market = mode.market, let offer = market.offerings.first(where: { $0.key == pending && $0.chat }) {
                    AntseedAdaptiveRow {
                        AntseedSnapshotTime(market: market, failed: false).font(.caption).foregroundStyle(.secondary)
                    } trailing: {
                        Button("Check now", action: refreshMarket).controlSize(.small).fixedSize()
                    }
                    review(offer)
                } else {
                    Text("This chat route is no longer listed. Choose another offer in Network.").fixedSize(horizontal: false, vertical: true)
                }
                TMFlowLayout(spacing: 8) {
                    Button("Back to Network", action: back).fixedSize()
                    Button("Dismiss") { selection = nil }.fixedSize()
                }.controlSize(.small)
            }
        }
        if case .ready = mode.setup { buyer } else { AntseedSetupSection(mode: mode, openColony: openColony) }
    }

    @ViewBuilder private func review(_ offer: AntseedMarket.Offering) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: offer.marketTitle).fontWeight(.medium).lineLimit(2).truncationMode(.middle).help(offer.marketTitle)
            Text(verbatim: offer.sellerRoute).font(.callout).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle).help(offer.sellerRoute)
        }
        let route = offer.peerRoute
        AntseedCopyable(text: route ?? offer.service)
        if route == nil {
            Text("Model only. The seller and price can change.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        if case .ready = mode.setup {
            let match = mode.models.first { $0.id == route } ?? mode.models.first { $0.id == offer.service }
            if running, mode.modelsUnavailable {
                Text("Refresh the buyer’s models in Try to check this route.").fixedSize(horizontal: false, vertical: true)
            } else if running, let match {
                if let route, match.id != route {
                    Text("The buyer lists this model without a fixed provider. The seller and price can change.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Button("Select in Try") { model = match.id; selection = nil }.fixedSize().disabled(asking)
            } else {
                AntseedAdaptiveRow {
                    Text(
                        running
                            ? "This model hasn’t appeared in the buyer’s list yet."
                            : "Start the buyer to check availability. No prompt will be sent."
                    )
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    if running {
                        Button("Refresh Models") { Task { await mode.recheck() } }.controlSize(.small).fixedSize()
                    } else if mode.buyer == .off || { if case .failed = mode.buyer { true } else { false } }() {
                        Button("Start Buyer", action: startBuyer).buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                    }
                }
            }
        } else {
            Text("Finish setup to check availability. Your comparison stays in Network.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder private var buyer: some View {
        AntseedActionGuideSection(steps: AntseedActionGraph.useSteps(mode: mode)) { intent in
            switch intent {
            case .startBuyer: startBuyer()
            case .refreshBuyerModels, .checkCliSetup: Task { await mode.recheck() }
            case .browseFreeOffers: browseFree()
            case .browseNetwork: back()
            case .refreshBalance: Task { await mode.refreshBalance() }
            case .switchToColony: openColony()
            case .openPrivateFunds: openPrivateFunds()
            case .repairVerifier:
                if let pinned = mode.verifierDrift.pinnedVersion {
                    confirmVerifierRepair(pinned: pinned, installed: mode.verifierDrift.installedVersion)
                }
            default: break
            }
        }
        Section("Status") {
            if mode.buyer != .outside {
                Picker("Peer verification", selection: $requireVerifier) {
                    Text("Antseed settings").tag(false)
                    Text("Required").tag(true)
                }
                .disabled(mode.owns(.buyer))
                .help("Required checks the verifier at startup and refuses unverified sellers.")
            }
            verifierDriftRow
            AntseedProcessRow(mode: mode, role: .buyer, start: startBuyer)
            if mode.buyer == .outside {
                Text("Antseed is already running outside Cloak. Cloak leaves it alone.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if running {
                LabeledContent("Peers") { Text(verbatim: mode.buyerStatus?.peerCount?.formatted() ?? "—").monospacedDigit() }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Direct loopback address (or route through Connected Apps for Privacy Shield):").font(.callout)
                    AntseedCopyable(text: "http://127.0.0.1:\(Antseed.buyerPort)/v1")
                }
                DesktopWorkflowStrip(
                    title: "Local Agents & Privacy Shield",
                    summary: "Cloak Firewall → 127.0.0.1:\(Antseed.buyerPort)"
                ) {
                    Button("Connected Apps", systemImage: "app.connected.to.app.below.fill") {
                        AppDelegate.current?.showAgents()
                    }
                    CopyPromptButton(title: "Copy Agent Setup", copiedTitle: "Copied Setup") {
                        let chosen = model.trimmingCharacters(in: .whitespacesAndNewlines)
                        let addr = AppDelegate.current?.door.address ?? "http://127.0.0.1:8742/v1"
                        return """
                        Route OpenAI-compatible requests through Cloak Incognito (\(addr)) for secret blocking and PII masking:
                        X-Cloak-Route: antseed
                        Model: \(chosen.isEmpty ? "any model listed by GET /v1/models" : chosen)
                        Verify the Antseed buyer is running in Cloak → Work → Antseed → Use.
                        """
                    }
                    Button("Private Funds", systemImage: "lock.shield", action: openPrivateFunds)
                }
            }
            AntseedLog(lines: mode.log[.buyer] ?? [])
        }
        if running { tryBox }
        if let address {
            funds(address)
        } else if mode.wallet == .missing {
            Section("Add Funds") {
                Text(
                    "Start the buyer above to create your Antseed Base wallet address. "
                        + "Once created, send at least $1 USDC on Base (or start with Free offers on Network)."
                )
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                TMFlowLayout(spacing: 8) {
                    if !running { Button("Start Buyer to Create Wallet", action: startBuyer).buttonStyle(.cloakProminent).fixedSize() }
                    Button("Browse Free Offers", action: browseFree).fixedSize()
                }.controlSize(.small)
            }
        }
    }

    @ViewBuilder private var verifierDriftRow: some View {
        switch mode.verifierDrift {
        case .drifted(let pinned, let installed):
            AntseedAdaptiveRow {
                VStack(alignment: .leading, spacing: 2) {
                    Label("Peer verifier drifted (\(installed) → \(pinned))", systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                    Text("Verified peers require \(AntseedVerifierDrift.packageName)@\(pinned).")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            } trailing: {
                Button(mode.repairingVerifier ? "Repairing…" : "Repair Verifier (\(pinned))…") {
                    confirmVerifierRepair(pinned: pinned, installed: installed)
                }
                .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                .disabled(mode.repairingVerifier)
            }
        case .missing(let pinned) where requireVerifier || mode.reply == .verifierMismatch:
            AntseedAdaptiveRow {
                VStack(alignment: .leading, spacing: 2) {
                    Label("Pinned verifier not installed (\(pinned))", systemImage: "exclamationmark.shield")
                        .foregroundStyle(.orange)
                    Text("Install \(AntseedVerifierDrift.packageName)@\(pinned) with --ignore-scripts before sending.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            } trailing: {
                Button(mode.repairingVerifier ? "Repairing…" : "Install Verifier (\(pinned))…") {
                    confirmVerifierRepair(pinned: pinned, installed: nil)
                }
                .controlSize(.small).fixedSize()
                .disabled(mode.repairingVerifier)
            }
        case .unsafePath(let detail):
            Label(detail, systemImage: "exclamationmark.triangle.fill")
                .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
        case .aligned(let pinned) where requireVerifier:
            LabeledContent("Peer verifier") {
                Text(verbatim: "\(pinned) (pinned)").monospacedDigit().foregroundStyle(.secondary)
            }
        default:
            EmptyView()
        }
    }

    private var tryBox: some View {
        Section("Try") {
            if mode.modelsUnavailable {
                AntseedFailureRow(failure: AntseedFailure("Couldn’t read buyer models")) { Task { await mode.recheck() } }
            } else if mode.models.isEmpty {
                AntseedAdaptiveRow {
                    Text("No models yet. Antseed is still finding sellers.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    TMFlowLayout(spacing: 8) {
                        Button("Refresh Models") { Task { await mode.recheck() } }.controlSize(.small).fixedSize()
                        Button("Browse Network", action: back).controlSize(.small).fixedSize()
                    }
                }
            }
            if !mode.models.isEmpty {
                Picker("Model", selection: $model) {
                    Text("Choose").tag("")
                    ForEach(mode.models) { Text(verbatim: label($0)).lineLimit(1).truncationMode(.middle).tag($0.id) }
                }
                .disabled(asking || mode.modelsUnavailable)
                if let chosen = mode.models.first(where: { $0.id == model }) {
                    Text(verbatim: label(chosen)).font(.callout).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                    Text(verbatim: chosen.id).font(.caption.monospaced()).textSelection(.enabled)
                        .environment(\.layoutDirection, .leftToRight).fixedSize(horizontal: false, vertical: true)
                    Text("Ask sends the prompt to Antseed and may spend credits. Prices can change.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                TextField("Prompt", text: $prompt, prompt: Text("Say hello in five words"), axis: .vertical).lineLimit(2...6).disabled(asking)
                AntseedAdaptiveRow {
                    if model.isEmpty { Text("Choose a model").font(.caption).foregroundStyle(.secondary) }
                } trailing: {
                    if asking {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small).accessibilityLabel("Asking")
                            Button("Cancel") { mode.cancelQuestion() }.fixedSize()
                        }
                    } else {
                        Button("Ask") { mode.ask(model: model, prompt: prompt) }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                            .disabled(mode.modelsUnavailable || !mode.models.contains { $0.id == model } || prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
                switch mode.reply {
                case .asking:
                    Text("Cancelling stops the wait. A sent request may still incur charges.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                case .answer(let text):
                    if text.count > 320 || text.lazy.filter(\.isNewline).count > 8 {
                        ScrollView {
                            Text(verbatim: text).frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                        }.scrollIndicators(.visible).frame(maxHeight: min(replyMaxHeight, 360))
                    } else {
                        Text(verbatim: text).frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                    }
                    TMFlowLayout(spacing: 8) {
                        Button("Continue in Local Chat", systemImage: "bubble.left.and.bubble.right") {
                            guard let app = AppDelegate.current else { return }
                            let chat = app.conversations
                            chat.kind = .llama
                            chat.compose("Analyze this Antseed reply locally:\n\n\(text)")
                            app.showChat()
                        }
                        .controlSize(.small)
                        .fixedSize()
                        Button("Connected Apps", systemImage: "app.connected.to.app.below.fill") {
                            AppDelegate.current?.showAgents()
                        }
                        .controlSize(.small)
                        .fixedSize()
                    }
                case .verifierMismatch:
                    Label("Antseed’s verifier version changed.", systemImage: "exclamationmark.shield")
                    TMFlowLayout(spacing: 8) {
                        if let pinned = mode.verifierDrift.pinnedVersion {
                            Button(mode.repairingVerifier ? "Repairing…" : "Repair Verifier (\(pinned))…") {
                                requireVerifier = true
                                confirmVerifierRepair(pinned: pinned, installed: mode.verifierDrift.installedVersion)
                            }
                            .buttonStyle(.cloakProminent)
                            .disabled(mode.repairingVerifier)
                            .help("Reinstall the exact pinned verifier with --ignore-scripts. Your question stays here.")
                        }
                        if mode.owns(.buyer) {
                            Button("Restart with Verification") {
                                Task {
                                    await mode.stopBuyer()
                                    guard mode.buyer == .off else { return }
                                    requireVerifier = true
                                    startBuyer()
                                }
                            }
                            .help("Reload the required verifier. Your question stays here.")
                        }
                    }
                    if !mode.owns(.buyer) {
                        Text("After repairing, stop the external buyer and start it here with verification required.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                case .failed(let words):
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: words).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                        Text("Ask again, or choose another model.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                case nil: EmptyView()
                }
            }
        }
        .onChange(of: mode.models) {
            if !mode.models.contains(where: { $0.id == model }) { model = ""; mode.cancelQuestion() }
        }
        .onChange(of: model) { mode.cancelQuestion() }
        .onChange(of: prompt) { mode.cancelQuestion() }
        .onDisappear { mode.cancelQuestion() }
    }

    @ViewBuilder private func funds(_ address: String) -> some View {
        Section {
            if let failure = mode.balanceFailure { AntseedFailureRow(failure: failure) { Task { await mode.refreshBalance() } } }
            LabeledContent("Wallet USDC") { Text(verbatim: usdc(mode.balance?.walletUSDC)).monospacedDigit() }
            LabeledContent("Credits") { Text(verbatim: usdc(mode.balance?.depositsAvailable)).monospacedDigit() }
            LabeledContent("Reserved") { Text(verbatim: usdc(mode.balance?.depositsReserved)).monospacedDigit() }
            if let event = mode.deposit?.status?.lastEvent {
                AntseedAdaptiveRow {
                    Text("Last deposit")
                } trailing: {
                    HStack(spacing: 8) {
                        if let units = event.amountBaseUnits { Text(verbatim: AntseedFormat.usdcUnits(units)).monospacedDigit() }
                        depositPill(event)
                    }
                }
                if let rawErr = event.error?.trimmingCharacters(in: .whitespacesAndNewlines), !rawErr.isEmpty {
                    let sep = rawErr.hasSuffix(".") || rawErr.hasSuffix("!") || rawErr.hasSuffix("?") ? " " : ". "
                    AntseedNote("\(rawErr)\(sep)Check the wallet and credit balance before retrying.")
                }
            }
        } header: {
            AntseedAdaptiveRow {
                Text("Balance")
            } trailing: {
                Button("Refresh") { Task { await mode.refreshBalance() } }.controlSize(.small).fixedSize()
            }
        }
        Section("Add Funds") {
            AntseedCopyable(text: address)
            AntseedBullets(["Send only USDC on Base.", "The first deposit must be at least $1.", "While Antseed runs, it moves USDC into credits by itself. It takes a small fixed fee and needs no ETH."])
            AntseedAdaptiveRow {
                Text("Move settled USDC earnings into Privacy Pools v2 or RAILGUN over Tor (2-step public → shield).")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } trailing: {
                Button("Shield via Private Funds…", action: openPrivateFunds)
                    .controlSize(.small).fixedSize()
            }
        }
        Section("Withdraw") {
            let valid = AntseedAction.amount(amount, decimals: 6)
            let availRaw = mode.balance?.depositsAvailable
            let availState = Antseed.hasPositiveDecimal(availRaw) // nil = unknown/unloaded, false = $0, true = > 0
            let exceeds: Bool = {
                guard let valid, let availRaw, availState == true else { return availState == false }
                return Antseed.compareDecimal(valid, availRaw) == .orderedDescending
            }()
            let knownNoGas = Antseed.hasPositiveUnits(mode.ants?.wallet?.eth) == false || mode.sellerStatus?.health?.gas?.depleted == true
            TextField("USDC amount", text: $amount, prompt: Text("10.00")).textFieldStyle(.roundedBorder).monospacedDigit().environment(\.layoutDirection, .leftToRight)
            AntseedAdaptiveRow {
                if availState == nil {
                    Text("Refresh balance to check available credits.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else if availState == false {
                    Text("No credits available to withdraw.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else if valid == nil {
                    Text("Enter a positive amount with up to six decimal places.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else if exceeds {
                    Text(verbatim: "Amount exceeds available credits (\(usdc(availRaw))).").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
            } trailing: {
                HStack(spacing: 8) {
                    AntseedPressPill(mode: mode) { if case .buyerWithdraw = $0 { true } else { false } }
                    Button("Withdraw") {
                        guard let valid else { return }
                        confirm(AntseedConfirm(title: "Withdraw \(valid) USDC?", message: "\(valid) USDC moves from your Antseed credits back to your wallet.", button: "Withdraw", action: .buyerWithdraw(usdc: valid), reason: "Authenticate to withdraw \(valid) USDC from Antseed."))
                    }.controlSize(.small).fixedSize().disabled(!mode.canUseWallet || valid == nil || availState != true || exceeds)
                }
            }
            AntseedAdaptiveRow {
                Text(knownNoGas ? "Needs a little ETH on Base for gas before authorizing withdrawals." : "One time, before your first withdrawal. Needs a little ETH on Base.")
                    .font(.caption).foregroundStyle(knownNoGas ? .orange : .secondary).fixedSize(horizontal: false, vertical: true)
            } trailing: {
                HStack(spacing: 8) {
                    AntseedPressPill(mode: mode) { $0 == .authorizeSelf }
                    Button("Allow Withdrawals") {
                        confirm(AntseedConfirm(title: "Allow withdrawals?", message: "A one-time step before your first withdrawal. It is a transaction on Base, paid with a little ETH.", button: "Allow Withdrawals", action: .authorizeSelf, reason: "Authenticate to allow withdrawals from Antseed."))
                    }.controlSize(.small).fixedSize().disabled(!mode.canUseWallet || knownNoGas)
                }
            }
        }.onChange(of: mode.wallet) { amount = "" }
    }

    private func label(_ model: AntseedModel) -> String {
        let n = model.name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "", id = model.id.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = n.isEmpty ? (id.isEmpty ? "Unknown model" : id) : n
        guard let input = model.price?.input, let output = model.price?.output else { return title }
        return "\(title) · \(AntseedFormat.price(input, output))"
    }

    private func usdc(_ text: String?) -> String { AntseedFormat.usdDecimal(text) }

    private func depositPill(_ event: AntseedDeposits.Event) -> CalmStatusLabel {
        switch event.phase {
        case "credited": CalmStatusLabel("Added", .ready)
        case "received": CalmStatusLabel("Received", .working)
        case "sweeping": CalmStatusLabel("Moving", .working)
        case "error": CalmStatusLabel("Failed", .blocked)
        default: CalmStatusLabel("Waiting", .off)
        }
    }
}
