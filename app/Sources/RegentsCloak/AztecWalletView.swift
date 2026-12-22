import AppKit
import CloakChat
import CloakSupervisor
import CoreImage.CIFilterBuiltins
import SwiftUI

enum AztecTab: String, CaseIterable, Identifiable {
    case zkMoney = "zk.money"
    case assets = "Assets"
    case permissions = "Permissions"
    case activity = "Activity"
    var id: Self { self }
}

private enum AztecBridgeMode: String, CaseIterable, Identifiable {
    case deposit = "Bridge from Ethereum"
    case withdraw = "Withdraw to Ethereum"
    var id: Self { self }
}

private enum AztecWalletSheet: Identifiable {
    case send
    case receive
    case bridge
    case claimBridge(AztecBalancesSnapshot.PendingBridgeClaim)
    case exportBackup
    case restoreBackup
    case externalURL(URL)

    var id: String {
        switch self {
        case .send: "send"
        case .receive: "receive"
        case .bridge: "bridge"
        case .claimBridge(let claim): "claim:\(claim.claimId)"
        case .exportBackup: "exportBackup"
        case .restoreBackup: "restoreBackup"
        case .externalURL(let url): "external:\(url.absoluteString)"
        }
    }
}

private struct AztecQRCodeView: View {
    let payload: String
    private static let context = CIContext()

    private var qrImage: NSImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(payload.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 7, y: 7))
        guard let cg = Self.context.createCGImage(scaled, from: scaled.extent) else { return nil }
        return NSImage(cgImage: cg, size: NSSize(width: 156, height: 156))
    }

    var body: some View {
        if let image = qrImage {
            Image(nsImage: image)
                .interpolation(.none)
                .resizable()
                .scaledToFit()
                .frame(width: 152, height: 152)
                .padding(10)
                .background(Color.white, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .accessibilityLabel("Aztec QR code")
        }
    }
}

struct AztecWalletView: View {
    private static let releasesURL = URL(string: "https://github.com/regents-ai/cloak/releases")!
    private static let docsURL = URL(string: "https://docs.aztec.network")!
    private static let zkMoneyURL = URL(string: "https://wallet.zk.money")!
    private static let minBackupPassphraseLength = 12
    private static let customTokenTag = "__custom__"

    var previewWallet: AztecWallet? = nil
    var isVisible = true
    var onOpenEvmWallet: (() -> Void)? = nil
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @State private var breakUI = BreakUIStore.shared
    #endif
    @State private var selectedTab: AztecTab = .zkMoney
    @State private var selectedAccountType: AztecAccountType = .schnorr
    @State private var showActionReadiness = false
    @State private var showTechnicalDetails = false
    @State private var showOxideDetails = false
    @State private var showAdvancedFees = false
    @State private var activityQuery = ""
    @State private var permissionsQuery = ""
    #if DEBUG || CLOAK_DEV_PRIVATE_FUNDS
    @State private var handoffsQuery = ""
    @State private var revCurrency: AztecFiatCurrency = .eur
    @State private var revAmountInput = "40.00"
    @State private var revTargetAsset: AztecTargetAsset = .oxdai
    @State private var revScheme: AztecZkTlsScheme = .peerTeeNitroV3
    @State private var revTagInput = ""
    @State private var revMemoInput = ""
    #endif
    @State private var activeSheet: AztecWalletSheet?

    init(
        previewWallet: AztecWallet? = nil,
        isVisible: Bool = true,
        onOpenEvmWallet: (() -> Void)? = nil,
        initialTab: AztecTab = .zkMoney
    ) {
        self.previewWallet = previewWallet
        self.isVisible = isVisible
        self.onOpenEvmWallet = onOpenEvmWallet
        _selectedTab = State(initialValue: initialTab)
        let firstAddr = (previewWallet ?? AztecWallet.shared).availableTokens.first?.l2TokenAddress ?? ""
        _receiveTokenTag = State(initialValue: firstAddr)
        _sendTokenTag = State(initialValue: firstAddr)
        _bridgeTokenTag = State(initialValue: firstAddr)
    }

    private var wallet: AztecWallet {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let previewWallet { return previewWallet }
        if let breakWallet = breakUI.aztecWallet { return breakWallet }
        #endif
        return AztecWallet.shared
    }

    @State private var zkHandleInput = ""
    @State private var zkLinkInput = ""
    @State private var zkReqHandleInput = ""
    @State private var zkReqAmountInput = ""
    @State private var zkReqNoteInput = ""
    @State private var zkFundAsset: ZkMoneyFundingAsset = .dai
    @State private var zkFundAmountInput = "100"

    @State private var receiveTokenTag = ""
    @State private var receiveCustomToken = ""
    @State private var receiveAmountDecimal = ""
    @State private var receiveMemo = ""

    @State private var sendRawInput = ""
    @State private var sendTokenTag = ""
    @State private var sendCustomToken = ""
    @State private var sendAmountDecimal = ""
    @State private var sendFeeRail = "private_fpc"
    @State private var sendMaxFeeAtomic = "100000"
    @State private var allowPublicHandshake = false
    @State private var allowPublicFeeJuice = false

    @State private var bridgeMode: AztecBridgeMode = .deposit
    @State private var bridgeTokenTag = ""
    @State private var bridgeAmountDecimal = ""
    @State private var withdrawRecipientL1 = ""
    @State private var withdrawPermissionlessRelayer = true
    @State private var withdrawPinnedCallerL1 = ""

    @State private var backupPassphrase = ""
    @State private var backupConfirmPassphrase = ""
    @State private var restoreEnvelopeInput = ""
    @State private var restorePassphrase = ""

    private static func isHex(_ raw: String, digits: Int) -> Bool {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return s.hasPrefix("0x") && s.count == digits + 2 && s.dropFirst(2).allSatisfy { $0.isASCII && $0.isHexDigit }
    }

    private static func isValidNonNegativeAtomic(_ raw: String) -> Bool {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return !s.isEmpty && s.count <= 38 && s.allSatisfy { $0.isASCII && $0.isNumber }
    }

    private var defaultToken: AztecCuratedToken? { wallet.availableTokens.first }

    private func resolvedToken(for tag: String) -> AztecCuratedToken? {
        if tag == Self.customTokenTag { return nil }
        return wallet.availableTokens.first { $0.l2TokenAddress == tag } ?? defaultToken
    }

    private func resolvedTarget(tag: String, custom: String) -> (address: String, decimals: Int)? {
        if tag == Self.customTokenTag {
            let trimmed = custom.trimmingCharacters(in: .whitespacesAndNewlines)
            return Self.isHex(trimmed, digits: 64) ? (trimmed, 0) : nil
        }
        guard let tok = resolvedToken(for: tag) else { return nil }
        return (tok.l2TokenAddress, tok.decimals)
    }

    private var resolvedReceiveTarget: (address: String, decimals: Int)? {
        resolvedTarget(tag: receiveTokenTag, custom: receiveCustomToken)
    }

    private var receiveAtomicAmount: String? {
        resolvedReceiveTarget.flatMap { AztecAmountFormatter.parseDecimalToAtomic(receiveAmountDecimal, decimals: $0.decimals) }
    }

    private var isValidReceiveInput: Bool {
        receiveAtomicAmount != nil && receiveMemo.utf8.count <= 256
    }

    private var resolvedSendBareTarget: (address: String, decimals: Int)? {
        resolvedTarget(tag: sendTokenTag, custom: sendCustomToken)
    }

    private var sendBareAtomicAmount: String? {
        resolvedSendBareTarget.flatMap { AztecAmountFormatter.parseDecimalToAtomic(sendAmountDecimal, decimals: $0.decimals) }
    }

    private var canPrepareSend: Bool {
        guard let inspected = wallet.inspectedRequest,
              inspected.valid,
              inspected.kind != "zkmoney_bearer_claim_link",
              !(inspected.expired ?? false),
              !(inspected.networkMismatch ?? false),
              Self.isValidNonNegativeAtomic(sendMaxFeeAtomic) else {
            return false
        }
        if inspected.requiresPublicHandshake && !allowPublicHandshake { return false }
        if sendFeeRail == "native_fee_juice" && !allowPublicFeeJuice { return false }
        if inspected.kind == "aztec_bare_address" {
            return sendBareAtomicAmount != nil
        }
        return true
    }

    private var activeBridgeToken: AztecCuratedToken? { resolvedToken(for: bridgeTokenTag) }

    private var bridgeAtomicAmount: String? {
        guard let tok = activeBridgeToken else { return nil }
        return AztecAmountFormatter.parseDecimalToAtomic(bridgeAmountDecimal, decimals: tok.decimals)
    }

    private var canSubmitBridge: Bool {
        guard wallet.hasVerifiedBridgeTokens, bridgeAtomicAmount != nil else { return false }
        if bridgeMode == .deposit { return activeBridgeToken != nil }
        guard Self.isHex(withdrawRecipientL1, digits: 40) else { return false }
        if !withdrawPermissionlessRelayer { return Self.isHex(withdrawPinnedCallerL1, digits: 40) }
        return true
    }

    private var canExportBackup: Bool {
        backupPassphrase.count >= Self.minBackupPassphraseLength && backupPassphrase == backupConfirmPassphrase
    }

    private var canRestoreBackup: Bool {
        !restoreEnvelopeInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && restorePassphrase.count >= Self.minBackupPassphraseLength
    }

