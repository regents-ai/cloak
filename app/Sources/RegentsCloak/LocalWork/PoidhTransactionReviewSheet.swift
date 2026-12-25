import AppKit
import CloakChat
import SwiftUI

enum PoidhActionSheetMode: Identifiable, Equatable {
    case createClaim(id: PoidhID, title: String, initialProofURL: String? = nil, initialFilePath: String? = nil)
    case joinOpenBounty(id: PoidhID, title: String, minContributionWei: String?)
    case withdraw(network: PoidhID.Network, amountEth: String)
    case createBounty(draft: PoidhLocalDraftDTO?)
    case governanceAction(id: PoidhID, title: String, actionTitle: String, summary: String, action: PoidhTxActionRequest)
    case reviewProposal(op: PoidhOpRecordDTO)

    var id: String {
        switch self {
        case .createClaim(let bid, _, _, _): "claim:\(bid.network.slug):\(bid.number)"
        case .joinOpenBounty(let bid, _, _): "join:\(bid.network.slug):\(bid.number)"
        case .withdraw(let net, _): "withdraw:\(net.slug)"
        case .createBounty(let draft): "create:\(draft?.draftId ?? "new")"
        case .governanceAction(let bid, _, let actionTitle, _, _): "gov:\(bid.network.slug):\(bid.number):\(actionTitle)"
        case .reviewProposal(let op): "proposal:\(op.opId)"
        }
    }

    var sheetTitle: String {
        switch self {
        case .createClaim: "Submit Proof Claim"
        case .joinOpenBounty: "Add ETH to Open Pool"
        case .withdraw: "Withdraw Pending ETH"
        case .createBounty: "Create POIDH Bounty"
        case .governanceAction(_, _, let actionTitle, _, _): actionTitle
        case .reviewProposal(let op): "Review Agent Proposal · \(op.actionLabel)"
        }
    }

    var sheetSubtitle: String {
        switch self {
        case .createClaim(let bid, let title, _, _): "\(bid.label) · \(title)"
        case .joinOpenBounty(let bid, let title, _): "\(bid.label) · \(title)"
        case .withdraw(let net, let amount): "\(net.name) · \(amount) available"
        case .createBounty(let draft): draft == nil ? "Private local draft or on-chain publish" : "Editing private local draft"
        case .governanceAction(let bid, let title, _, _, _): "\(bid.label) · \(title)"
        case .reviewProposal(let op): "Proposed by \(op.proposedBy ?? "Connected Agent") · \(op.network.capitalized)"
        }
    }

    var targetNetwork: PoidhID.Network? {
        switch self {
        case .createClaim(let bid, _, _, _), .joinOpenBounty(let bid, _, _), .governanceAction(let bid, _, _, _, _):
            bid.network
        case .withdraw(let net, _):
            net
        case .createBounty:
            nil
        case .reviewProposal(let op):
            PoidhID.Network.allCases.first { $0.rpcKey == op.network.lowercased() }
        }
    }
}

struct PoidhTransactionReviewSheet: View {
    @Bindable var store: PoidhStore
    let mode: PoidhActionSheetMode
    let projectID: UUID?
    let policy: PoidhPolicyContext
    let connection: WorkReadConnection
    let readLiveContext: @MainActor () -> PoidhLiveAuthContext
    var onOpenPinningSetup: (() -> Void)? = nil
    var onOpenPrivateFunds: (() -> Void)? = nil
    @Environment(\.dismiss) private var dismiss

    @State private var claimTitle = ""
    @State private var claimDescription = ""
    @State private var proofURL = ""
    @State private var droppedFilePath: String?
    @State private var droppedPreviewImage: NSImage?
    @State private var dropTargeted = false
    @State private var contributionEth = ""
    @State private var bountyNetwork: PoidhID.Network = .base
    @State private var isOpenBounty = true
    @State private var bountyTitle = ""
    @State private var bountyDescription = ""
    @State private var bountyRewardEth = ""
    @State private var editingDraftID: String?
    @State private var draftSavedMessage: String?
    @State private var submittedOp: PoidhOpRecordDTO?

    private var busy: Bool {
        store.preparingTx || store.executingTx || store.loadingWallet || store.pinningProof || store.checkingProof || store.savingDraft
    }

    private var hasWallet: Bool {
        store.walletStatus?.configured == true
    }

    private var activeTargetNetwork: PoidhID.Network {
        mode.targetNetwork ?? bountyNetwork
    }

    private var livePolicyEpoch: UInt64? {
        AgentHomeStore.shared.livePolicy?.policyEpoch ?? store.walletStatus?.livePolicyEpoch
    }