    var body: some View {
        let pack = Launch.supervisor.manifest.pack(.aztec)
        let packState = Launch.supervisor.runtimePacks.state(for: .aztec)
        let needsReconcile = wallet.needsReconcile
        let graph = wallet.actionGraph
        let busyNote = wallet.torBootstrapping ? "Starting isolated Tor circuit…" : nil

        Form {
            Section {
                headerRow(needsReconcile: needsReconcile, graph: graph)
                if wallet.account != nil {
                    let permTitle = wallet.activeAuthWitCount > 0
                        ? "Permissions (\(wallet.activeAuthWitCount.formatted()))"
                        : "Permissions"
                    AdaptiveSegmentedPicker(title: "Section", selection: $selectedTab, fixedSegmented: false) {
                        Text("zk.money").tag(AztecTab.zkMoney)
                        Text("Assets").tag(AztecTab.assets)
                        Text(permTitle).tag(AztecTab.permissions)
                        Text("Activity").tag(AztecTab.activity)
                    }
                }
            }

            if !wallet.online {
                Section {
                    InlineNoticeBanner(
                        wallet.offlineSessionEnforced
                            ? "Strict Offline Session blocks Aztec network requests."
                            : "Local only blocks Aztec network access.",
                        title: "Offline", tone: .off, symbol: "lock.fill"
                    )
                }
            }

            actionGraphSection(graph: graph)

            if !wallet.hasLocalHelperBinary || packState.isBusy {
                Section("Local Proving Runtime") {
                    if pack != nil || packState.isBusy {
                        RuntimePackInstallCard(
                            title: "Aztec private runtime",
                            pack: pack, state: packState, fallbackURL: Self.releasesURL,
                            summary: "Downloads the verified Aztec helper, Apple Silicon ZK prover, and BN254 CRS over Tor.",
                            offlineNotice: "Switch out of Local only to download over Tor.",
                            online: wallet.online, busyNote: busyNote, routeLabel: "over Tor",
                            errorDetail: wallet.lastError,
                            onStart: { Task { await wallet.installRuntimePack() } },
                            onCancel: { Launch.supervisor.runtimePacks.cancel(.aztec) }
                        )
                    } else {
                        InlineNoticeBanner(
                            "Local private account proving uses the optional Aztec proving runtime pack. zk.money handle lookup, paylink inspection, Oxide enclave checks, and EVM funding below work right now.",
                            title: "Optional Proving Pack Not Yet Staged", tone: .working, symbol: "shippingbox"
                        )
                        AdaptiveSplitRow {
                            CaptionNote("Install the signed Aztec proving runtime pack once released to unlock local Aztec accounts.")
                        } trailing: {
                            Button {
                                activeSheet = .externalURL(Self.releasesURL)
                            } label: {
                                Label("Releases", systemImage: "arrow.up.right")
                            }
                            .buttonStyle(.borderless)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize()
                        }
                    }
                }
            }

            if let err = wallet.lastError {
                Section { ShieldedWalletProblemText(message: err) }
            }

            if let acct = wallet.account {
                switch selectedTab {
                case .zkMoney:
                    zkMoneySections(unlocked: true)
                case .assets:
                    assetsTabSections(account: acct, needsReconcile: needsReconcile)
                case .permissions:
                    permissionsTabSections
                case .activity:
                    activityTabSections(needsReconcile: needsReconcile)
                }
            } else {
                zkMoneySections(unlocked: false)
                lockedOnboardingSection
            }
        }
        .formStyle(.grouped)
        .scrollContentBackground(.hidden)
        .contentMargins(.top, 8, for: .scrollContent)
        .textSelection(.enabled)
        .task {
            wallet.setVisible(isVisible)
            syncDefaultTokenTags()
        }
        .onChange(of: isVisible) { _, visible in
            wallet.setVisible(visible)
        }
        .onDisappear {
            wallet.setVisible(false)
        }
        .onReceive(NotificationCenter.default.publisher(for: AztecWallet.handoffUpdatedNotification)) { _ in
            wallet.reloadRevolutHandoffs()
        }
        .onChange(of: wallet.network) { _, _ in
            resetDrafts(includeReceive: true)
            syncDefaultTokenTags()
            activeSheet = nil
        }
        .onChange(of: wallet.account == nil) { _, isLocked in
            if isLocked {
                resetDrafts(includeReceive: true)
                selectedTab = .zkMoney
                if case .externalURL = activeSheet {} else if case .restoreBackup = activeSheet {} else {
                    activeSheet = nil
                }
            } else {
                syncDefaultTokenTags()
            }
        }
        .onChange(of: wallet.pendingReview != nil) { _, hasReview in
            if hasReview && activeSheet == nil { activeSheet = .send }
        }
        .sheet(item: $activeSheet, onDismiss: handleSheetDismiss) { sheet in
            switch sheet {
            case .externalURL(let url):
                ExternalBrowserConfirmSheet(
                    url: url,
                    onConfirm: { NSWorkspace.shared.open(url) },
                    onClose: { activeSheet = nil }
                )
            case .receive: receiveSheet
            case .send: sendOrReviewSheet
            case .bridge: bridgeSheet
            case .claimBridge(let claim): claimBridgeSheet(claim)
            case .exportBackup: exportBackupSheet
            case .restoreBackup: restoreBackupSheet
            }
        }
    }

    private func headerRow(needsReconcile: Bool, graph: AztecActionGraph) -> some View {
        let dotColor: Color = {
            if !wallet.online { return .secondary }
            if needsReconcile || wallet.p256LocalKeyMissing { return .orange }
            if wallet.account == nil { return .secondary }
            return graph.phase == .ready ? .green : .blue
        }()
        let statusLabel: String? = {
            if wallet.torBootstrapping { return "Connecting over Tor…" }
            if wallet.proving { return wallet.provingStageLabel ?? "Generating proof…" }
            if needsReconcile { return nil }
            return graph.phaseTitle
        }()

        return AdaptiveSplitRow {
            HStack(spacing: 8) {
                BrandLogoView(asset: .aztec, size: 18)
                Circle()
                    .fill(dotColor)
                    .frame(width: 8, height: 8)
                Text("Aztec Private")
                    .font(.headline)
                    .lineLimit(1)
                    .truncationMode(.tail)
                if let statusLabel {
                    Text(verbatim: "· \(statusLabel)")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                if needsReconcile {
                    ShieldedWalletPill(words: "Needs reconcile", color: .orange, flexible: true, sep: true)
                }
            }
        } trailing: {
            TMFlowLayout(spacing: 8) {
                Picker(
                    "Aztec Network",
                    selection: Binding(get: { wallet.network }, set: { wallet.selectNetwork($0) })
                ) {
                    Text("Testnet Alpha").tag(AztecNetwork.testnet)
                    Text("Local Sandbox").tag(AztecNetwork.sandbox)
                }
                .pickerStyle(.menu)
                .labelsHidden()
                .fixedSize()
                .disabled(wallet.busy || wallet.proving)
                if wallet.account != nil {
                    Button("Lock") { wallet.lock() }
                        .controlSize(.small)
                        .fixedSize()
                        .disabled(wallet.proving)
                }
            }
        }
    }

    @ViewBuilder
    private func actionGraphSection(graph: AztecActionGraph) -> some View {
        let toneColor: Color = switch graph.phaseTone {
        case "ready": .green
        case "working": .blue
        case "attention": .orange
        default: .secondary
        }
        let ctaDisabled = isRecommendedActionDisabled(graph.recommendedActionId)
        Section("Next Step & Action Readiness") {
            AdaptiveSplitRow {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Circle().fill(toneColor).frame(width: 7, height: 7)
                        Text(verbatim: graph.recommendedTitle)
                            .font(.callout.weight(.semibold))
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    CaptionNote(graph.recommendedSummary)
                }
                .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
            } trailing: {
                Button(graph.recommendedCTA) {
                    runRecommendedAction(graph.recommendedActionId)
                }
                .buttonStyle(.cloakProminent)
                .controlSize(.small)
                .fixedSize()
                .disabled(ctaDisabled)
            }
            DisclosureGroup(isExpanded: $showActionReadiness) {
                ForEach(graph.nodes) { node in
                    let badge = actionNodeBadge(node.state)
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: badge.symbol)
                            .font(.caption)
                            .foregroundStyle(badge.color)
                            .frame(width: 14, alignment: .center)
                            .padding(.top, 2)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: node.title)
                                .font(.caption.weight(.medium))
                                .fixedSize(horizontal: false, vertical: true)
                            CaptionNote(node.unblockHint, font: .caption2)
                        }
                        .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(.vertical, 2)
                }
            } label: {
                DisclosureLabel("Action readiness (\(graph.availableCount.formatted()) ready · \(graph.blockedCount.formatted()) blocked)")
            }
        }
    }

    private func actionNodeBadge(_ state: AztecActionState) -> (symbol: String, color: Color) {
        switch state {
        case .available: ("checkmark.circle.fill", .green)
        case .needsHumanApproval: ("hand.raised.circle.fill", .blue)
        case .blocked: ("nosign", .secondary)
        }
    }

    private func isRecommendedActionDisabled(_ id: AztecActionID) -> Bool {
        switch id {
        case .zkMoneyInspectLink:
            return false
        case .zkMoneyVerifyOxide:
            if wallet.zkMoneyOxideStatus?.pcr0MatchesOnChain == true && onOpenEvmWallet != nil { return false }
            return !wallet.online || wallet.zkMoneyOxideBusy
        case .zkMoneyFundFromEvm:
            return onOpenEvmWallet == nil
        case .installRuntimePack:
            return !wallet.online || wallet.busy || wallet.proving
        case .createAccount, .unlockAccount:
            return wallet.busy || wallet.proving || !wallet.hasLocalHelperBinary
        case .reconcileAccount:
            return !wallet.online || wallet.busy || wallet.proving
        case .claimBridgeNotes:
            return wallet.busy || wallet.proving || wallet.p256LocalKeyMissing
                || (wallet.balances?.pendingBridgeClaims?.isEmpty ?? true)
        case .receivePrivate:
            return wallet.busy || wallet.proving || wallet.needsReconcile
        case .bridgeDeposit:
            return wallet.busy || wallet.proving || wallet.needsReconcile || wallet.p256LocalKeyMissing
        case .sendPrivate:
            return !wallet.online || wallet.busy || wallet.proving || wallet.needsReconcile || wallet.p256LocalKeyMissing
        case .exportBackup:
            return wallet.busy || wallet.proving || wallet.account == nil
        default:
            return false
        }
    }

    private func groupedAmount(atomic: String, decimals: Int, symbol: String) -> String {
        AztecDisplayFormatter.formatGroupedDecimal(
            AztecAmountFormatter.format(atomic: atomic, decimals: decimals, symbol: symbol)
        )
    }

    private func groupedWalletAmount(atomic: String, tokenAddress: String, isL1: Bool = false) -> String {
        AztecDisplayFormatter.formatGroupedDecimal(
            wallet.formatAmount(atomic: atomic, tokenAddress: tokenAddress, isL1: isL1)
        )
    }

    private func openSheet(
        _ sheet: AztecWalletSheet,
        reset: Bool = true,
        syncTokens: Bool = true,
        prefillSend: String? = nil
    ) {
        if reset { resetDrafts() }
        if syncTokens { syncDefaultTokenTags() }
        if let prefillSend { sendRawInput = prefillSend }
        switch sheet {
        case .send: wallet.clearInspectedRequest()
        case .bridge: wallet.clearBridgeDrafts()
        case .exportBackup: wallet.clearExportedBackup()
        default: break
        }
        wallet.lastError = nil
        activeSheet = sheet
    }

    private func filterBar(
        label: String,
        prompt: String,
        query: Binding<String>,
        count: Int,
        singular: String,
        plural: String
    ) -> some View {
        AdaptiveSplitRow {
            TextField(label, text: query, prompt: Text(prompt))
                .labelsHidden()
                .textFieldStyle(.roundedBorder)
        } trailing: {
            Text(verbatim: AztecDisplayFormatter.pluralized(count, singular: singular, plural: plural))
                .font(.caption)
                .foregroundStyle(.secondary)
                .monospacedDigit()
                .fixedSize()
        }
    }

    private func runRecommendedAction(_ id: AztecActionID) {
        switch id {
        case .zkMoneyInspectLink:
            selectedTab = .zkMoney
        case .zkMoneyVerifyOxide:
            selectedTab = .zkMoney
            if wallet.zkMoneyOxideStatus?.pcr0MatchesOnChain == true, let onOpenEvmWallet {
                onOpenEvmWallet()
            } else {
                Task { await wallet.verifyOxideEnclaveAndPortal() }
            }
        case .zkMoneyFundFromEvm:
            onOpenEvmWallet?()
        case .installRuntimePack:
            Task { await wallet.installRuntimePack() }
        case .createAccount:
            Task { await wallet.openOrCreateAccount(create: true, accountType: selectedAccountType) }
        case .unlockAccount:
            Task { await wallet.openOrCreateAccount(create: false, accountType: selectedAccountType) }
        case .reconcileAccount:
            Task { await wallet.syncAndReconcile() }
        case .claimBridgeNotes:
            selectedTab = .assets
            if let firstClaim = wallet.balances?.pendingBridgeClaims?.first(where: { $0.status != "claimed" }) {
                wallet.lastError = nil
                activeSheet = .claimBridge(firstClaim)
            }
        case .receivePrivate:
            openSheet(.receive, reset: false)
        case .bridgeDeposit:
            openSheet(.bridge)
        case .sendPrivate:
            openSheet(.send)
        case .exportBackup:
            openSheet(.exportBackup, syncTokens: false)
        default:
            break
        }
    }

    @ViewBuilder
    private func blockerHintView(_ reasons: [String]) -> some View {
        if !reasons.isEmpty {
            VStack(alignment: .leading, spacing: 3) {
                ForEach(reasons.prefix(2), id: \.self) { reason in
                    Label(reason, systemImage: "info.circle")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder
    private func qrCopyBlock(payload: String, sensitive: Bool) -> some View {
        HStack {
            Spacer()
            AztecQRCodeView(payload: payload)
            Spacer()
        }
        HStack(spacing: 8) {
            Text(verbatim: payload)
                .font(.caption2.monospaced())
                .lineLimit(2)
                .truncationMode(.middle)
                .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                .privacySensitive(sensitive)
            ShieldedCopyButton(text: payload, sensitive: sensitive, label: "Copy")
                .fixedSize()
        }
    }

    @ViewBuilder
    private func zkMoneySections(unlocked: Bool) -> some View {
        if let err = wallet.zkMoneyError {
            Section { ShieldedWalletProblemText(message: err) }
        }

        Section("zk.money Handles (yourname.zk.money)") {
            CaptionNote(
                "Look up or check availability of human-readable zk.money tags on Ethereum NameRegistry "
                    + "over Tor instead of raw 0x addresses."
            )
            AdaptiveSplitRow {
                TextField("Handle", text: $zkHandleInput, prompt: Text("alice.zk.money or @alice"))
                    .textFieldStyle(.roundedBorder)
                    .disabled(wallet.zkMoneyHandleBusy)
            } trailing: {
                Button(wallet.zkMoneyHandleBusy ? "Checking…" : "Look Up") {
                    Task { await wallet.resolveZkMoneyHandle(zkHandleInput) }
                }
                .buttonStyle(.cloakProminent)
                .fixedSize()
                .disabled(
                    !wallet.online || wallet.zkMoneyHandleBusy
                        || zkHandleInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                )
            }
            if !wallet.online {
                CaptionNote("Offline mode blocks Tor handle lookups.")
            }
            if let lookup = wallet.zkMoneyHandleLookup {
                switch lookup {
                case .available(_, let handle, let nameHashHex):
                    LabeledContent("Status") {
                        Text(verbatim: "\(handle) is available")
                            .foregroundStyle(.green)
                    }
                    LabeledContent("ENS NameHash") {
                        ShieldedWalletAddress(address: nameHashHex, sensitive: false, copyLabel: "Copy nameHash")
                    }
                    AdaptiveSplitRow {
                        CaptionNote("Claim this handle via Oxide NameRegistry & ClaimFPC on wallet.zk.money.")
                    } trailing: {
                        Button {
                            activeSheet = .externalURL(Self.zkMoneyURL)
                        } label: {
                            Label("Claim on zk.money", systemImage: "arrow.up.right")
                        }
                        .controlSize(.small)
                        .fixedSize()
                    }
                case .registeredPendingMetadata(_, let handle, let l1Acct, let nameHashHex):
                    LabeledContent("Status") {
                        Text(verbatim: "\(handle) is already registered")
                            .foregroundStyle(.orange)
                    }
                    LabeledContent("Oxide L1 Owner") {
                        ShieldedWalletAddress(address: l1Acct, sensitive: false, copyLabel: "Copy L1 owner")
                    }
                    LabeledContent("ENS NameHash") {
                        ShieldedWalletAddress(address: nameHashHex, sensitive: false, copyLabel: "Copy nameHash")
                    }
                    CaptionNote("Owned on L1 NameRegistry; Aztec v6 L2 account metadata has not been published yet.")
                case .resolved(_, let handle, let l1Acct, let l2Addr, let rollupVer, let hasSipa, let current):
                    LabeledContent("Handle") { Text(verbatim: handle).font(.callout.weight(.medium)) }
                    LabeledContent("Aztec L2 Address") {
                        ShieldedWalletAddress(address: l2Addr, copyLabel: "Copy Aztec address")
                    }
                    LabeledContent("Rollup & SIPA") {
                        Text(verbatim: "\(current ? "Current v6 rollup" : "Older rollup #\(rollupVer)") · \(hasSipa ? "SIPA stealth key active" : "No SIPA key")")
                            .font(.caption)
                            .foregroundStyle(current ? .green : .orange)
                    }
                    LabeledContent("Oxide L1 Account") {
                        ShieldedWalletAddress(address: l1Acct, sensitive: false, copyLabel: "Copy L1 account")
                    }
                    if unlocked && current && ZkMoneyLinkCodec.isHandleSendCompatible(activeNetwork: wallet.network) {
                        Button("Send to \(handle)…") { openSheet(.send, prefillSend: handle) }
                            .controlSize(.small)
                            .disabled(
                                !wallet.online || wallet.busy || wallet.proving
                                    || wallet.needsReconcile || wallet.p256LocalKeyMissing
                            )
                    } else if unlocked && current {
                        CaptionNote("Mainnet zk.money handle sends stay locked off while on \(wallet.network.title).")
                    }
                }
            }
        }

        Section("zk.money Paylinks & Payment Requests") {
            CaptionNote(
                "Inspect wallet.zk.money/paylink# and /request# links locally in memory without sending "
                    + "bearer secrets over the network, or mint a shareable DAI payment request."
            )
            AdaptiveSplitRow {
                TextField("Paylink or Request URL", text: $zkLinkInput, prompt: Text("https://wallet.zk.money/request#… or /paylink#…"))
                    .textFieldStyle(.roundedBorder)
                    .monospaced()
            } trailing: {
                Button("Inspect") { wallet.inspectZkMoneyLink(zkLinkInput) }
                    .fixedSize()
                    .disabled(zkLinkInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            if let inspected = wallet.zkMoneyInspectedLink {
                switch inspected {
                case .request(let req):
                    let sym = req.tokenSymbol ?? "DAI"
                    LabeledContent("Requester") { Text(verbatim: "\(req.requesterTag).zk.money").font(.callout.weight(.medium)) }
                    LabeledContent("Amount") {
                        Text(verbatim: groupedAmount(atomic: req.amountAtomic, decimals: req.tokenDecimals, symbol: sym))
                            .monospacedDigit()
                    }
                    if let note = req.sanitizedNote {
                        LabeledContent("Note") { Text(verbatim: note).fixedSize(horizontal: false, vertical: true) }
                    }
                    if let sipa = req.sipaAddress {
                        LabeledContent("L1 SIPA Deposit") { ShieldedWalletAddress(address: sipa, sensitive: false) }
                    }
                    if unlocked && ZkMoneyLinkCodec.isTargetNetworkCompatible(
                        requestNetworkId: req.networkId,
                        activeNetwork: wallet.network
                    ) {
                        Button("Pay Request…") {
                            resetDrafts()
                            syncDefaultTokenTags()
                            sendRawInput = zkLinkInput
                            if req.amountAtomic != "0" {
                                sendAmountDecimal = AztecAmountFormatter.format(atomic: req.amountAtomic, decimals: req.tokenDecimals)
                            }
                            let targetTok = req.tokenAddress ?? ZkMoneyProfile.daiL2Address
                            if wallet.availableTokens.contains(where: { $0.l2TokenAddress.caseInsensitiveCompare(targetTok) == .orderedSame }) {
                                sendTokenTag = targetTok
                            } else {
                                sendTokenTag = Self.customTokenTag
                                sendCustomToken = targetTok
                            }
                            wallet.clearInspectedRequest()
                            activeSheet = .send
                        }
                        .controlSize(.small)
                        .disabled(!wallet.online || wallet.busy || wallet.proving || wallet.needsReconcile || wallet.p256LocalKeyMissing)
                    } else if unlocked {
                        CaptionNote(
                            "This request targets Aztec \(req.networkId); cross-network sends from "
                                + "\(wallet.network.title) are blocked."
                        )
                    }
                case .paylink(let pl):
                    InlineNoticeBanner(
                        "Bearer escrow decoded locally (raw secret not stored). Claiming escrowed private DAI requires the local Aztec prover pack and Touch ID.",
                        title: pl.paylinkType == "paylinkEmail" ? "Email Paylink Escrow" : "Direct Paylink Escrow",
                        tone: .attention, symbol: "link.badge.plus"
                    )
                    LabeledContent("Rollup Target") {
                        Text(verbatim: pl.rollupMatchesV6 ? "Aztec v6 Mainnet (chain \(pl.chainId))" : "Chain \(pl.chainId) · Rollup \(pl.rollupVersion)")
                            .font(.caption)
                            .foregroundStyle(pl.rollupMatchesV6 ? .green : .orange)
                    }
                    LabeledContent("Fallback Key Hash") { ShieldedWalletAddress(address: pl.fallbackKeyHashHex, sensitive: false) }
                }
            }
            DisclosureGroup {
                TextField("Your zk.money Handle", text: $zkReqHandleInput, prompt: Text("yourname.zk.money"))
                TextField("Amount (DAI)", text: $zkReqAmountInput, prompt: Text("e.g. 50.00")).monospacedDigit()
                TextField("Note (Optional)", text: $zkReqNoteInput, prompt: Text("Plain text memo"))
                Button("Generate Request Link & QR") {
                    wallet.generateZkMoneyRequestLink(handle: zkReqHandleInput, amountDecimal: zkReqAmountInput, note: zkReqNoteInput)
                }
                .disabled(zkReqHandleInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || zkReqAmountInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                if let generated = wallet.zkMoneyRequestLink {
                    qrCopyBlock(payload: generated, sensitive: false)
                }
            } label: {
                DisclosureLabel("Create zk.money Request Link")
            }
        }

        Section("Fund Private DAI (Ethereum → Oxide DAI)") {
            AdaptiveSegmentedPicker(title: "Funding Asset", selection: $zkFundAsset, labelsHidden: false, fixedSegmented: false) {
                Text("DAI").tag(ZkMoneyFundingAsset.dai)
                Text("USDC → DAI").tag(ZkMoneyFundingAsset.usdc)
                Text("USDT → DAI").tag(ZkMoneyFundingAsset.usdt)
            }
            TextField("Deposit Amount (\(zkFundAsset.rawValue))", text: $zkFundAmountInput, prompt: Text("Under 2,500 recommended"))
                .monospacedDigit()
            if let quote = ZkMoneyFundingQuote.evaluate(
                asset: zkFundAsset,
                amountDecimal: zkFundAmountInput,
                portalTxCapAtomic: wallet.zkMoneyOxideStatus?.portalTxCapAtomic
            ) {
                if !quote.withinPolicyLimit {
                    InlineNoticeBanner(
                        "Amount exceeds the $5,000 zk.money per-operation limit. Lower the amount before depositing.",
                        title: "Over Limit", tone: .blocked, symbol: "exclamationmark.octagon.fill"
                    )
                } else if !quote.withinEarlyLaunchCap {
                    InlineNoticeBanner(
                        "zk.money recommends keeping early deposits under $2,500 while proving safeguards mature.",
                        title: "Early-Launch Cap Guidance", tone: .attention, symbol: "exclamationmark.triangle.fill"
                    )
                }
                CaptionNote(quote.disclosure)
            }
            LabeledContent("Oxide DAI Portal") {
                ShieldedWalletAddress(address: ZkMoneyProfile.daiPortalAddress, sensitive: false, copyLabel: "Copy Oxide DAI portal")
            }
            AdaptiveSplitRow {
                if let onOpenEvmWallet {
                    Button("Fund from Cloak EVM Wallet") { onOpenEvmWallet() }
                        .buttonStyle(.cloakProminent)
                        .controlSize(.small)
                }
            } trailing: {
                Button {
                    activeSheet = .externalURL(Self.zkMoneyURL)
                } label: {
                    Label("Open wallet.zk.money", systemImage: "arrow.up.right")
                }
                .controlSize(.small)
            }
        }

        #if DEBUG || CLOAK_DEV_PRIVATE_FUNDS
        Section("Revolut -> Private Aztec (zkTLS Dev Preview)") {
            CaptionNote(
                "Dev preview: desktop verifies AWS Nitro COSE/X.509 (pinned PCR0), notary signatures, or signed "
                    + "DKIM emails locally before Touch ID approval. Onchain settlement stays pending until confirmed."
            )
            if let err = wallet.revolutHandoffError {
                ShieldedWalletProblemText(message: err)
            }
            AdaptiveSegmentedPicker(title: "Currency", selection: $revCurrency) {
                ForEach(AztecFiatCurrency.allCases) { cur in
                    Text(cur.rawValue).tag(cur)
                }
            }
            AdaptiveSegmentedPicker(title: "Target Asset", selection: $revTargetAsset) {
                ForEach(AztecTargetAsset.allCases) { asset in
                    Text(asset.rawValue).tag(asset)
                }
            }
            TextField("Fiat Amount (\(revCurrency.rawValue))", text: $revAmountInput, prompt: Text("e.g. 40.00"))
                .monospacedDigit()
            Picker("zkTLS Verifier", selection: $revScheme) {
                ForEach(AztecZkTlsScheme.allCases) { s in
                    Text(s.displayLabel).tag(s)
                }
            }
            .pickerStyle(.menu)
            TextField("Maker @revtag (Optional)", text: $revTagInput, prompt: Text("Leave blank to select on Mobile"))
                .monospaced()
            TextField("Label (Optional)", text: $revMemoInput, prompt: Text("e.g. Private top-up"))
            TMFlowLayout(spacing: 8) {
                Button("Create Mobile Handoff QR") {
                    wallet.createRevolutHandoff(
                        currency: revCurrency,
                        amountDecimal: revAmountInput,
                        targetAsset: revTargetAsset,
                        scheme: revScheme,
                        revtag: revTagInput,
                        memo: revMemoInput
                    )
                }
                .buttonStyle(.cloakProminent)
                .controlSize(.small)
                .disabled(
                    (wallet.network == .testnet && !wallet.online)
                        || revAmountInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                )
            }
            if wallet.network == .testnet && !wallet.online {
                CaptionNote("Testnet Revolut zkTLS handoffs require Tor routing; switch to Local Sandbox or disable Offline mode.")
            }

            let sessions = wallet.revolutHandoffs
            if let activeQR = sessions.first(where: { $0.status == .intentReady }), let qrUrl = activeQR.qrUrl {
                Divider()
                CaptionNote(
                    "Scan in Regents Mobile (iOS or Android). QR carries only session ID, network, and desktop fingerprint "
                        + "— zero bank cookies, IBANs, or amounts."
                )
                qrCopyBlock(payload: qrUrl, sensitive: false)
            }
            if !sessions.isEmpty {
                let q = handoffsQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                let filtered = q.isEmpty ? sessions : sessions.filter { s in
                    s.expectedAmountDisplay.lowercased().contains(q)
                        || s.status.displayLabel.lowercased().contains(q)
                        || s.targetAsset.rawValue.lowercased().contains(q)
                        || (s.memoTag ?? "").lowercased().contains(q)
                }
                if sessions.count > 5 {
                    filterBar(
                        label: "Filter handoffs",
                        prompt: "Filter by currency, status, or label…",
                        query: $handoffsQuery,
                        count: filtered.count,
                        singular: "handoff",
                        plural: "handoffs"
                    )
                }
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(filtered) { item in
                            revolutHandoffRow(item)
                        }
                    }
                    .padding(.vertical, 2)
                }
                .frame(maxHeight: filtered.count > 6 ? 320 : nil)
            }
        }
        #endif

        Section("Oxide AWS Nitro Enclave Verification") {
            let status = wallet.zkMoneyOxideStatus
            AdaptiveSplitRow {
                VStack(alignment: .leading, spacing: 2) {
                    Text(
                        status == nil
                            ? "Oxide Nitro Enclave PCR0 pinned (unverified this session)"
                            : (status!.pcr0MatchesOnChain ? "PCR0 verified on Ethereum TeeRegistry" : "On-chain PCR0 mismatch detected")
                    )
                    .font(.callout.weight(.medium))
                    .foregroundStyle(status == nil ? Color.primary : (status!.pcr0MatchesOnChain ? Color.green : Color.red))
                    CaptionNote("Independent AWS Nitro Enclave checks balance invariants alongside Aztec ZK proofs.")
                }
            } trailing: {
                Button(wallet.zkMoneyOxideBusy ? "Verifying…" : "Verify over Tor") {
                    Task { await wallet.verifyOxideEnclaveAndPortal() }
                }
                .controlSize(.small)
                .fixedSize()
                .disabled(!wallet.online || wallet.zkMoneyOxideBusy)
            }
            if !wallet.online {
                CaptionNote("Offline mode blocks Tor enclave verification.")
            }
            if let status {
                if let avail = status.portalAvailableAtomic {
                    LabeledContent("Portal Available Capacity") {
                        Text(verbatim: groupedAmount(atomic: avail, decimals: 18, symbol: "DAI"))
                            .monospacedDigit().foregroundStyle(.secondary)
                    }
                }
                if let cap = status.portalTxCapAtomic {
                    LabeledContent("Portal Max Single Tx") {
                        Text(verbatim: groupedAmount(atomic: cap, decimals: 18, symbol: "DAI"))
                            .monospacedDigit().foregroundStyle(.secondary)
                    }
                }
            }
            DisclosureGroup(isExpanded: $showOxideDetails) {
                LabeledContent("TeeRegistry (L1)") { ShieldedWalletAddress(address: ZkMoneyProfile.teeRegistry, sensitive: false) }
                LabeledContent("Pinned PCR0") { ShieldedWalletAddress(address: ZkMoneyProfile.expectedPCR0Hex, sensitive: false) }
                LabeledContent("Frozen Notes Refund") { ShieldedWalletAddress(address: ZkMoneyProfile.frozenNotesRefundVerifier, sensitive: false) }
                LabeledContent("Mainnet L2 Signing") {
                    Text(AztecNetwork.isMainnetEnabled ? "Enabled" : "Locked off until audit completes")
                        .font(.caption).foregroundStyle(.secondary)
                }
            } label: {
                DisclosureLabel("Oxide contracts & emergency refund verifiers")
            }
        }
    }

    #if DEBUG || CLOAK_DEV_PRIVATE_FUNDS
    private func revolutHandoffRow(_ item: AztecZkTlsHandoffSession) -> some View {
        let toneColor: Color = switch item.status {
        case .settledShielded: .green
        case .awaitingDesktopApproval, .provingAztecNote: .orange
        case .approvedPreviewStub, .rejected, .expired: .secondary
        default: .blue
        }
        return AdaptiveSplitRow {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(verbatim: "\(item.expectedAmountDisplay) -> \(item.targetAsset.rawValue)")
                        .font(.callout.weight(.medium).monospacedDigit())
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Text(verbatim: item.status.displayLabel)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(toneColor)
                        .fixedSize()
                }
                CaptionNote(
                    "\(item.zkTlsScheme.displayLabel) · \(item.network) · rev \(item.revision)"
                        + (item.memoTag.map { " · \($0)" } ?? ""),
                    font: .caption2
                )
                if item.localProofVerified, let anchor = item.verifiedTrustAnchor {
                    CaptionNote("Verified locally · \(anchor)", font: .caption2)
                }
                if let commit = item.proofCommitment {
                    CaptionNote("Proof: \(commit.prefix(20))…", font: .caption2)
                }
                if let noteCommit = item.noteCommitment {
                    CaptionNote("Prepared note: \(noteCommit.prefix(20))…", font: .caption2)
                }
                if let err = item.errorMessage, !err.isEmpty {
                    Text(verbatim: err)
                        .font(.caption2)
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
        } trailing: {
            TMFlowLayout(spacing: 6) {
                if item.status == .awaitingDesktopApproval {
                    Button("Approve & Prepare Note (Touch ID)") {
                        Task { await wallet.approveRevolutHandoffLocally(sessionId: item.sessionId) }
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(!item.localProofVerified)
                } else if item.status == .provingAztecNote && item.localProofVerified && item.noteCommitment == nil {
                    Button("Prepare Note in PXE") {
                        Task { await wallet.approveRevolutHandoffLocally(sessionId: item.sessionId) }
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(wallet.account == nil || wallet.busy || wallet.proving)
                }
                if !item.status.isTerminal {
                    Button("Cancel") {
                        wallet.cancelRevolutHandoff(sessionId: item.sessionId)
                    }
                    .controlSize(.small)
                }
            }
        }
    }
    #endif

    private var lockedOnboardingSection: some View {
        Section("Private Account (Testnet & Sandbox)") {
            CaptionNote(
                "Hold and send confidential notes on Aztec with local Apple Silicon proving and Tor routing. Keys stay on this Mac.",
                font: .callout
            )

            if !wallet.hasWallet {
                Picker("Account Security", selection: $selectedAccountType) {
                    Text(AztecAccountType.schnorr.title).tag(AztecAccountType.schnorr)
                    Text(AztecAccountType.ecdsaR1SecureEnclave.title).tag(AztecAccountType.ecdsaR1SecureEnclave)
                }
                .disabled(wallet.busy || wallet.proving)
                CaptionNote(
                    selectedAccountType == .schnorr
                        ? "Recommended: standard Aztec Schnorr account contract with full portable encrypted backups."
                        : "Preview: generates a hardware secp256r1 key bound to this Mac's Secure Enclave. Hardware keys cannot be exported in .cloakaztec backups."
                )
            }

            TMFlowLayout(spacing: 8) {
                Button(wallet.hasWallet ? "Unlock Aztec Account" : "Create Aztec Account") {
                    Task { await wallet.openOrCreateAccount(create: !wallet.hasWallet, accountType: selectedAccountType) }
                }
                .buttonStyle(.cloakProminent)
                .disabled(wallet.busy || wallet.proving || !wallet.hasLocalHelperBinary)

                if !wallet.hasWallet {
                    Button("Restore Backup…") { openSheet(.restoreBackup, syncTokens: false) }
                        .disabled(wallet.busy || wallet.proving || !wallet.hasLocalHelperBinary)
                }
            }
            if !wallet.hasLocalHelperBinary {
                CaptionNote("Requires the verified local Aztec proving runtime pack before creating or unlocking an account.")
            }
        }
    }

    @ViewBuilder
    private func assetsTabSections(account acct: AztecAccountSummary, needsReconcile: Bool) -> some View {
        if wallet.p256LocalKeyMissing {
            Section {
                InlineNoticeBanner(
                    "This account's hardware P-256 key is missing from this Mac's Keychain. Account opened read-only; restore on the original Mac to sign.",
                    title: "Hardware Key Missing on This Mac", tone: .attention, symbol: "key.slash"
                )
            }
        }

        if needsReconcile {
            Section {
                InlineNoticeBanner(
                    "Finish L1 bridge scan and pending transaction reconciliation to unlock sending and bridging.",
                    title: "Reconciliation Required", tone: .attention, symbol: "exclamationmark.triangle.fill"
                )
            }
        }

        Section("Quick Actions") {
            let lockedForActions = wallet.busy || wallet.proving
            let sendDisabled = !wallet.online || lockedForActions || wallet.p256LocalKeyMissing
            TMFlowLayout(spacing: 8) {
                if needsReconcile {
                    quickActionButton(
                        wallet.busy ? "Reconciling…" : "Reconcile Now",
                        prominent: true,
                        disabled: !wallet.online || lockedForActions
                    ) {
                        Task { await wallet.syncAndReconcile() }
                    }
                    quickActionButton("Receive…", disabled: lockedForActions || needsReconcile) { openSheet(.receive, reset: false) }
                } else {
                    let receiveFirst = wallet.fundedTokenCount == 0
                    if receiveFirst {
                        quickActionButton("Receive…", prominent: true, disabled: lockedForActions) { openSheet(.receive, reset: false) }
                        quickActionButton("Send…", disabled: sendDisabled) { openSheet(.send) }
                    } else {
                        quickActionButton("Send…", prominent: true, disabled: sendDisabled) { openSheet(.send) }
                        quickActionButton("Receive…", disabled: lockedForActions) { openSheet(.receive, reset: false) }
                    }
                }
                quickActionButton("Bridge…", disabled: lockedForActions || needsReconcile || wallet.p256LocalKeyMissing) {
                    openSheet(.bridge)
                }
                if !needsReconcile {
                    Button(wallet.busy ? "Syncing…" : "Sync") {
                        Task { await wallet.syncAndReconcile() }
                    }
                    .controlSize(.small)
                    .disabled(!wallet.online || lockedForActions)
                }
            }
            if let summary = wallet.lastProvingSummary {
                Label(summary, systemImage: "bolt.shield")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }

        Section("Confidential Balances") {
            let balanceMap = Dictionary(
                uniqueKeysWithValues: (wallet.balances?.spendablePrivate ?? []).map {
                    ($0.tokenAddress.lowercased(), $0.amountAtomic)
                }
            )
            let extraBalances = (wallet.balances?.spendablePrivate ?? []).filter { bal in
                !wallet.availableTokens.contains { $0.l2TokenAddress.caseInsensitiveCompare(bal.tokenAddress) == .orderedSame }
            }
            if wallet.availableTokens.isEmpty && extraBalances.isEmpty {
                CaptionNote(
                    wallet.network == .testnet
                        ? "No audited Aztec Testnet Alpha token contracts are pinned yet. Switch to Local Sandbox for local dev fixtures, or paste a verified contract in Receive / Send."
                        : "No private balances yet."
                )
            }
            ForEach(wallet.availableTokens) { token in
                let rawAtomic = balanceMap[token.l2TokenAddress.lowercased()] ?? "0"
                let formatted = groupedAmount(atomic: rawAtomic, decimals: token.decimals, symbol: token.symbol)
                AdaptiveSplitRow(spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: token.symbol)
                            .font(.callout.weight(.semibold))
                            .lineLimit(1)
                            .truncationMode(.tail)
                        Text(verbatim: token.isLocalSandboxFixture == true ? "\(token.name) · Sandbox fixture" : token.name)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                            .truncationMode(.tail)
                    }
                } trailing: {
                    Text(verbatim: formatted)
                        .font(.callout.monospacedDigit())
                        .lineLimit(1)
                        .minimumScaleFactor(0.75)
                        .truncationMode(.middle)
                        .privacySensitive()
                }
            }
            ForEach(extraBalances) { bal in
                LabeledContent(bal.symbol ?? "Custom Token") {
                    Text(verbatim: "\(AztecDisplayFormatter.formatGroupedDecimal(bal.amountAtomic)) units")
                        .monospacedDigit()
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .privacySensitive()
                }
            }
        }

        let pendingClaims = wallet.balances?.pendingBridgeClaims ?? []
        if !pendingClaims.isEmpty {
            let claimHeader = "Pending L1 → L2 Bridge Claims (\(AztecDisplayFormatter.pluralized(pendingClaims.count, singular: "deposit", plural: "deposits")))"
            Section(claimHeader) {
                ForEach(pendingClaims) { claim in
                    AdaptiveSplitRow {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: groupedWalletAmount(atomic: claim.amountAtomic, tokenAddress: claim.tokenAddress, isL1: true))
                                .font(.callout.weight(.medium).monospacedDigit())
                                .lineLimit(1)
                                .minimumScaleFactor(0.75)
                                .truncationMode(.middle)
                            let claimStatus = claim.status == "awaiting_claim"
                                ? "Ready to claim"
                                : claim.status.replacingOccurrences(of: "_", with: " ").capitalized
                            Text(verbatim: "Deposit #\(claim.depositNonce.formatted()) · \(claimStatus)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    } trailing: {
                        Button("Claim…") {
                            wallet.lastError = nil
                            activeSheet = .claimBridge(claim)
                        }
                        .controlSize(.small)
                        .fixedSize()
                        .disabled(wallet.busy || wallet.proving || needsReconcile || wallet.p256LocalKeyMissing)
                    }
                }
            }
        }

        Section("Account & Recovery") {
            LabeledContent("Aztec Address") {
                ShieldedWalletAddress(address: acct.accountAddress, copyLabel: "Copy Aztec address")
            }
            LabeledContent("Signing Protection") {
                Text(verbatim: wallet.signingProtectionLabel)
                    .foregroundStyle(wallet.p256LocalKeyMissing ? Color.orange : Color.secondary)
            }
            AdaptiveSplitRow {
                Button("Export Encrypted Backup…") { openSheet(.exportBackup, syncTokens: false) }
                    .disabled(wallet.busy || wallet.proving)
            } trailing: {
                Button {
                    activeSheet = .externalURL(Self.docsURL)
                } label: {
                    Label("Aztec Docs", systemImage: "arrow.up.right")
                }
                .buttonStyle(.borderless)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize()
            }
            DisclosureGroup(isExpanded: $showTechnicalDetails) {
                LabeledContent("Synced Block") {
                    Text(verbatim: "\(wallet.balances?.syncedBlock ?? 0)").monospacedDigit().foregroundStyle(.secondary)
                }
                LabeledContent("Contract") {
                    Text(verbatim: wallet.balances?.accountContractName ?? acct.accountContractName ?? "SchnorrAccountContract")
                        .font(.caption.monospaced()).foregroundStyle(.secondary)
                }
                if let p256 = wallet.balances?.p256PublicKeyHex ?? acct.p256PublicKeyHex {
                    LabeledContent("Hardware P-256 Public Key") {
                        ShieldedWalletAddress(address: p256, sensitive: false, copyLabel: "Copy P-256 public key")
                    }
                }
                LabeledContent("Public Fee Juice") {
                    Text(verbatim: "\(wallet.balances?.feeCredit.amountAtomic ?? "0") \(wallet.balances?.feeCredit.asset ?? "FEE_JUICE")")
                        .monospacedDigit().foregroundStyle(.secondary)
                }
                LabeledContent("Local Prover") {
                    Text(verbatim: wallet.proverStatusLabel)
                        .font(.caption).foregroundStyle(.secondary)
                }
                CaptionNote(
                    "Cryptography note: Aztec UltraHonk currently uses BN254. Keep shielded Testnet Alpha "
                        + "balances modest; Mainnet remains locked until independent security audit completes."
                )
            } label: {
                DisclosureLabel("Technical details")
            }
        }
    }

    @ViewBuilder
    private var permissionsTabSections: some View {
        let grants = wallet.authWits
        let query = permissionsQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = query.isEmpty ? grants : grants.filter { g in
            g.callerLabel.lowercased().contains(query)
                || g.scopeSummary.lowercased().contains(query)
                || g.status.lowercased().contains(query)
        }
        Section("App Permissions (AuthWit)") {
            CaptionNote(
                "Apps and contracts you explicitly authorize to act on your private account. "
                    + "Permissions are contract-scoped and time-limited."
            )

            if grants.count > 5 {
                filterBar(
                    label: "Filter permissions",
                    prompt: "Filter by app, scope, or status…",
                    query: $permissionsQuery,
                    count: filtered.count,
                    singular: "permission",
                    plural: "permissions"
                )
            }

            if grants.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("No active permissions")
                        .font(.callout.weight(.medium))
                    CaptionNote(
                        "When you approve a private swap or dApp permission via Wallet SDK, "
                            + "it appears here with a 1-click Revoke button."
                    )
                }
                .padding(.vertical, 4)
            } else if filtered.isEmpty {
                Text("No permissions match “\(permissionsQuery)”.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(filtered) { grant in
                            let expiry = AztecDisplayFormatter.formatGrantExpiry(grant.expiresAtUnix)
                            HStack(alignment: .top, spacing: 10) {
                                VStack(alignment: .leading, spacing: 3) {
                                    HStack(spacing: 6) {
                                        Text(verbatim: grant.callerLabel.isEmpty ? "Unnamed App" : grant.callerLabel)
                                            .font(.callout.weight(.medium))
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                        Text(verbatim: grant.visibility == "private" ? "Private" : "Public")
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                            .fixedSize()
                                    }
                                    if !grant.scopeSummary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                        Text(verbatim: grant.scopeSummary)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(3)
                                            .truncationMode(.tail)
                                            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                                            .fixedSize(horizontal: false, vertical: true)
                                    }
                                    Text(verbatim: expiry.text)
                                        .font(.caption2)
                                        .foregroundStyle(expiry.isExpired ? Color.orange : Color.secondary)
                                        .lineLimit(1)
                                }
                                .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                                if grant.status == "active" && !expiry.isExpired {
                                    Button("Revoke") {
                                        Task { await wallet.revokeAuthWit(grant.authwitId) }
                                    }
                                    .controlSize(.small)
                                    .fixedSize()
                                    .disabled(wallet.busy || wallet.proving || wallet.p256LocalKeyMissing)
                                } else {
                                    Text(verbatim: expiry.isExpired ? "Expired" : grant.status.capitalized)
                                        .font(.caption)
                                        .foregroundStyle(expiry.isExpired ? Color.orange : Color.secondary)
                                        .fixedSize()
                                }
                            }
                        }
                    }
                    .padding(.vertical, 2)
                }
                .frame(maxHeight: filtered.count > 8 ? 360 : nil)
            }
        }
    }

    @ViewBuilder
    private func activityTabSections(needsReconcile: Bool) -> some View {
        let txs = wallet.balances?.recentTransactions ?? []
        let query = activityQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = query.isEmpty ? txs : txs.filter { tx in
            humanActionTitle(tx.actionKind).lowercased().contains(query)
                || humanTxStatus(tx.status).lowercased().contains(query)
                || tx.txHash.lowercased().contains(query)
        }
        Section("Transactions") {
            if txs.count > 5 {
                filterBar(
                    label: "Filter transactions",
                    prompt: "Filter by action, status, or hash…",
                    query: $activityQuery,
                    count: filtered.count,
                    singular: "transaction",
                    plural: "transactions"
                )
            }
            if txs.isEmpty {
                Text("No Aztec transactions yet.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else if filtered.isEmpty {
                Text("No transactions match “\(activityQuery)”.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(filtered) { tx in
                            AdaptiveSplitRow {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(verbatim: humanActionTitle(tx.actionKind))
                                        .font(.callout.weight(.medium))
                                        .lineLimit(1)
                                        .truncationMode(.tail)
                                    HStack(spacing: 6) {
                                        if let tok = tx.tokenAddress, let amt = tx.amountAtomic {
                                            Text(verbatim: groupedWalletAmount(atomic: amt, tokenAddress: tok))
                                                .font(.caption.monospacedDigit())
                                                .lineLimit(1)
                                                .truncationMode(.middle)
                                                .privacySensitive()
                                        }
                                        ShieldedWalletAddress(address: tx.txHash, sensitive: false)
                                    }
                                }
                                .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                            } trailing: {
                                VStack(alignment: .trailing, spacing: 2) {
                                    Text(verbatim: humanTxStatus(tx.status))
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(txStatusColor(tx.status))
                                        .lineLimit(1)
                                    if let ms = tx.provingDurationMs, ms > 0 {
                                        let secs = String(format: "%.1fs", Double(ms) / 1_000.0)
                                        let eng = AztecDisplayFormatter.humanProverEngine(tx.proverEngine)
                                        Text(verbatim: "\(secs) · \(eng)")
                                            .font(.caption2.monospacedDigit())
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                            .truncationMode(.tail)
                                    }
                                }
                                .fixedSize(horizontal: true, vertical: false)
                            }
                        }
                    }
                    .padding(.vertical, 2)
                }
                .frame(maxHeight: filtered.count > 8 ? 380 : nil)
            }
            HStack {
                Spacer()
                Button(wallet.busy ? "Working…" : (needsReconcile ? "Reconcile" : "Refresh")) {
                    Task { await wallet.syncAndReconcile() }
                }
                .controlSize(.small)
                .disabled(!wallet.online || wallet.busy || wallet.proving)
            }
        }
    }

    private func txStatusColor(_ status: String) -> Color {
        switch status {
        case "finalized": .green
        case "failed", "reverted": .red
        default: .orange
        }
    }

    private func aztecSheet<Content: View, Footer: View>(
        title: String,
        subtitle: String,
        symbol: String,
        width: CGFloat = 520,
        maxHeight: CGFloat = 430,
        locked: Bool? = nil,
        onDismiss: (() -> Void)? = nil,
        @ViewBuilder content: () -> Content,
        @ViewBuilder footer: () -> Footer
    ) -> some View {
        let isLocked = locked ?? wallet.busy
        let builtContent = content()
        let builtFooter = footer()
        return ActionSheetChrome(
            title: title,
            subtitle: subtitle,
            symbol: symbol,
            width: width,
            onDismissRequest: {
                if !isLocked {
                    if let onDismiss { onDismiss() } else { activeSheet = nil }
                }
            }
        ) {
            Form {
                if let err = wallet.lastError {
                    Section { ShieldedWalletProblemText(message: err) }
                }
                builtContent
            }
            .formStyle(.grouped)
            .frame(maxHeight: maxHeight)
            .textSelection(.enabled)
        } footer: {
            builtFooter
        }
        .modalEditingGuard(isLocked)
    }

    private var receiveSheet: some View {
        let qrPayload = wallet.paymentRequest?.paymentRequestUri ?? wallet.account?.accountAddress ?? ""
        return aztecSheet(
            title: "Receive Private Funds",
            subtitle: "Share your Aztec address or create a single-use private payment link.",
            symbol: "qrcode"
        ) {
            if !qrPayload.isEmpty {
                Section(wallet.paymentRequest == nil ? "Your Aztec Address" : "Single-Use Payment Link") {
                    qrCopyBlock(payload: qrPayload, sensitive: true)
                }
            }
            Section("Create Private Payment Link") {
                tokenAmountFields(
                    tag: $receiveTokenTag,
                    custom: $receiveCustomToken,
                    amount: $receiveAmountDecimal,
                    decimals: resolvedReceiveTarget?.decimals ?? 6,
                    onTokenChange: { _ in wallet.clearPaymentRequest() },
                    onFieldChange: { wallet.clearPaymentRequest() }
                )
                TextField("Memo (Optional)", text: $receiveMemo, prompt: Text("Plain text, max 256 bytes"))
                    .onChange(of: receiveMemo) { _, _ in wallet.clearPaymentRequest() }
                if receiveMemo.utf8.count > 256 {
                    Text("Memo exceeds 256-byte limit.").font(.caption).foregroundStyle(.red)
                }
                HStack(spacing: 8) {
                    Button(wallet.busy ? "Creating…" : "Create Payment Link") {
                        guard let target = resolvedReceiveTarget, let atomic = receiveAtomicAmount else { return }
                        Task { await wallet.generatePaymentRequest(tokenAddress: target.address, amountAtomic: atomic, memo: receiveMemo) }
                    }
                    .disabled(wallet.busy || !isValidReceiveInput)
                    if wallet.paymentRequest != nil {
                        Button("Show Address QR") { wallet.clearPaymentRequest() }
                            .controlSize(.small)
                    }
                }
            }
        } footer: {
            Spacer()
            Button("Done") { activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(wallet.busy)
        }
    }

    @ViewBuilder
    var sendOrReviewSheet: some View {
        if let review = wallet.pendingReview {
            aztecSheet(
                title: "Who can see this?",
                subtitle: "Review privacy exposure before Touch ID approval.",
                symbol: "eye.slash",
                maxHeight: 380,
                locked: wallet.proving,
                onDismiss: {
                    wallet.clearPendingReview()
                    activeSheet = nil
                }
            ) {
                if wallet.proving {
                    Section {
                        HStack(spacing: 10) {
                            ProgressView().controlSize(.small)
                            Text(verbatim: wallet.provingStageLabel ?? "Generating Apple Silicon proof…")
                                .font(.callout)
                        }
                    }
                }
                if review.isSelfPayment == true {
                    Section {
                        InlineNoticeBanner(
                            "This transfer sends private notes back to your own Aztec address.",
                            title: "Self-Payment", tone: .attention, symbol: "arrow.triangle.2.circlepath"
                        )
                    }
                }
                Section("Privacy & Fee Summary") {
                    LabeledContent("Fee Mode") { Text(verbatim: humanFeeRail(review.feeRail)) }
                    LabeledContent("Recipient") {
                        Text(verbatim: review.whoCanSeeThis.recipient).fixedSize(horizontal: false, vertical: true)
                    }
                    LabeledContent("Public Network") {
                        Text(verbatim: review.whoCanSeeThis.publicNetwork).fixedSize(horizontal: false, vertical: true)
                    }
                    LabeledContent("Network Route") {
                        Text(verbatim: review.whoCanSeeThis.outsideServices).fixedSize(horizontal: false, vertical: true)
                    }
                    LabeledContent("Oxide Enclave") {
                        Text(
                            wallet.zkMoneyOxideStatus?.pcr0MatchesOnChain == true
                                ? "AWS Nitro PCR0 verified on L1 TeeRegistry"
                                : "AWS Nitro PCR0 pinned (verify in zk.money tab)"
                        )
                        .foregroundStyle(wallet.zkMoneyOxideStatus?.pcr0MatchesOnChain == true ? Color.green : Color.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    }
                }
            } footer: {
                Button("Back") { wallet.clearPendingReview() }.disabled(wallet.proving)
                Button("Cancel") {
                    wallet.clearPendingReview()
                    activeSheet = nil
                }
                .keyboardShortcut(.cancelAction)
                .disabled(wallet.proving)
                Spacer()
                Button(wallet.proving ? "Proving…" : "Approve & Send") {
                    Task {
                        await wallet.approveAndSendPending()
                        if wallet.pendingReview == nil { activeSheet = nil }
                    }
                }
                .buttonStyle(.cloakProminent)
                .disabled(wallet.proving || !wallet.online)
            }
        } else {
            let sendBlockers = AztecSheetBlockers.send(
                online: wallet.online,
                hasInspected: wallet.inspectedRequest != nil,
                inspectedValid: wallet.inspectedRequest?.valid == true,
                inspectedKind: wallet.inspectedRequest?.kind,
                expired: wallet.inspectedRequest?.expired == true,
                networkMismatch: wallet.inspectedRequest?.networkMismatch == true,
                requiresPublicHandshake: wallet.inspectedRequest?.requiresPublicHandshake == true,
                allowPublicHandshake: allowPublicHandshake,
                feeRail: sendFeeRail,
                allowPublicFeeJuice: allowPublicFeeJuice,
                needsBareAmount: wallet.inspectedRequest?.kind == "aztec_bare_address",
                bareAmountValid: sendBareAtomicAmount != nil,
                maxFeeValid: Self.isValidNonNegativeAtomic(sendMaxFeeAtomic)
            )
            aztecSheet(
                title: "Send Private Transfer",
                subtitle: "Paste a private payment link or an Aztec address.",
                symbol: "paperplane",
                width: 540
            ) {
                if wallet.fundedTokenCount == 0 {
                    Section {
                        InlineNoticeBanner(
                            "Your \(wallet.network.title) account currently has 0 spendable private balance. Receive a payment or bridge funds first.",
                            title: "Account Unfunded", tone: .attention, symbol: "tray.and.arrow.down"
                        )
                        TMFlowLayout(spacing: 8) {
                            Button("Open Receive…") {
                                activeSheet = .receive
                            }
                            .controlSize(.small)
                            if wallet.hasVerifiedBridgeTokens {
                                Button("Open Bridge…") {
                                    activeSheet = .bridge
                                }
                                .controlSize(.small)
                            }
                        }
                    }
                }
                Section("Recipient, zk.money Handle, or Link") {
                    TextField(
                        "Handle, Payment Link, or Address", text: $sendRawInput,
                        prompt: Text("alice.zk.money, wallet.zk.money/request#…, cloak-aztec-pay:v1:…, or 0x…"), axis: .vertical
                    )
                    .lineLimit(2...3)
                    .monospaced()
                    .disabled(wallet.busy)
                    .onChange(of: sendRawInput) { _, _ in
                        wallet.clearInspectedRequest()
                        allowPublicHandshake = false
                    }
                    Button(wallet.busy ? "Inspecting…" : "Continue") {
                        Task { await wallet.inspectPaymentRequest(sendRawInput) }
                    }
                    .disabled(wallet.busy || sendRawInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                if let inspected = wallet.inspectedRequest {
                    Section("Transfer Details") {
                        if let warning = inspected.warning, !warning.isEmpty {
                            InlineNoticeBanner(
                                warning,
                                title: inspected.kind == "zkmoney_bearer_claim_link" ? "Bearer Claim Link" : "Privacy Check",
                                tone: .attention, symbol: "exclamationmark.triangle.fill"
                            )
                        }
                        if let recipient = inspected.recipient {
                            LabeledContent("Recipient") {
                                ShieldedWalletAddress(address: recipient, copyLabel: "Copy recipient")
                            }
                        }
                        if inspected.kind == "aztec_payment_request",
                           let tok = inspected.tokenAddress, let amt = inspected.amountAtomic {
                            LabeledContent("Amount") {
                                Text(verbatim: wallet.formatAmount(atomic: amt, tokenAddress: tok)).monospacedDigit()
                            }
                            if let memo = inspected.memoSanitizedPlainText, !memo.isEmpty {
                                LabeledContent("Memo") {
                                    Text(verbatim: memo)
                                        .lineLimit(4)
                                        .truncationMode(.tail)
                                        .multilineTextAlignment(.trailing)
                                        .frame(minWidth: 0, maxWidth: .infinity, alignment: .trailing)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        } else if inspected.kind == "aztec_bare_address" {
                            tokenAmountFields(
                                tag: $sendTokenTag,
                                custom: $sendCustomToken,
                                amount: $sendAmountDecimal,
                                decimals: resolvedSendBareTarget?.decimals ?? 6,
                                onTokenChange: { next in
                                    if let tok = resolvedToken(for: next) {
                                        sendMaxFeeAtomic = tok.defaultMaxFeeAtomic
                                    }
                                },
                                onFieldChange: {}
                            )
                        }
                        if inspected.kind != "zkmoney_bearer_claim_link" {
                            Picker("Fee Payment", selection: $sendFeeRail) {
                                Text("Private fee (Recommended)").tag("private_fpc")
                                Text("Sponsored (Testnet free gas)").tag("sponsored_fpc")
                                if showAdvancedFees || sendFeeRail == "native_fee_juice" {
                                    Text("Native Fee Juice (Public L2)").tag("native_fee_juice")
                                }
                            }
                            .onChange(of: sendFeeRail) { _, next in
                                if next != "native_fee_juice" { allowPublicFeeJuice = false }
                            }
                            if inspected.requiresPublicHandshake {
                                Toggle("Allow public first-contact handshake for this recipient", isOn: $allowPublicHandshake)
                            }
                            if sendFeeRail == "native_fee_juice" {
                                Toggle("Acknowledge Native Fee Juice reveals my Aztec address on L2", isOn: $allowPublicFeeJuice)
                            }
                            DisclosureGroup(isExpanded: $showAdvancedFees) {
                                TextField("Max Fee (Atomic)", text: $sendMaxFeeAtomic, prompt: Text("100000"))
                                    .monospacedDigit()
                                if sendFeeRail != "native_fee_juice" {
                                    Button("Switch to Native Fee Juice (Public L2)") {
                                        sendFeeRail = "native_fee_juice"
                                    }
                                    .font(.caption)
                                }
                            } label: {
                                DisclosureLabel("Advanced fee options")
                            }
                        }
                    }
                }
                if !sendBlockers.isEmpty {
                    Section { blockerHintView(sendBlockers) }
                }
            } footer: {
                Button("Cancel") { activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(wallet.busy)
                Spacer()
                Button(wallet.busy ? "Preparing…" : "Review Transfer…") {
                    let inspected = wallet.inspectedRequest
                    let isURI = inspected?.kind == "aztec_payment_request"
                    Task {
                        await wallet.preparePrivateTransfer(
                            paymentRequestUri: isURI ? sendRawInput : nil,
                            recipient: isURI ? nil : inspected?.recipient,
                            tokenAddress: isURI ? nil : resolvedSendBareTarget?.address,
                            amountAtomic: isURI ? nil : sendBareAtomicAmount,
                            feeRail: sendFeeRail,
                            maxFeeAtomic: sendMaxFeeAtomic.trimmingCharacters(in: .whitespacesAndNewlines),
                            allowPublicHandshake: allowPublicHandshake,
                            allowPublicFeeJuice: allowPublicFeeJuice
                        )
                    }
                }
                .buttonStyle(.cloakProminent)
                .disabled(wallet.busy || !wallet.online || !canPrepareSend)
            }
        }
    }

    var bridgeSheet: some View {
        let bridgeBlockers = AztecSheetBlockers.bridge(
            hasVerifiedBridgeTokens: wallet.hasVerifiedBridgeTokens,
            isDeposit: bridgeMode == .deposit,
            amountValid: bridgeAtomicAmount != nil,
            l1RecipientValid: Self.isHex(withdrawRecipientL1, digits: 40),
            permissionlessRelayer: withdrawPermissionlessRelayer,
            pinnedCallerValid: Self.isHex(withdrawPinnedCallerL1, digits: 40)
        )
        return aztecSheet(
            title: "Ethereum ↔ Aztec Bridge",
            subtitle: "Move tokens into or out of confidential Aztec notes with deterministic recovery.",
            symbol: "arrow.left.arrow.right.circle",
            width: 540
        ) {
            Section {
                Picker("Direction", selection: $bridgeMode) {
                    ForEach(AztecBridgeMode.allCases) { mode in Text(mode.rawValue).tag(mode) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .onChange(of: bridgeMode) { _, _ in wallet.clearBridgeDrafts() }
            }

            Section(bridgeMode == .deposit ? "Deposit Details (L1 → Private Aztec)" : "Withdrawal Details (Private Aztec → L1)") {
                if !wallet.hasVerifiedBridgeTokens {
                    InlineNoticeBanner(
                        "No audited Ethereum Sepolia portal contracts are pinned for Aztec Testnet Alpha yet. Switch to Local Sandbox to test bridging locally.",
                        title: "Bridge Portals Not Yet Pinned", tone: .attention, symbol: "exclamationmark.triangle.fill"
                    )
                } else {
                    Picker("Token", selection: $bridgeTokenTag) {
                        tokenPickerOptions()
                    }
                    .onChange(of: bridgeTokenTag) { _, _ in wallet.clearBridgeDrafts() }
                    TextField("Amount", text: $bridgeAmountDecimal, prompt: Text("e.g. 40.00"))
                        .monospacedDigit()
                        .onChange(of: bridgeAmountDecimal) { _, _ in wallet.clearBridgeDrafts() }
                    if bridgeMode == .deposit {
                        CaptionNote(
                            "Your claim secret is derived deterministically and persisted before signing — "
                                + "it can always be recovered from your Cloak backup."
                        )
                    } else {
                        TextField("Ethereum Recipient", text: $withdrawRecipientL1, prompt: Text("0x… (40 hex Ethereum address)"))
                            .monospaced()
                            .onChange(of: withdrawRecipientL1) { _, _ in wallet.clearBridgeDrafts() }
                        Toggle("Private exit via permissionless relayer (Recommended)", isOn: $withdrawPermissionlessRelayer)
                            .onChange(of: withdrawPermissionlessRelayer) { _, _ in wallet.clearBridgeDrafts() }
                        if !withdrawPermissionlessRelayer {
                            TextField("Pinned L1 Caller", text: $withdrawPinnedCallerL1, prompt: Text("0x… (40 hex L1 caller)"))
                                .monospaced()
                                .onChange(of: withdrawPinnedCallerL1) { _, _ in wallet.clearBridgeDrafts() }
                        }
                    }
                }
            }

            if bridgeMode == .deposit, let dep = wallet.preparedBridgeDeposit {
                Section("Prepared Deposit (Durable)") {
                    LabeledContent("Deposit Nonce") { Text(verbatim: "#\(dep.depositNonce)").monospacedDigit() }
                    LabeledContent("Exact Approve") {
                        Text(
                            verbatim: groupedWalletAmount(
                                atomic: dep.exactErc20ApproveAmountAtomic,
                                tokenAddress: dep.tokenAddress,
                                isL1: true
                            )
                        )
                        .monospacedDigit()
                    }
                    LabeledContent(wallet.network == .sandbox ? "Sandbox Portal" : "Pinned Portal") {
                        ShieldedWalletAddress(address: dep.portalAddress, sensitive: false)
                    }
                    LabeledContent(dep.secretHashAlgorithm?.hasPrefix("poseidon2") == true ? "Poseidon2 Secret Hash" : "Offline Simulation Hash (Not Poseidon2)") {
                        ShieldedWalletAddress(address: dep.secretHashHex, sensitive: false)
                    }
                }
            } else if bridgeMode == .withdraw, let wd = wallet.preparedWithdrawal {
                Section("Withdrawal Disclosure") {
                    CaptionNote(wd.disclosure)
                }
            }
            if !bridgeBlockers.isEmpty {
                Section { blockerHintView(bridgeBlockers) }
            }
        } footer: {
            Button("Close") { activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(wallet.busy)
            Spacer()
            Button(wallet.busy ? "Preparing…" : (bridgeMode == .deposit ? "Prepare Deposit" : "Prepare Withdrawal")) {
                guard let tok = activeBridgeToken, let atomic = bridgeAtomicAmount else { return }
                Task {
                    if bridgeMode == .deposit {
                        await wallet.prepareBridgeDeposit(token: tok, amountAtomic: atomic)
                    } else {
                        await wallet.prepareWithdrawal(
                            l1Recipient: withdrawRecipientL1,
                            amountAtomic: atomic,
                            callerOnL1: withdrawPermissionlessRelayer ? nil : withdrawPinnedCallerL1
                        )
                    }
                }
            }
            .buttonStyle(.cloakProminent)
            .disabled(wallet.busy || !canSubmitBridge)
        }
    }

    func claimBridgeSheet(_ claim: AztecBalancesSnapshot.PendingBridgeClaim) -> some View {
        let isClaiming = claim.status == "claiming"
        let proverActive = wallet.balances?.proverActive == true
        return aztecSheet(
            title: isClaiming ? "Awaiting L2 Bridge Claim Finality" : "Claim Private Bridge Notes",
            subtitle: isClaiming
                ? "Finality is verified on-chain via Reconcile once the native prover broadcast confirms."
                : "Re-derives your claim secret locally and submits a private L2 claim via the native Aztec ZK prover.",
            symbol: "tray.and.arrow.down.fill",
            width: 500,
            maxHeight: 350
        ) {
            if !proverActive {
                Section {
                    InlineNoticeBanner(
                        "Install and activate the verified local Aztec proving runtime before claiming private L1→L2 bridge notes.",
                        title: "Prover Runtime Required", tone: .attention, symbol: "cpu"
                    )
                }
            } else if isClaiming {
                Section {
                    InlineNoticeBanner(
                        "This claim is in progress. Use Sync / Reconcile to mark it complete after the L2 claim transaction finalizes on-chain.",
                        title: "Verified On-Chain Finality Required", tone: .attention, symbol: "clock.badge.checkmark"
                    )
                }
            }
            Section("Deposit Summary") {
                LabeledContent("Amount") {
                    Text(verbatim: wallet.formatAmount(atomic: claim.amountAtomic, tokenAddress: claim.tokenAddress, isL1: true))
                        .monospacedDigit()
                }
                LabeledContent("Deposit Nonce") { Text(verbatim: "#\(claim.depositNonce)").monospacedDigit() }
                LabeledContent("Status") { Text(verbatim: claim.status.capitalized).foregroundStyle(.secondary) }
                LabeledContent("Secret Hash") { ShieldedWalletAddress(address: claim.secretHashHex, sensitive: false) }
            }
        } footer: {
            Button(isClaiming ? "Close" : "Cancel") { activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(wallet.busy)
            Spacer()
            if !isClaiming {
                Button(wallet.busy ? "Claiming…" : "Claim Private Notes") {
                    Task {
                        await wallet.claimBridgeDeposit(
                            claimId: claim.claimId,
                            l1Finalized: true,
                            l2MessageTreeIncluded: true,
                            finalizeL2: false
                        )
                        if wallet.lastError == nil { activeSheet = nil }
                    }
                }
                .buttonStyle(.cloakProminent)
                .disabled(wallet.busy || !proverActive || wallet.p256LocalKeyMissing)
            }
        }
    }

    var exportBackupSheet: some View {
        aztecSheet(
            title: "Export Encrypted Backup (.cloakaztec)",
            subtitle: "Encrypted with PBKDF2-HMAC-SHA512 (600,000 rounds) and ChaCha20-Poly1305.",
            symbol: "key.fill",
            maxHeight: 340
        ) {
            if wallet.activeAccountType == .ecdsaR1SecureEnclave {
                Section {
                    InlineNoticeBanner(
                        "Hardware P-256 keys stay bound to this Mac's Apple Secure Enclave and are NOT inside this backup. Restoring on another Mac opens read-only.",
                        title: "Hardware Key Not Exportable", tone: .attention, symbol: "exclamationmark.shield"
                    )
                }
            }
            if let backup = wallet.exportedBackup {
                Section("Encrypted Recovery Envelope") {
                    InlineNoticeBanner(
                        "Store this envelope and passphrase offline. Restoring locks spending until an L1 bridge scan finishes.",
                        title: "Keep Offline", tone: .attention, symbol: "lock.shield"
                    )
                    Text(verbatim: backup.envelopeBase64)
                        .font(.caption2.monospaced()).lineLimit(4).truncationMode(.middle).privacySensitive()
                    HStack {
                        ShieldedCopyButton(text: backup.envelopeBase64, sensitive: true, label: "Copy Envelope")
                        Spacer()
                        Text(verbatim: "\(backup.format) v\(backup.version)").font(.caption2).foregroundStyle(.secondary)
                    }
                }
            } else {
                let exportBlockers = AztecSheetBlockers.exportBackup(
                    passphrase: backupPassphrase,
                    confirm: backupConfirmPassphrase,
                    minLength: Self.minBackupPassphraseLength
                )
                Section("Backup Passphrase") {
                    SecureField("Passphrase (12+ characters)", text: $backupPassphrase).disabled(wallet.busy)
                    SecureField("Confirm Passphrase", text: $backupConfirmPassphrase).disabled(wallet.busy)
                    if !backupConfirmPassphrase.isEmpty && backupPassphrase != backupConfirmPassphrase {
                        Text("Passphrases do not match.").font(.caption).foregroundStyle(.red)
                    } else {
                        blockerHintView(exportBlockers)
                    }
                }
            }
        } footer: {
            Button(wallet.exportedBackup == nil ? "Cancel" : "Done") { activeSheet = nil }
                .keyboardShortcut(.cancelAction).disabled(wallet.busy)
            Spacer()
            if wallet.exportedBackup == nil {
                Button(wallet.busy ? "Encrypting…" : "Export Backup") {
                    let secretPass = backupPassphrase
                    backupPassphrase = ""
                    backupConfirmPassphrase = ""
                    Task { await wallet.exportEncryptedBackup(passphrase: secretPass) }
                }
                .buttonStyle(.cloakProminent)
                .disabled(wallet.busy || !canExportBackup)
            }
        }
    }

    private var restoreBackupSheet: some View {
        let restoreBlockers = AztecSheetBlockers.restoreBackup(
            envelope: restoreEnvelopeInput,
            passphrase: restorePassphrase,
            minLength: Self.minBackupPassphraseLength
        )
        return aztecSheet(
            title: "Restore Aztec Backup (.cloakaztec)",
            subtitle: "Restored accounts stay in reconciling state until L1 bridge gap-limit scan completes.",
            symbol: "arrow.counterclockwise.circle",
            maxHeight: 340
        ) {
            Section("Encrypted Backup (\(wallet.network.title))") {
                TextField(
                    "Base64 Envelope", text: $restoreEnvelopeInput,
                    prompt: Text("Paste base64 .cloakaztec envelope"), axis: .vertical
                )
                .lineLimit(3...5).monospaced().disabled(wallet.busy)
                SecureField("Backup Passphrase (12+ characters)", text: $restorePassphrase).disabled(wallet.busy)
                blockerHintView(restoreBlockers)
            }
        } footer: {
            Button("Cancel") { activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(wallet.busy)
            Spacer()
            Button(wallet.busy ? "Restoring…" : "Restore Account") {
                let env = restoreEnvelopeInput
                let pass = restorePassphrase
                restorePassphrase = ""
                Task {
                    await wallet.restoreEncryptedBackup(envelopeBase64: env, passphrase: pass)
                    if wallet.account != nil && wallet.lastError == nil { activeSheet = nil }
                }
            }
            .buttonStyle(.cloakProminent)
            .disabled(wallet.busy || !canRestoreBackup)
        }
    }

    @ViewBuilder
    private func quickActionButton(
        _ title: String,
        prominent: Bool = false,
        disabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        if prominent {
            Button(title, action: action).buttonStyle(.cloakProminent).disabled(disabled)
        } else {
            Button(title, action: action).disabled(disabled)
        }
    }

    @ViewBuilder
    private func tokenPickerOptions() -> some View {
        ForEach(wallet.availableTokens) { tok in
            let label = tok.name.count > 36 ? "\(tok.symbol) — \(tok.name.prefix(34))…" : "\(tok.symbol) — \(tok.name)"
            Text(verbatim: label).tag(tok.l2TokenAddress)
        }
    }

    @ViewBuilder
    private func tokenAmountFields(
        tag: Binding<String>,
        custom: Binding<String>,
        amount: Binding<String>,
        decimals: Int,
        onTokenChange: @escaping (String) -> Void,
        onFieldChange: @escaping () -> Void
    ) -> some View {
        Picker("Token", selection: tag) {
            tokenPickerOptions()
            Text("Custom token contract…").tag(Self.customTokenTag)
        }
        .disabled(wallet.busy)
        .onChange(of: tag.wrappedValue) { _, next in onTokenChange(next) }
        if tag.wrappedValue == Self.customTokenTag {
            TextField("Token Contract", text: custom, prompt: Text("0x… (64 hex)"))
                .monospaced()
                .onChange(of: custom.wrappedValue) { _, _ in onFieldChange() }
        }
        TextField(decimals == 0 ? "Amount (Units)" : "Amount", text: amount, prompt: Text("e.g. 40.00"))
            .monospacedDigit()
            .onChange(of: amount.wrappedValue) { _, _ in onFieldChange() }
    }

    private func humanActionTitle(_ raw: String) -> String {
        switch raw {
        case "private_transfer": "Private Send"
        case "bridge_claim": "Bridge Claim"
        case "bridge_withdraw": "Withdraw to Ethereum"
        default: raw.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    private func humanTxStatus(_ raw: String) -> String {
        switch raw {
        case "finalized": "Confirmed"
        case "submitted": "Confirming"
        case "persisted": "Pending"
        case "outcome_unknown": "Needs reconcile"
        default: raw.capitalized
        }
    }

    private func humanFeeRail(_ raw: String) -> String {
        switch raw {
        case "private_fpc": "Private fee (FPC)"
        case "sponsored_fpc": "Sponsored (Testnet free gas)"
        case "native_fee_juice": "Native Fee Juice (Public L2)"
        default: raw
        }
    }

    private func syncDefaultTokenTags() {
        let firstAddr = defaultToken?.l2TokenAddress ?? Self.customTokenTag
        if receiveTokenTag.isEmpty || (receiveTokenTag != Self.customTokenTag && !wallet.availableTokens.contains { $0.l2TokenAddress == receiveTokenTag }) {
            receiveTokenTag = firstAddr
        }
        if sendTokenTag.isEmpty || (sendTokenTag != Self.customTokenTag && !wallet.availableTokens.contains { $0.l2TokenAddress == sendTokenTag }) {
            sendTokenTag = firstAddr
        }
        if bridgeTokenTag.isEmpty || !wallet.availableTokens.contains(where: { $0.l2TokenAddress == bridgeTokenTag }) {
            bridgeTokenTag = firstAddr
        }
        if let tok = defaultToken { sendMaxFeeAtomic = tok.defaultMaxFeeAtomic }
    }

    private func handleSheetDismiss() {
        resetDrafts()
        wallet.clearInspectedRequest()
        wallet.clearBridgeDrafts()
        wallet.clearExportedBackup()
        if !wallet.proving { wallet.clearPendingReview() }
    }

    private func resetDrafts(includeReceive: Bool = false) {
        if includeReceive {
            receiveCustomToken = ""
            receiveAmountDecimal = ""
            receiveMemo = ""
        }
        sendRawInput = ""
        sendCustomToken = ""
        sendAmountDecimal = ""
        sendFeeRail = "private_fpc"
        sendMaxFeeAtomic = defaultToken?.defaultMaxFeeAtomic ?? "100000"
        allowPublicHandshake = false
        allowPublicFeeJuice = false
        showAdvancedFees = false
        bridgeMode = .deposit
        bridgeAmountDecimal = ""
        withdrawRecipientL1 = ""
        withdrawPermissionlessRelayer = true
        withdrawPinnedCallerL1 = ""
        backupPassphrase = ""
        backupConfirmPassphrase = ""
        restoreEnvelopeInput = ""
        restorePassphrase = ""
    }
}