    private var parsedJoinWei: String? {
        Ether.wei(eth: contributionEth.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private var parsedBountyWei: String? {
        Ether.wei(eth: bountyRewardEth.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private var activeEthUsdRate: Double? {
        store.ethUsdRates[activeTargetNetwork]?.priceUsd ?? store.primaryEthUsdRate
    }

    private var requiredEthWeiForAction: String? {
        switch mode {
        case .createBounty: parsedBountyWei
        case .joinOpenBounty: parsedJoinWei
        default: nil
        }
    }

    private var canSaveDraft: Bool {
        guard case .createBounty = mode, !busy else { return false }
        let title = bountyTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        let desc = bountyDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return !title.isEmpty && title.count <= PoidhSchemaLimits.maxTitleChars
            && !desc.isEmpty && desc.count <= PoidhSchemaLimits.maxDescriptionChars
            && parsedBountyWei != nil
    }

    private var canPrepare: Bool {
        guard hasWallet, connection.canRead, !busy else { return false }
        switch mode {
        case .createClaim:
            let title = claimTitle.trimmingCharacters(in: .whitespacesAndNewlines)
            let desc = claimDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            let url = proofURL.trimmingCharacters(in: .whitespacesAndNewlines)
            return !title.isEmpty && title.count <= PoidhSchemaLimits.maxTitleChars
                && !desc.isEmpty && desc.count <= PoidhSchemaLimits.maxDescriptionChars
                && !url.isEmpty && url.count <= PoidhSchemaLimits.maxProofUrlChars
        case .joinOpenBounty:
            return parsedJoinWei != nil
        case .withdraw, .governanceAction, .reviewProposal:
            return true
        case .createBounty:
            return canSaveDraft
        }
    }

    private func reviewExpirySchedule(for op: PoidhOpRecordDTO?) -> [Date] {
        let now = Date.now
        guard let exp = op?.expiresAtDate, exp > now else { return [now] }
        return [now, exp]
    }

    var body: some View {
        TimelineView(.explicit(reviewExpirySchedule(for: store.preparedOp))) { tick in
            ActionSheetChrome(
                title: store.preparedOp != nil ? "Review & Sign Transaction" : mode.sheetTitle,
                subtitle: mode.sheetSubtitle,
                symbol: store.preparedOp != nil ? "checkmark.shield" : "signature",
                width: 580,
                minWidth: 320,
                height: 560,
                onDismissRequest: { if !busy { closeSheet() } }
            ) {
                Form {
                    let uniqueErrors: [String] = {
                        var seen = Set<String>()
                        return [store.txError, store.walletError, store.pinningError]
                            .compactMap { $0 }
                            .filter { seen.insert($0).inserted }
                    }()
                    ForEach(Array(uniqueErrors.enumerated()), id: \.offset) { _, err in
                        Section { InlineNoticeBanner(err, tone: .attention) }
                    }
                    if let done = submittedOp {
                        submittedContent(done)
                    } else if let prepared = store.preparedOp {
                        reviewContent(prepared, now: tick.date)
                    } else {
                        composeContent
                    }
                }
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
                .textSelection(.enabled)
            } footer: {
                footerContent(now: tick.date)
            }
        }
        .modalEditingGuard(busy || store.preparedOp != nil)
        .task(id: "\(activeTargetNetwork.rpcKey)|\(store.walletStatus?.walletAddress ?? "")|\(connection.canRead)") {
            guard connection.canRead, hasWallet else { return }
            let live = readLiveContext().policy
            if store.walletBalances[activeTargetNetwork] == nil {
                await store.refreshWalletBalance(network: activeTargetNetwork, policy: live)
            }
            if store.ethUsdRates[activeTargetNetwork] == nil {
                await store.refreshEthUsdPrice(network: activeTargetNetwork, policy: live)
            }
        }
        .onAppear {
            submittedOp = nil
            draftSavedMessage = nil
            store.pinningError = nil
            switch mode {
            case .reviewProposal(let op):
                store.stageExistingPreparedOp(op)
            case .createClaim(let bountyID, _, let initialURL, let initialFile):
                store.clearPreparedTransaction()
                if let initialURL, !initialURL.isEmpty { proofURL = initialURL }
                if let initialFile, !initialFile.isEmpty {
                    droppedFilePath = initialFile
                    loadSafePreviewThumbnail(path: initialFile)
                    if store.proofReview?.sourcePath != initialFile {
                        Task {
                            await store.preflightProofFile(
                                forID: bountyID,
                                projectID: projectID,
                                sourcePath: initialFile,
                                policy: readLiveContext().policy
                            )
                        }
                    }
                }
            case .createBounty(let draft):
                store.clearPreparedTransaction()
                if let draft {
                    editingDraftID = draft.draftId
                    bountyNetwork = PoidhID.Network.allCases.first { $0.rpcKey == draft.network.lowercased() } ?? .base
                    isOpenBounty = draft.isOpen
                    bountyTitle = draft.name
                    bountyDescription = draft.description
                    bountyRewardEth = Ether.exact(wei: draft.amountWei) ?? ""
                }
            default:
                store.clearPreparedTransaction()
            }
        }
        .onDisappear {
            store.clearPreparedTransaction()
        }
    }

    @ViewBuilder
    private var walletAndFundingSection: some View {
        if !hasWallet {
            Section("POIDH Work Wallet") {
                Text(
                    isCreateBountyMode
                        ? "You can save private local drafts now. Create an isolated POIDH EOA wallet "
                            + "when ready to simulate and publish on chain."
                        : "Create an isolated EOA wallet on this Mac before preparing POIDH v3 "
                            + "transactions. It backs up inside your encrypted .cloakvault recovery file."
                )
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Spacer()
                    PoidhCreateWalletButton(store: store, policy: policy).disabled(busy)
                }
            }
        } else if let addr = store.walletStatus?.walletAddress {
            let bal = store.walletBalances[activeTargetNetwork]
            let loadingBal = store.loadingBalanceNetworks.contains(activeTargetNetwork)
            let zeroGas = bal?.isZeroBalance == true
            let shortEth = {
                guard let bal, let needWei = requiredEthWeiForAction else { return false }
                return !bal.hasAtLeast(wei: needWei)
            }()
            Section("Signing Wallet · \(activeTargetNetwork.name)") {
                AdaptiveSplitRow(spacing: 8) {
                    Text(addr)
                        .font(.caption.monospaced())
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                        .environment(\.layoutDirection, .leftToRight)
                        .help(addr)
                } trailing: {
                    CopyButton("Copy POIDH wallet address", side: 20, text: addr)
                }
                AdaptiveSplitRow(spacing: 8) {
                    if let bal {
                        let usd = PoidhMoney.usdLabel(amountWei: bal.balanceWei, indexedPriceUsd: nil, ethUsdRate: activeEthUsdRate)
                        Text(verbatim: "Balance: \(usd.map { "\(bal.balanceEth) (\($0))" } ?? bal.balanceEth)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle((zeroGas || shortEth) ? .orange : .secondary)
                    } else if loadingBal {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.mini)
                            Text("Checking \(activeTargetNetwork.name) ETH balance…").font(.caption).foregroundStyle(.secondary)
                        }
                    } else {
                        Text(connection.canRead ? "Balance not loaded yet." : "Connect to check \(activeTargetNetwork.name) balance.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                } trailing: {
                    if connection.canRead {
                        Button(loadingBal ? "Checking…" : "Refresh") {
                            Task { await store.refreshWalletBalance(network: activeTargetNetwork, policy: readLiveContext().policy) }
                        }
                        .controlSize(.mini)
                        .disabled(loadingBal)
                        .fixedSize()
                    }
                }
                if zeroGas || shortEth {
                    InlineNoticeBanner(
                        zeroGas
                            ? "0 ETH on \(activeTargetNetwork.name) — copy your address or fund privately to cover gas before simulating."
                            : "Your \(activeTargetNetwork.name) balance (\(bal?.balanceEth ?? "0 ETH")) "
                                + "is below the ETH amount entered plus gas.",
                        tone: .attention
                    )
                    TMFlowLayout(spacing: 8) {
                        Button("Copy Address") { Clipboard.copy(addr) }.controlSize(.small).fixedSize()
                        if let onOpenPrivateFunds {
                            Button("Fund from Private Funds…") {
                                Clipboard.copy(addr)
                                closeSheet()
                                onOpenPrivateFunds()
                            }
                            .controlSize(.small)
                            .fixedSize()
                        }
                    }
                }
            }
        }
    }

    private var isCreateBountyMode: Bool {
        if case .createBounty = mode { return true }
        return false
    }

    @ViewBuilder
    private var composeContent: some View {
        walletAndFundingSection
        if hasWallet || isCreateBountyMode {
            switch mode {
            case .createClaim(let bountyID, _, _, _):
                claimProofUploadSection(bountyID: bountyID)
                Section("Claim Details") {
                    TextField("Claim title", text: $claimTitle, prompt: Text("Summarize your work"))
                        .textFieldStyle(.roundedBorder)
                    limitWarning(claimTitle, label: "Title", max: PoidhSchemaLimits.maxTitleChars)
                    TextField(
                        "Description", text: $claimDescription,
                        prompt: Text("Explain how your work meets the requirements"), axis: .vertical
                    )
                        .lineLimit(3...6)
                        .textFieldStyle(.roundedBorder)
                    limitWarning(claimDescription, label: "Description", max: PoidhSchemaLimits.maxDescriptionChars)
                    TextField("Claim metadata or image link (ipfs:// or https://)", text: $proofURL, prompt: Text("ipfs://<CID> or https://…"))
                        .textFieldStyle(.roundedBorder)
                        .environment(\.layoutDirection, .leftToRight)
                    limitWarning(proofURL, label: "Proof URL", max: PoidhSchemaLimits.maxProofUrlChars)
                }
                Section {
                    InlineNoticeBanner(
                        "Location and camera EXIF metadata are removed automatically before pinning. Your claim text and link are scanned locally against private terms, PII, and secrets.",
                        tone: .working
                    )
                }
            case .joinOpenBounty(_, _, let minWei):
                Section("ETH Contribution") {
                    TextField("Amount in ETH", text: $contributionEth, prompt: Text("e.g. 0.01"))
                        .textFieldStyle(.roundedBorder)
                        .monospacedDigit()
                        .environment(\.layoutDirection, .leftToRight)
                    ethAmountHints(raw: contributionEth, wei: parsedJoinWei, suffix: "at live Chainlink ETH/USD")
                    if let minWei, let minEth = Ether.exact(wei: minWei) {
                        Text("Minimum contribution: \(PoidhBounty.groupedETH(minEth)) ETH")
                            .font(.caption)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                }
                Section {
                    InlineNoticeBanner(
                        "Your ETH joins the open pool on POIDH v3. You can withdraw before voting starts, or vote with your stake weight.",
                        tone: .working
                    )
                }
            case .withdraw(let network, let amountEth):
                Section("Pull-Payment Withdrawal") {
                    LabeledContent("Network", value: network.name)
                    LabeledContent("Available", value: amountEth)
                        .monospacedDigit()
                }
                Section {
                    InlineNoticeBanner(
                        "Calls withdraw() on POIDH v3 so your earned ETH transfers to your POIDH Work Wallet.",
                        tone: .working
                    )
                }
            case .createBounty:
                Section("Bounty Details") {
                    Picker("Network", selection: $bountyNetwork) {
                        ForEach(PoidhID.Network.allCases) { Text($0.name).tag($0) }
                    }
                    if bountyNetwork == .base || bountyNetwork == .arbitrum {
                        Text("Low-fee L2 · typically under $0.01 gas.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        Text("Ethereum mainnet gas is higher — Base or Arbitrum is recommended for smaller bounties.")
                            .font(.caption)
                            .foregroundStyle(.orange)
                    }
                    Toggle("Open pool (others can add ETH and vote)", isOn: $isOpenBounty)
                    TextField("Bounty title", text: $bountyTitle, prompt: Text("Fix duplicate bookings"))
                        .textFieldStyle(.roundedBorder)
                    limitWarning(bountyTitle, label: "Title", max: PoidhSchemaLimits.maxTitleChars)
                    TextField(
                        "Requirements", text: $bountyDescription,
                        prompt: Text("Describe what to submit and how you’ll choose a winner"), axis: .vertical
                    )
                        .lineLimit(3...6)
                        .textFieldStyle(.roundedBorder)
                    limitWarning(bountyDescription, label: "Requirements", max: PoidhSchemaLimits.maxDescriptionChars)
                    TextField("Initial reward in ETH", text: $bountyRewardEth, prompt: Text("e.g. 0.05"))
                        .textFieldStyle(.roundedBorder)
                        .monospacedDigit()
                        .environment(\.layoutDirection, .leftToRight)
                    ethAmountHints(raw: bountyRewardEth, wei: parsedBountyWei, suffix: "escrowed on \(bountyNetwork.name)")
                }
                if let draftSavedMessage {
                    Section { InlineNoticeBanner(draftSavedMessage, tone: .ready) }
                }
                Section {
                    InlineNoticeBanner(
                        connection.canRead
                            ? "Save privately on this Mac (0600, zero network traffic) or simulate and publish on chain with Touch ID."
                            : "Offline / disconnected — save private local drafts now (0600, zero network "
                                + "traffic) and publish once connected.",
                        tone: .working
                    )
                }
            case .governanceAction(_, _, _, let summary, _):
                Section("Action Overview") {
                    Text(verbatim: summary)
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Section {
                    InlineNoticeBanner(
                        "Simulated on chain against live POIDH v3 state before requesting Touch ID.",
                        tone: .working
                    )
                }
            case .reviewProposal:
                EmptyView()
            }
        }
    }

    @ViewBuilder
    private func claimProofUploadSection(bountyID: PoidhID) -> some View {
        Section("Submission File (Scrub & Pin to IPFS)") {
            VStack(alignment: .leading, spacing: 10) {
                AdaptiveSplitRow(spacing: 10) {
                    HStack(spacing: 10) {
                        if let img = droppedPreviewImage {
                            Image(nsImage: img)
                                .resizable()
                                .scaledToFill()
                                .frame(width: 64, height: 48)
                                .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                                .fixedSize()
                        } else {
                            ZStack {
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(Color.primary.opacity(0.05))
                                Image(systemName: "doc.badge.plus")
                                    .font(.title3)
                                    .foregroundStyle(.secondary)
                            }
                            .frame(width: 64, height: 48)
                            .fixedSize()
                        }
                        let dropTitle = droppedFilePath.map {
                            URL(fileURLWithPath: $0).lastPathComponent
                        } ?? "Drop a file here or choose one"
                        VStack(alignment: .leading, spacing: 3) {
                            Text(dropTitle)
                                .font(.callout.weight(.medium))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Text(store.pinningStatus?.configured == true
                                 ? "EXIF stripped locally · pins image + NFT metadata via \(store.pinningStatus?.endpointDisplay ?? "IPFS")"
                                 : "EXIF stripped locally · configure Pinata or local IPFS in Wallet for 1-click pinning")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                } trailing: {
                    Button("Choose…") { pickLocalProofFile(bountyID: bountyID) }
                        .controlSize(.small)
                        .disabled(busy)
                        .fixedSize()
                }
                .padding(10)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(
                            dropTargeted ? Color.accentColor : Color.primary.opacity(0.12),
                            style: StrokeStyle(lineWidth: dropTargeted ? 1.5 : 1, dash: [5, 3])
                        )
                )
                .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { providers in
                    handleProofDrop(providers: providers, bountyID: bountyID)
                }

                if let filePath = droppedFilePath {
                    let reviewMatchesFile = store.proofReview?.sourcePath == filePath
                    let reviewedSha: String? = (reviewMatchesFile && store.proofReview?.report.ready == true)
                        ? store.proofReview?.report.originalSha256
                        : nil
                    if reviewMatchesFile, let rep = store.proofReview?.report {
                        TMFlowLayout(spacing: 6) {
                            CalmStatusLabel(rep.ready ? "Clean · EXIF stripped" : "Blocked", rep.ready ? .ready : .blocked)
                            if !rep.metadataReport.removedFields.isEmpty {
                                let n = rep.metadataReport.removedFields.count
                                Text(n == 1 ? "1 metadata field removed" : "\(n.formatted()) metadata fields removed")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        ForEach(Array(rep.blockers.enumerated()), id: \.offset) { _, blocker in
                            Text(verbatim: blocker).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                        }
                    } else if store.checkingProof {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.mini)
                            Text("Inspecting file for EXIF/GPS & private data…")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } else {
                        if let err = store.proofError {
                            Text(verbatim: err)
                                .font(.caption)
                                .foregroundStyle(.red)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Button("Inspect Proof File Before Pinning") {
                            Task {
                                await store.preflightProofFile(
                                    forID: bountyID,
                                    projectID: projectID,
                                    sourcePath: filePath,
                                    policy: readLiveContext().policy
                                )
                            }
                        }
                        .controlSize(.small)
                        .disabled(busy)
                    }

                    let matchingPin = store.matchingPinnedArtifact(
                        bountyID: bountyID,
                        sourcePath: filePath,
                        claimName: claimTitle,
                        claimDescription: claimDescription
                    )
                    let stalePinExists = matchingPin == nil
                        && store.pinnedRecord?.bountyID == bountyID
                        && store.pinnedRecord?.sourcePath == filePath
                    let pinningAllowed = store.pinningStatus?.isAllowed(under: policy) == true

                    AdaptiveSplitRow(spacing: 8) {
                        if let pinned = matchingPin {
                            Label("Pinned ERC-721 metadata: \(pinned.metadataUri)", systemImage: "checkmark.circle.fill")
                                .font(.caption)
                                .foregroundStyle(.green)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .help(pinned.metadataUri)
                        } else if store.pinningStatus?.configured != true {
                            Button("Set up Pinata / Local IPFS…") {
                                closeSheet()
                                onOpenPinningSetup?()
                            }
                            .buttonStyle(.link)
                            .font(.caption)
                        } else if !pinningAllowed {
                            Text(
                                "Pinning is paused under your current posture — switch to All modes "
                                    + "(Offline off) or paste an ipfs:///https:// link."
                            )
                                .font(.caption)
                                .foregroundStyle(.orange)
                                .fixedSize(horizontal: false, vertical: true)
                        } else if reviewedSha == nil {
                            Text("Pass local privacy & metadata inspection before pinning.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        } else if stalePinExists {
                            Text("Title or description changed — re-pin to update ERC-721 metadata.")
                                .font(.caption)
                                .foregroundStyle(.orange)
                        } else {
                            Text("Enter title & description below, then pin.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } trailing: {
                        if store.pinningStatus?.configured == true {
                            let trimmedTitle = claimTitle.trimmingCharacters(in: .whitespacesAndNewlines)
                            let trimmedDesc = claimDescription.trimmingCharacters(in: .whitespacesAndNewlines)
                            let textOK = !trimmedTitle.isEmpty && trimmedTitle.count <= PoidhSchemaLimits.maxTitleChars
                                && !trimmedDesc.isEmpty && trimmedDesc.count <= PoidhSchemaLimits.maxDescriptionChars
                            Button(store.pinningProof ? "Pinning…" : (stalePinExists ? "Re-pin Metadata" : "Pin to IPFS & Fill Link")) {
                                guard let sha = reviewedSha else { return }
                                Task {
                                    let live = readLiveContext()
                                    if let art = await store.pinReviewedProof(
                                        bountyID: bountyID,
                                        sourcePath: filePath,
                                        reviewedSha256: sha,
                                        claimName: claimTitle,
                                        claimDescription: claimDescription,
                                        policy: live.policy
                                    ) {
                                        proofURL = art.metadataUri
                                    }
                                }
                            }
                            .buttonStyle(.cloakProminent)
                            .controlSize(.small)
                            .disabled(busy || !pinningAllowed || reviewedSha == nil || !textOK)
                            .fixedSize()
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func reviewContent(_ op: PoidhOpRecordDTO, now: Date) -> some View {
        let rate = store.ethUsdRates.values.first(where: { $0.network.lowercased() == op.network.lowercased() })?.priceUsd ?? store.primaryEthUsdRate
        let valueUSD = PoidhMoney.usdLabel(amountWei: op.valueWei, indexedPriceUsd: nil, ethUsdRate: rate)
        let feeUSD = PoidhMoney.usdLabel(amountWei: op.estimatedMaxFeeWei, indexedPriceUsd: nil, ethUsdRate: rate)
        let gasWarn = PoidhMoney.gasSanityWarning(valueWei: op.valueWei, estimatedFeeWei: op.estimatedMaxFeeWei, ethUsdRate: rate)
        let expiredNow = op.expiresAtDate.map { now >= $0 } ?? false

        let liveEpoch = livePolicyEpoch
        let epochDrifted = op.isPolicyEpochDrifted(livePolicyEpoch: liveEpoch)

        if let proposer = op.proposedBy, !proposer.isEmpty {
            Section("Agent Proposal") {
                VStack(alignment: .leading, spacing: 4) {
                    TMFlowLayout(spacing: 6) {
                        CalmStatusLabel("Proposed by \(proposer)", .attention, symbol: "sparkles")
                        CalmStatusLabel("Unsigned", .off, sep: true)
                        if let recorded = op.policyEpoch, recorded > 0 {
                            CalmStatusLabel("Epoch #\(recorded)", .off, sep: true)
                        }
                        if let live = liveEpoch, live > 0 {
                            CalmStatusLabel("Live #\(live)", epochDrifted ? .blocked : .ready, sep: true)
                        }
                    }
                    if let rationale = op.proposalRationale, !rationale.isEmpty {
                        Text(verbatim: rationale)
                            .font(.callout)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }

        if epochDrifted {
            Section {
                InlineNoticeBanner(
                    "Security posture changed since this proposal was prepared (epoch #\(op.policyEpoch ?? 0) vs live epoch #\(liveEpoch ?? 0)). Dismiss it and ask the agent to prepare a fresh proposal.",
                    tone: .blocked
                )
            }
        }

        Section {
            VStack(alignment: .leading, spacing: 8) {
                TMFlowLayout(spacing: 6) {
                    CalmStatusLabel("Simulated · Passed", .ready, symbol: "checkmark.shield")
                    CalmStatusLabel(op.verifiedViaTor ? "Tor" : "Direct HTTPS", .working, sep: true)
                    CalmStatusLabel(op.network.capitalized, .working, sep: true)
                }
                ForEach(Array(op.summaryLines.enumerated()), id: \.offset) { _, line in
                    Text(verbatim: line)
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
            }
        } header: {
            Text("Summary")
        }

        if expiredNow {
            Section {
                InlineNoticeBanner(
                    "This prepared quote expired. Dismiss or go back to prepare a fresh quote before signing.",
                    tone: .attention
                )
            }
        }

        if let gasWarn {
            Section {
                InlineNoticeBanner(gasWarn, tone: .attention)
            }
        }

        Section("Transaction Details") {
            LabeledContent("Action", value: op.actionLabel)
            LabeledContent("Network", value: "\(op.network.capitalized) (chain \(op.chainId))").monospacedDigit()
            LabeledContent("ETH Value", value: valueUSD.map { "\(op.valueEth) (\($0))" } ?? op.valueEth).monospacedDigit()
            LabeledContent("Estimated Max Fee", value: feeUSD.map { "\(op.estimatedMaxFeeEth) (\($0))" } ?? op.estimatedMaxFeeEth).monospacedDigit()
            LabeledContent("Gas Limit / Nonce", value: "\(op.gasLimit.formatted()) · #\(op.nonce.formatted())").monospacedDigit()
            copyableRow("POIDH v3 Contract", value: op.contractAddress, secondary: false)
            copyableRow("Reviewed Intent Hash", value: op.reviewedIntentHash, secondary: true)
        }

        Section {
            InlineNoticeBanner(
                "Touch ID or your Mac password is required to sign. On-chain transactions are final once broadcast.",
                tone: .attention
            )
        }
    }

    @ViewBuilder
    private func submittedContent(_ op: PoidhOpRecordDTO) -> some View {
        let liveOp = store.ops.first(where: { $0.opId == op.opId }) ?? op
        Section("Transaction Broadcast") {
            TMFlowLayout(spacing: 6) {
                CalmStatusLabel(liveOp.status.label, liveOp.status.tone)
                Text(liveOp.network.capitalized)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if let txHash = liveOp.txHash {
                copyableRow("Transaction Hash", value: txHash, secondary: false)
            }
            if let block = liveOp.blockNumber {
                LabeledContent("Confirmed Block", value: block.formatted())
                    .monospacedDigit()
            }
            if let err = liveOp.lastError {
                Text(verbatim: err)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
            if liveOp.status.needsReconciliation {
                HStack {
                    Text("Cloak automatically tracks confirmation in the background.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button(store.reconcilingOpIDs.contains(liveOp.opId) ? "Checking…" : "Check Now") {
                        Task { await store.reconcileOp(liveOp.opId, policy: readLiveContext().policy) }
                    }
                    .disabled(store.reconcilingOpIDs.contains(liveOp.opId))
                    .fixedSize()
                }
            }
        }
    }

    @ViewBuilder
    private func footerContent(now: Date) -> some View {
        if busy {
            ProgressView().controlSize(.small)
        }
        Spacer(minLength: 8)
        if submittedOp != nil {
            Button("Done") { closeSheet() }
                .buttonStyle(.cloakProminent)
                .keyboardShortcut(.defaultAction)
                .fixedSize()
        } else if let prepared = store.preparedOp {
            let expiredNow = prepared.expiresAtDate.map { now >= $0 } ?? false
            if case .reviewProposal = mode {
                Button("Dismiss Proposal", role: .destructive) {
                    Task {
                        await store.dismissPreparedOp(prepared.opId, policy: readLiveContext().policy)
                        closeSheet()
                    }
                }
                .disabled(busy)
                .fixedSize()
            } else {
                Button("Back") { store.clearPreparedTransaction() }
                    .disabled(busy)
                    .fixedSize()
            }
            Button("Cancel") { closeSheet() }
                .keyboardShortcut(.cancelAction)
                .disabled(busy)
                .fixedSize()
            Button(store.executingTx ? "Signing…" : "Approve & Sign") {
                Task {
                    let live = readLiveContext()
                    if let result = await store.executePreparedTransaction(
                        prepared,
                        policy: live.policy,
                        policyProvider: readLiveContext
                    ) {
                        submittedOp = result
                    }
                }
            }
            .buttonStyle(.cloakProminent)
            .keyboardShortcut(.defaultAction)
            .disabled(busy || expiredNow || prepared.isPolicyEpochDrifted(livePolicyEpoch: livePolicyEpoch))
            .fixedSize()
        } else {
            if case .createBounty = mode {
                Button("Save Private Draft") {
                    guard let wei = parsedBountyWei else { return }
                    Task {
                        if let saved = await store.saveDraft(
                            draftID: editingDraftID,
                            network: bountyNetwork,
                            isOpen: isOpenBounty,
                            name: bountyTitle,
                            description: bountyDescription,
                            amountWei: wei,
                            policy: policy
                        ) {
                            editingDraftID = saved.draftId
                            draftSavedMessage = "Saved private local draft on this Mac."
                        }
                    }
                }
                .disabled(!canSaveDraft)
                .fixedSize()
            }
            Button("Cancel") { closeSheet() }
                .keyboardShortcut(.cancelAction)
                .disabled(busy)
                .fixedSize()
            Button(store.preparingTx ? "Simulating…" : "Prepare & Simulate") {
                prepareCurrentAction()
            }
            .buttonStyle(.cloakProminent)
            .keyboardShortcut(.defaultAction)
            .disabled(!canPrepare)
            .fixedSize()
        }
    }

    private func pickLocalProofFile(bountyID: PoidhID) {
        if let url = PoidhFilePicker.pickSingleFile() {
            attachDroppedProofURL(url, bountyID: bountyID)
        }
    }

    private func handleProofDrop(providers: [NSItemProvider], bountyID: PoidhID) -> Bool {
        PoidhFilePicker.handleSingleFileDrop(providers: providers) { url in
            attachDroppedProofURL(url, bountyID: bountyID)
        }
    }

    private func attachDroppedProofURL(_ url: URL, bountyID: PoidhID) {
        droppedFilePath = url.path
        droppedPreviewImage = nil
        loadSafePreviewThumbnail(path: url.path)
        Task {
            await store.preflightProofFile(forID: bountyID, projectID: projectID, sourcePath: url.path, policy: readLiveContext().policy)
        }
    }

    private func loadSafePreviewThumbnail(path: String) {
        let expectedPath = path
        Task { @MainActor in
            let data: Data? = await Task.detached(priority: .utility) {
                let fm = FileManager.default
                guard let attrs = try? fm.attributesOfItem(atPath: expectedPath),
                      let ftype = attrs[.type] as? FileAttributeType,
                      ftype == .typeRegular,
                      let size = attrs[.size] as? NSNumber,
                      size.intValue > 0, size.intValue <= 25 * 1024 * 1024 else {
                    return nil
                }
                return try? Data(contentsOf: URL(fileURLWithPath: expectedPath), options: .mappedIfSafe)
            }.value
            if droppedFilePath == expectedPath, let data {
                droppedPreviewImage = NSImage(data: data)
            }
        }
    }

    private func prepareCurrentAction() {
        let action: PoidhTxActionRequest
        switch mode {
        case .createClaim(let id, _, _, _):
            action = .createClaim(
                bountyUrl: id.url.absoluteString,
                name: claimTitle,
                description: claimDescription,
                proofUrl: proofURL
            )
        case .joinOpenBounty(let id, _, _):
            guard let wei = parsedJoinWei else { return }
            action = .joinOpenBounty(bountyUrl: id.url.absoluteString, amountWei: wei)
        case .withdraw(let network, _):
            action = .withdraw(network: network)
        case .createBounty:
            guard let wei = parsedBountyWei else { return }
            action = isOpenBounty
                ? .createOpenBounty(network: bountyNetwork, name: bountyTitle, description: bountyDescription, amountWei: wei)
                : .createSoloBounty(network: bountyNetwork, name: bountyTitle, description: bountyDescription, amountWei: wei)
        case .governanceAction(_, _, _, _, let govAction):
            action = govAction
        case .reviewProposal:
            return
        }
        Task {
            let live = readLiveContext()
            _ = await store.prepareTransaction(action, policy: live.policy, policyProvider: readLiveContext)
        }
    }

    private func copyableRow(_ title: String, value: String, secondary: Bool) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(title).font(.caption).foregroundStyle(.secondary)
                Spacer()
                CopyButton("Copy \(title.lowercased())", side: 18, text: value)
            }
            Text(value)
                .font((secondary ? Font.caption2 : Font.caption).monospaced())
                .foregroundStyle(secondary ? .secondary : .primary)
                .lineLimit(3)
                .truncationMode(.middle)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
                .environment(\.layoutDirection, .leftToRight)
        }
    }

    @ViewBuilder
    private func limitWarning(_ text: String, label: String, max: Int) -> some View {
        let count = text.trimmingCharacters(in: .whitespacesAndNewlines).count
        if count > max {
            Text("\(label) exceeds \(max.formatted())-character limit (\(count.formatted())/\(max.formatted())).")
                .font(.caption).foregroundStyle(.red).monospacedDigit()
        }
    }

    @ViewBuilder
    private func ethAmountHints(raw: String, wei: String?, suffix: String) -> some View {
        if let wei, let usd = PoidhMoney.usdLabel(amountWei: wei, indexedPriceUsd: nil, ethUsdRate: activeEthUsdRate) {
            Text("≈ \(usd) \(suffix)").font(.caption).monospacedDigit().foregroundStyle(.secondary)
        }
        if !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && wei == nil {
            Text("Enter a positive ETH amount with up to 18 decimal places.").font(.caption).foregroundStyle(.orange)
        }
    }

    private func closeSheet() {
        store.clearPreparedTransaction()
        dismiss()
    }
}
