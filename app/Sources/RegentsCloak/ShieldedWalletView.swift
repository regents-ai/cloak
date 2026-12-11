import CloakChat
import CloakControl
import SwiftUI
private enum PrivateFundsRail: String, CaseIterable, Identifiable { case evm = "EVM Shielded", zcash = "Zcash (ZEC)"; var id: Self { self } }
struct ShieldedWalletView: View {
    static var isAvailable: Bool { true }
    var embeddedInSettings = true; var anonFundsTermsAccepted: Binding<Bool> = .constant(true); var anonFundsTermsAcceptedAt: Date? = nil; var onAcceptAnonFundsTerms: (() -> Void)? = nil
    @State private var rail: PrivateFundsRail = .evm
    var body: some View {
        Group {
            if !anonFundsTermsAccepted.wrappedValue {
                VStack(spacing: 0) {
                    NetworkTrafficTopStrip(title: "Private Funds Wallet")
                    ShieldedAnonFundsTermsGateView(embeddedInForm: embeddedInSettings, onAccept: { anonFundsTermsAccepted.wrappedValue = true; onAcceptAnonFundsTerms?(); ShieldedWallet.shared.setPaneVisible(true) })
                }
            } else {
                VStack(spacing: 0) {
                    HStack(spacing: 12) {
                        Picker("Private Funds Wallet Rail", selection: $rail) { ForEach(PrivateFundsRail.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.segmented).labelsHidden().frame(maxWidth: 280)
                        Spacer()
                        NetworkTrafficSigil()
                    }.padding(.horizontal, 16).padding(.vertical, 8).background(.bar)
                    Divider()
                    if rail == .zcash { ZcashWalletView() } else { WalletScreens(wallet: .shared, termsAcceptedAt: anonFundsTermsAcceptedAt).id(ShieldedWallet.shared.visit) }
                }
            }
        }
    }
}
private enum WalletTab: String, CaseIterable, Identifiable { case overview = "Overview", privacyPools = "Privacy Pools", poolAndNotes = "Pool & Notes", swap = "Swap", fundAI = "Fund AI"; var id: Self { self } }
private struct WalletScreens: View {
    private enum NoWalletSheet: String, Identifiable { case add, hardware; var id: String { rawValue } }
    let wallet: ShieldedWallet; var termsAcceptedAt: Date? = nil
    @State private var selectedTab: WalletTab = .overview; @State private var creating = false; @State private var noWalletSheet: NoWalletSheet?
    var body: some View {
        switch wallet.phase {
        case .closed, .opening:
            VStack(spacing: 12) { ProgressView(); if wallet.torPosture == .bootstrapping { Text("Starting isolated Tor circuit…").font(.callout).foregroundStyle(.secondary) } }.frame(maxWidth: .infinity, maxHeight: .infinity)
        case .noWallet where creating:
            CreateWallet(wallet: wallet) { creating = false }
        case .noWallet:
            Form {
                ShieldedNetworkSection(wallet: wallet)
                Section {
                    VStack(spacing: 16) {
                        Image(systemName: "lock.shield").font(.system(size: 34)).foregroundStyle(.tint)
                        Text("Hold and send USDC and ETH privately over Tor.").multilineTextAlignment(.center)
                        HStack(spacing: 10) { Button("Create wallet") { creating = true }.buttonStyle(.cloakProminent); Button("Add existing") { noWalletSheet = .add }.buttonStyle(.cloakPush); Button("USB Hardware…") { noWalletSheet = .hardware }.buttonStyle(.cloakPush) }.controlSize(.large)
                    }.frame(maxWidth: .infinity).padding(.vertical, 28)
                }
            }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
            .sheet(item: $noWalletSheet) { switch $0 { case .add: AddWallet(wallet: wallet); case .hardware: ShieldedWalletHardwareSheet(wallet: wallet) } }
        case .needsTestChain:
            Form {
                ShieldedNetworkSection(wallet: wallet)
                Section {
                    HStack {
                        Text("Run a chain on this Mac with test funds."); Spacer()
                        if wallet.startingTestChain { ProgressView().controlSize(.small); Text("Starting…").foregroundStyle(.secondary) } else { Button("Start") { wallet.startTestChain() }.buttonStyle(.cloakProminent).disabled(!wallet.online) }
                    }
                    ProblemText(wallet: wallet, place: .testChain)
                } footer: { ShieldedWalletOfflineNote(wallet: wallet) }
            }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        case .locked(let reason):
            Form {
                Section {
                    VStack(spacing: 14) {
                        Image(systemName: "lock.fill").font(.system(size: 32)).foregroundStyle(.tint)
                        Text("Private Funds Wallet Locked").font(.headline)
                        Text(reason).font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
                        Text("Your keys stay sealed in Keychain — no seed phrase or viewing key needed.").font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
                        if let err = wallet.lockError { Text(err).font(.caption).foregroundStyle(.red) }
                        Button(wallet.unlocking ? "Unlocking…" : "Unlock with Touch ID / Password") { wallet.unlock() }
                            .buttonStyle(.cloakProminent).controlSize(.large).disabled(wallet.unlocking)
                    }.frame(maxWidth: .infinity).padding(.vertical, 28)
                }
            }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        case .ready(let opened): WalletForm(wallet: wallet, opened: opened, termsAcceptedAt: termsAcceptedAt, selectedTab: $selectedTab)
        case .failed(let message):
            Form {
                ShieldedNetworkSection(wallet: wallet)
                Section {
                    ShieldedWalletProblemText(message: message)
                    HStack { Button("Try again") { wallet.reopen() }.buttonStyle(.cloakProminent).tip("Re-attempt opening your local encrypted vault and Tor circuit."); Spacer(); ForgetButton(wallet: wallet) }
                    ProblemText(wallet: wallet, place: .forget)
                }
            }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        }
    }
}
struct ShieldedNetworkSection: View {
    @Bindable var wallet: ShieldedWallet
    var body: some View {
        Section {
            LabeledContent("Network") {
                HStack(spacing: 8) {
                    if wallet.network == .testChain { ShieldedWalletPill.testFunds }
                    if case .noWallet = wallet.phase { if !wallet.online { TorPosturePill(posture: .offline) } else if wallet.allowDirectWithoutTor { TorPosturePill(posture: .directClearnet) } } else { TorPosturePill(posture: wallet.torPosture) }
                    Picker("Network", selection: $wallet.network) { ForEach(ShieldedWalletNetwork.userVisibleCases) { Text($0.title).tag($0) } }.pickerStyle(.menu).labelsHidden().fixedSize()
                }
            }
        }
    }
}
private struct TorPosturePill: View {
    let posture: ShieldedWallet.TorPosture
    var body: some View {
        switch posture { case .connected: EmptyView(); case .bootstrapping: ShieldedWalletPill(words: "Tor connecting…", color: .blue); case .directClearnet: ShieldedWalletPill(words: "Direct · no Tor", color: .orange); case .offline: ShieldedWalletPill(words: "Offline", color: .gray); case .failed: ShieldedWalletPill(words: "Tor failed", color: .red) }
    }
}
private struct WalletForm: View {
    private enum ActiveSheet: Identifiable {
        case action(id: UUID = UUID(), kind: ShieldedWalletAction.Kind, tokenSymbol: String?, amount: String?)
        case nodes, audit, ephemeralVaults, terms, recoveryPhrase(String)
        var id: String {
            switch self {
            case .action(let id, _, _, _): "action-\(id.uuidString)"
            case .nodes: "nodes"; case .audit: "audit"; case .ephemeralVaults: "ephemeralVaults"; case .terms: "terms"
            case .recoveryPhrase: "recoveryPhrase"
            }
        }
    }
    @Bindable var wallet: ShieldedWallet; let opened: ShieldedWalletOpened; var termsAcceptedAt: Date? = nil; @Binding var selectedTab: WalletTab
    @State private var activeSheet: ActiveSheet?
    @State private var advisoryExpanded = false; @State private var loadingPhrase = false; @State private var ephemeralVaultsError: String?
    var body: some View {
        VStack(spacing: 0) {
            SettingsSubTabBar(tabs: WalletTab.allCases, selection: $selectedTab, title: \.rawValue, showsTrafficSigil: false)
            switch selectedTab {
            case .overview: overviewForm
            case .privacyPools: ShieldedPrivacyPoolsTabView(wallet: wallet, opened: opened)
            case .poolAndNotes:
                Form {
                    ShieldedNetworkSection(wallet: wallet)
                    Section { ShieldedWalletPhase2Panel(dataSource: wallet.liveDataSource, chainId: wallet.network.chainId, onSelectBucketAmount: opened.canSend ? (wallet.network.hasRailgunPool ? { activeSheet = .action(kind: .deposit, tokenSymbol: $0, amount: $1) } : { _, _ in selectedTab = .privacyPools }) : nil) }
                }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
            case .swap:
                if !wallet.network.hasRailgunPool { baseRailgunUnavailableForm(feature: "Private swaps") }
                else if opened.canSend {
                    VStack(spacing: 0) {
                        if wallet.network != .testChain && wallet.network != .sepolia {
                            Label("Mainnet RAILGUN swap execution is gated (quote preview only) until the atomic RelayAdapt broadcaster rail ships. Use Privacy Pools v2 Relayed Withdraw for live private exits today.", systemImage: "info.circle")
                                .font(.caption).foregroundStyle(.secondary).padding(.horizontal, 16).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading).background(.bar)
                            Divider()
                        }
                        // `ShieldedWallet.executePrivateSwap` enforces Touch ID directly.
                        ShieldedPrivateSwapView(dataSource: wallet.liveDataSource, securityProfile: wallet.securityProfile, ledger: wallet.phase3Ledger, poolSnapshot: wallet.poolSnapshot, recentActivity: wallet.activitySnapshot?.entries ?? [], spendableNotes: wallet.notesSnapshot?.spendableNotes ?? [], transport: wallet.phase2TransportPosture, initialSourceChainId: wallet.network.shieldedChainId, networkHeader: AnyView(ShieldedNetworkSection(wallet: wallet)), onAuthenticateOwner: nil).id(wallet.network)
                    }
                } else { viewOnlyUnavailableForm(feature: "Private swaps") }
            case .fundAI:
                if !wallet.network.hasRailgunPool && wallet.network != .base { baseRailgunUnavailableForm(feature: "Private AI funding") }
                else if opened.canSend {
                    VStack(spacing: 0) {
                        if wallet.network == .base || wallet.network == .ethereum {
                            ShieldedPPv2CloudWorkFunderView(wallet: wallet, opened: opened).id(wallet.network)
                        } else {
                            if wallet.network != .testChain && wallet.network != .sepolia {
                                Label("Mainnet RAILGUN AI execution is gated (quote preview only) until gasless broadcasters ship. Switch to Base or Ethereum for live Privacy Pools v2 funding.", systemImage: "info.circle")
                                    .font(.caption).foregroundStyle(.secondary).padding(.horizontal, 16).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading).background(.bar)
                                Divider()
                            }
                            // `ShieldedWallet.executePrivateAIFunding` enforces Touch ID directly.
                            ShieldedFundPrivateAIView(dataSource: wallet.liveDataSource, securityProfile: wallet.securityProfile, ledger: wallet.phase3Ledger, knownPublicEOAs: Set([opened.publicAddress].compactMap { $0 }), sourceChainId: wallet.network.shieldedChainId, networkHeader: AnyView(ShieldedNetworkSection(wallet: wallet)), suggestedDestination: { await wallet.suggestedAIDestinationAddress(for: $0) }, onAuthenticateOwner: nil).id(wallet.network)
                        }
                        Divider()
                        HStack(spacing: 10) {
                            let n = wallet.ephemeralVaults.count
                            if let err = ephemeralVaultsError { Label(err, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).lineLimit(1).truncationMode(.tail).help(err) }
                            else { Text(n == 0 ? "Ephemeral vaults" : "\(n.formatted()) ephemeral \(n == 1 ? "vault" : "vaults")").font(.caption).monospacedDigit().foregroundStyle(.secondary) }
                            Spacer(); Button("Manage…") { activeSheet = .ephemeralVaults }.controlSize(.small).fixedSize()
                        }.padding(.leading, 20).padding(.trailing, 56).padding(.vertical, 10).background(.bar)
                    }.task { do { _ = try await wallet.loadEphemeralVaults(); ephemeralVaultsError = nil } catch { ephemeralVaultsError = "Couldn't read ephemeral vaults: \(error.localizedDescription)" } }
                } else { viewOnlyUnavailableForm(feature: "Private AI funding") }
            }
        }
        .onChange(of: wallet.pendingPrivateFund, initial: true) { _, req in
            guard let req else { return }
            if Date().timeIntervalSince(req.createdAt) > 120 { wallet.pendingPrivateFund = nil; return }
            wallet.pendingShieldDeposit = nil; wallet.network = req.network; selectedTab = .fundAI
        }
        .onChange(of: wallet.pendingShieldDeposit, initial: true) { _, req in
            guard let req else { return }
            wallet.pendingPrivateFund = nil; wallet.network = req.network
            if req.rail == .privacyPoolsV2 { selectedTab = .privacyPools }
            else { wallet.pendingShieldDeposit = nil; selectedTab = .overview; activeSheet = .action(kind: .deposit, tokenSymbol: req.symbol, amount: req.amount) }
        }
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .action(_, let kind, let tokenSymbol, let amount): ShieldedWalletActionSheet(wallet: wallet, opened: opened, kind: kind, initialTokenSymbol: tokenSymbol, initialAmount: amount)
            case .nodes: PrivacyNodesSheet(wallet: wallet)
            case .audit: ShieldedPrivacyAuditSheet(wallet: wallet)
            case .terms:
                ShieldedAnonFundsTermsGateView(readOnly: true, acceptedAt: termsAcceptedAt, onClose: { activeSheet = nil })
                    .frame(minWidth: 320, idealWidth: 600, minHeight: 360, idealHeight: 520)
                    .dismissOnSheetRequest { activeSheet = nil }
            case .ephemeralVaults: EphemeralVaultsSheet(wallet: wallet) { activeSheet = nil }
            case .recoveryPhrase(let phrase):
                let words = phrase.split(whereSeparator: \.isWhitespace).map(String.init)
                ActionSheetChrome(title: "Recovery phrase", width: 480, minWidth: 320, onDismissRequest: { ShieldedWalletClipboard.shared.clearNowIfOwned(); activeSheet = nil }) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 12) {
                            if words.isEmpty {
                                ShieldedWalletProblemText(message: "Recovery phrase could not be loaded. Unlock your wallet and try again.")
                            } else {
                                PhraseGrid(words: words)
                            }
                            Text("Copied secrets clear automatically after 30 seconds, or immediately when you close this window or sleep your Mac.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }.padding(20)
                    }.frame(maxHeight: 440)
                } footer: {
                    ShieldedCopyButton(text: phrase, sensitive: true, label: "Copy phrase").disabled(words.isEmpty).fixedSize()
                    Spacer()
                    Button("Done") { ShieldedWalletClipboard.shared.clearNowIfOwned(); activeSheet = nil }.keyboardShortcut(.defaultAction).fixedSize()
                }.onDisappear { ShieldedWalletClipboard.shared.clearNowIfOwned() }
            }
        }
    }
    private var overviewForm: some View {
        Form {
            ShieldedNetworkSection(wallet: wallet)
            Section {
                ShieldedVaultHeroCard(wallet: wallet, opened: opened, onAction: { activeSheet = .action(kind: $0, tokenSymbol: nil, amount: nil) }, onOpenPrivacyPools: { selectedTab = .privacyPools }, onVerifyPrivacy: { activeSheet = .audit })
                SyncRow(wallet: wallet); ProblemText(wallet: wallet, place: .sync)
                if wallet.network == .testChain, opened.canSend {
                    HStack { Button("Test funds") { wallet.addTestFunds() }.disabled(!wallet.online); if wallet.faucets > 0 { ProgressView().controlSize(.small) } }
                    ProblemText(wallet: wallet, place: .testFunds)
                }
            } footer: { ShieldedWalletOfflineNote(wallet: wallet) }
            Section { ShieldedBn254AdvisoryRow(advisory: wallet.bn254Advisory, isExpanded: $advisoryExpanded) }
            if opened.canSend, let snap = wallet.snapshot, !snap.publicTokens.isEmpty {
                Section("Public Balances") {
                    ForEach(snap.publicTokens, id: \.token) { t in
                        let a = ShieldedAmount(units: t.amount, decimals: t.decimals, symbol: t.symbol)
                        LabeledContent(t.symbol) { Text(a.formatted).monospacedDigit().tip(a.isSubMicroDust ? "\(a.entry) \(a.symbol)" : "") }
                    }
                }
            }
            if opened.canSend { FundedWorkCloudWalletsSection() }
            PrivacyAndNodesSection(wallet: wallet, opened: opened, onConfigureNodes: { activeSheet = .nodes })
            Section("Addresses") {
                LabeledContent("Private address") { ShieldedWalletAddress(address: opened.privateAddress, copyLabel: "Copy private address") }
                if let stealth = wallet.stealthAddressInfo { LabeledContent("Stealth address") { ShieldedWalletAddress(address: stealth.stealthMetaAddressUri, copyLabel: "Copy stealth address") } }
                if let addr = opened.publicAddress { LabeledContent("Public address") { ShieldedWalletAddress(address: addr, copyLabel: "Copy public address") } }
            }
            Section {
                if termsAcceptedAt != nil { Button("Cloak Private Funds Wallet Beta Terms…") { activeSheet = .terms } }
                if opened.canSend {
                    HStack(spacing: 8) {
                        Button(loadingPhrase ? "Waiting for Touch ID…" : "Recovery phrase") {
                            loadingPhrase = true
                            Task {
                                let loaded = await wallet.recoveryPhrase()
                                loadingPhrase = false
                                if let loaded { activeSheet = .recoveryPhrase(loaded) }
                            }
                        }.disabled(loadingPhrase)
                        if loadingPhrase { ProgressView().controlSize(.small) }
                    }
                    ProblemText(wallet: wallet, place: .recoveryPhrase)
                }
            }
            Section { ForgetButton(wallet: wallet); ProblemText(wallet: wallet, place: .forget) }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).task(id: opened.walletID) { await CloakFundedWalletsStore.shared.ensureLocalPersonaAddressesLoaded(); await wallet.loadHardeningMetadataQuietly() }
    }
    private func viewOnlyUnavailableForm(feature: String) -> some View {
        Form {
            ShieldedNetworkSection(wallet: wallet)
            Section { VStack(alignment: .leading, spacing: 8) { Label("View-only wallet", systemImage: "eye").font(.headline); Text("\(feature) require spending keys. Add a wallet with a recovery phrase to sign transactions.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }.padding(.vertical, 6) }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
    }
    private func baseRailgunUnavailableForm(feature: String) -> some View {
        Form {
            ShieldedNetworkSection(wallet: wallet)
            Section {
                VStack(alignment: .leading, spacing: 10) {
                    Label("\(feature) use RAILGUN", systemImage: "arrow.triangle.branch").font(.headline)
                    Text("RAILGUN has no native pool on Base. Use Privacy Pools v2 on Base, or switch to Ethereum, Arbitrum, or Polygon.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 10) { Button("Open Privacy Pools v2") { selectedTab = .privacyPools }.buttonStyle(.cloakProminent); Button("Switch to Ethereum") { wallet.network = .ethereum } }
                }.padding(.vertical, 6)
            }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
    }
}
private struct ShieldedBn254AdvisoryRow: View {
    let advisory: ShieldedBn254Advisory; @Binding var isExpanded: Bool
    var body: some View {
        DisclosureGroup(isExpanded: $isExpanded) {
            VStack(alignment: .leading, spacing: 6) {
                Text(advisory.summary).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Text(advisory.guidance).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Text("Migration: \(advisory.migrationStatus)").font(.caption2).foregroundStyle(.tertiary).fixedSize(horizontal: false, vertical: true)
            }.padding(.top, 4)
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) { Text(advisory.title).font(.callout.weight(.medium)); Text("Dec 6, 2026 EF warning · keep shielded balances modest").font(.caption).foregroundStyle(.secondary) }
            }
        }
    }
}
private struct PrivacyAndNodesSection: View {
    @Bindable var wallet: ShieldedWallet; let opened: ShieldedWalletOpened; let onConfigureNodes: () -> Void; @State private var confirmDisableTor = false
    var body: some View {
        let status = wallet.artifactStatus ?? opened.artifacts
        let useTorBinding = Binding(get: { !wallet.allowDirectWithoutTor }, set: { enableTor in if enableTor { wallet.allowDirectWithoutTor = false } else { confirmDisableTor = true } })
        Section {
            LabeledContent("Proof of Innocence") {
                HStack(spacing: 6) {
                    Text(opened.poiPosture == "local-merkle-poi" ? "Local Merkle POI" : (opened.poiPosture == "privacy-pools-asp-only" ? "Privacy Pools v2 ASP" : ((opened.poiPosture == "test-chain-no-poi" || opened.poiPosture == "disabled-testchain") ? "Test chain (no POI)" : opened.poiPosture))).foregroundStyle(.secondary)
                    InfoButton("Proof of Innocence", note: "Kohaku syncs PPOI Merkle leaves by range (zero blinded-commitment queries). Spend proofs are submitted over an isolated Tor circuit.")
                }
            }
            if wallet.network.hasRailgunPool {
                LabeledContent("Circuit artifacts") {
                    HStack(spacing: 8) {
                        if wallet.prewarming { ProgressView().controlSize(.small); Text(wallet.artifactProgress.map { "\($0.circuit) (\($0.done)/\($0.total))" } ?? "Pre-warming…").font(.caption).monospacedDigit().foregroundStyle(.secondary) }
                        else if status.ready { Text("Ready").foregroundStyle(.secondary) }
                        else { Text("\(status.cachedCircuits.count)/\(status.cachedCircuits.count + status.missingCircuits.count) cached").monospacedDigit().foregroundStyle(.secondary); Button("Pre-warm") { wallet.prewarmArtifacts() }.controlSize(.small).disabled(!wallet.online) }
                    }
                }
                if !status.ready || wallet.prewarming {
                    DownloadSourceLink(url: URL(string: "https://github.com/kassandraoftroy/kohaku-artifacts/tree/98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d/artifacts")!)
                }
                ProblemText(wallet: wallet, place: .artifacts)
            }
            LabeledContent("RPC quorum") { HStack(spacing: 8) { Text(opened.rpcQuorumCount >= 2 ? "\(opened.rpcQuorumCount) RPCs" : "Single RPC").monospacedDigit().foregroundStyle(.secondary); Button("Configure…", action: onConfigureNodes).controlSize(.small) } }
            if wallet.online && !wallet.isTorLocked {
                Toggle("Use Tor for Cloak Private Funds Wallet", isOn: useTorBinding)
                    .alert("Disable Tor for Cloak Private Funds Wallet?", isPresented: $confirmDisableTor) { Button("Disable Tor", role: .destructive) { wallet.allowDirectWithoutTor = true }; Button("Keep Tor On", role: .cancel) {} } message: { Text("Direct clearnet exposes your IP address to RPC and pool endpoints. Only disable Tor for troubleshooting.") }
            }
        } header: { Text("Privacy & Nodes") } footer: {
            Text(wallet.isTorLocked ? "Tor is locked on by your Anon only profile." : ((wallet.allowDirectWithoutTor && wallet.online) ? "Tor is off — direct clearnet exposes your IP address. Turn Tor back on to protect privacy." : "Traffic routes through Tor by default."))
        }
    }
}
private struct EphemeralVaultsSheet: View {
    let wallet: ShieldedWallet; let onClose: () -> Void
    @State private var isSweeping = false
    var body: some View {
        ActionSheetChrome(title: "Ephemeral vaults", width: 580, minWidth: 340, height: 480, onDismissRequest: { if !isSweeping { onClose() } }) {
            ScrollView { ShieldedEphemeralVaultsRecoveryView(wallet: wallet, isSweeping: $isSweeping).padding(20) }
        } footer: {
            if isSweeping {
                ProgressView().controlSize(.small)
                Text("Re-shielding…").font(.caption).foregroundStyle(.secondary).fixedSize()
            }
            Spacer()
            Button("Done") { onClose() }.keyboardShortcut(.defaultAction).disabled(isSweeping).fixedSize()
        }.modalEditingGuard(isSweeping)
    }
}
private struct PrivacyNodesSheet: View {
    private struct Snapshot: Equatable {
        let rpcs, broadcasterURL, broadcasterAddress, fallbacks, contract7702, builderRPC: String
        let requirePrewarmed: Bool
    }
    @Bindable var wallet: ShieldedWallet; @Environment(\.dismiss) private var dismiss
    @State private var rpcsText = ""; @State private var broadcasterURL = ""; @State private var broadcasterAddress = ""; @State private var fallbackBroadcastersText = ""; @State private var contract7702 = ""; @State private var builderRPC = ""; @State private var requirePrewarmed = false; @State private var show7702 = false
    @State private var initialSnapshot: Snapshot?; @State private var validationError: String?

    private var currentSnapshot: Snapshot {
        Snapshot(rpcs: rpcsText, broadcasterURL: broadcasterURL, broadcasterAddress: broadcasterAddress, fallbacks: fallbackBroadcastersText, contract7702: contract7702, builderRPC: builderRPC, requirePrewarmed: requirePrewarmed)
    }
    private var isDirty: Bool { initialSnapshot.map { $0 != currentSnapshot } ?? false }

    var body: some View {
        let isTestChain = wallet.network == .testChain
        FundActionSheet(title: "Privacy & Node Endpoints", primaryTitle: "Save", width: 540, minWidth: 340, minHeight: 440, height: 600, onCancel: { dismiss() }, onPrimary: save) {
            if let validationError { Section { ShieldedWalletProblemText(message: validationError) } }
            Section {
                TextEditor(text: $rpcsText).font(.system(.caption, design: .monospaced)).frame(minHeight: 64)
                Toggle(isOn: $requirePrewarmed) {
                    Text("Require pre-warmed circuits before proving").fixedSize(horizontal: false, vertical: true)
                }
            } header: { Text("\(wallet.network.title) HTTPS RPCs (one per line)") } footer: { Text("Configure 2 or more independent HTTPS RPCs to require quorum agreement on critical chain reads. Leave empty to use the default endpoint.") }
            Section {
                TextField("Broadcaster HTTPS URL", text: $broadcasterURL, prompt: Text("https://…")).monospaced().disabled(isTestChain)
                TextField("Broadcaster 0zk address", text: $broadcasterAddress, prompt: Text("0zk…")).monospaced().disabled(isTestChain)
                if isTestChain {
                    Text("Local Test Chain manages its own local broadcaster automatically.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: "Fallback broadcasters (optional · https://url | 0zk… per line)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    TextEditor(text: $fallbackBroadcastersText).font(.system(.caption, design: .monospaced)).frame(minHeight: 52)
                }
            } header: { Text("Pinned Public Broadcaster & Failover") } footer: { Text("Only the primary and fallback broadcaster URLs you pin are allowlisted in the Tor tunnel. On network failure, Cloak checks on-chain nullifiers before automatically failing over with shared-nullifier mutual exclusion.") }
            Section {
                DisclosureGroup("Sponsored EIP-7702 (Experimental)", isExpanded: $show7702) {
                    TextField("RelayAdapt7702 contract", text: $contract7702, prompt: Text("0x…")).monospaced()
                    TextField("Builder RPC HTTPS URL", text: $builderRPC, prompt: Text("https://…")).monospaced()
                }
            }
        }
        .modalEditingGuard(isDirty)
        .onChange(of: currentSnapshot) { validationError = nil }
        .onAppear {
            let snap = Snapshot(
                rpcs: wallet.customRPCsText,
                broadcasterURL: wallet.configuredBroadcasterURL,
                broadcasterAddress: wallet.configuredBroadcasterAddress,
                fallbacks: wallet.configuredFallbackBroadcastersText,
                contract7702: wallet.configured7702Contract,
                builderRPC: wallet.configured7702BuilderRPC,
                requirePrewarmed: wallet.requirePrewarmedArtifacts
            )
            rpcsText = snap.rpcs; broadcasterURL = snap.broadcasterURL; broadcasterAddress = snap.broadcasterAddress
            fallbackBroadcastersText = snap.fallbacks; contract7702 = snap.contract7702; builderRPC = snap.builderRPC
            requirePrewarmed = snap.requirePrewarmed; show7702 = !snap.contract7702.isEmpty || !snap.builderRPC.isEmpty
            initialSnapshot = snap
        }
    }

    private static func isValidHTTPSURL(_ raw: String, allowLocalTestHTTP: Bool = false) -> Bool {
        guard raw.count <= 512, let c = URLComponents(string: raw), let scheme = c.scheme?.lowercased(), let host = c.host, !host.isEmpty else { return false }
        return scheme == "https" || (allowLocalTestHTTP && scheme == "http" && host == "127.0.0.1")
    }

    private static func isValid0zkAddress(_ raw: String) -> Bool {
        raw.hasPrefix("0zk") && raw.count >= 12 && raw.count <= 512 && !raw.contains(where: \.isWhitespace)
    }

    private func save() {
        validationError = nil
        let isTestChain = wallet.network == .testChain
        guard rpcsText.count <= 8192 else { validationError = "Custom RPC list is too long (maximum 8,192 characters)."; return }
        for raw in rpcsText.components(separatedBy: CharacterSet.newlines.union(CharacterSet(charactersIn: ","))) {
            let entry = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !entry.isEmpty else { continue }
            guard Self.isValidHTTPSURL(entry) else {
                validationError = "Invalid RPC URL “\(entry.prefix(60))”. Enter full https:// endpoints, one per line."
                return
            }
        }
        let bURL = broadcasterURL.trimmingCharacters(in: .whitespacesAndNewlines)
        let bAddr = broadcasterAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        if !isTestChain {
            if bURL.isEmpty != bAddr.isEmpty {
                validationError = "Enter both a Broadcaster HTTPS URL and its 0zk address, or leave both empty."; return
            }
            if !bURL.isEmpty {
                guard Self.isValidHTTPSURL(bURL) else { validationError = "Broadcaster URL must be a valid https:// URL (max 512 characters)."; return }
                guard Self.isValid0zkAddress(bAddr) else { validationError = "Broadcaster address must be a valid 0zk… address."; return }
            }
        }
        guard fallbackBroadcastersText.count <= 8192 else { validationError = "Fallback broadcasters list is too long (maximum 8,192 characters)."; return }
        for (idx, raw) in fallbackBroadcastersText.components(separatedBy: .newlines).enumerated() {
            let line = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !line.isEmpty else { continue }
            let parts = line.split(separator: "|", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            guard parts.count == 2, Self.isValidHTTPSURL(parts[0], allowLocalTestHTTP: isTestChain), Self.isValid0zkAddress(parts[1]) else {
                validationError = "Invalid fallback broadcaster on line \(idx + 1). Use: https://url | 0zk…"
                return
            }
        }
        let rawContract = contract7702.trimmingCharacters(in: .whitespacesAndNewlines)
        var normalizedContract = ""
        if !rawContract.isEmpty {
            switch ShieldedEIP55.validate(rawContract) {
            case .valid(let checksummed): normalizedContract = checksummed
            case .invalidChecksum: validationError = ShieldedWalletProblem.invalidChecksum.message; return
            case .invalidFormat: validationError = "RelayAdapt7702 contract must be a valid 0x Ethereum address."; return
            }
        }
        let bRPC = builderRPC.trimmingCharacters(in: .whitespacesAndNewlines)
        if !bRPC.isEmpty && !Self.isValidHTTPSURL(bRPC) {
            validationError = "Builder RPC must be a valid https:// URL (max 512 characters)."; return
        }
        wallet.updatePrivacyNodes(
            customRPCs: rpcsText,
            broadcasterURL: isTestChain ? nil : bURL,
            broadcasterAddress: isTestChain ? nil : bAddr,
            fallbackBroadcasters: fallbackBroadcastersText,
            contract7702: normalizedContract,
            builderRPC: bRPC,
            requirePrewarmed: requirePrewarmed
        )
        dismiss()
    }
}
private struct PrivateRow: View {
    let token: ShieldedWalletSnapshot.Private
    var body: some View {
        HStack(spacing: 8) {
            Text(ShieldedAmount(units: token.available, decimals: token.decimals, symbol: token.symbol).formatted).monospacedDigit().privacySensitive(); Spacer()
            if !token.pending.isZero {
                Text(ShieldedAmount(units: token.pending, decimals: token.decimals, symbol: token.symbol).formatted).monospacedDigit().foregroundStyle(.secondary).privacySensitive()
                ShieldedWalletPill(words: "Pending", color: .orange); InfoButton("Pending", note: "New funds wait for an innocence check before they can be spent.")
            }
        }
    }
}
private struct ShieldedVaultHeroCard: View {
    let wallet: ShieldedWallet; let opened: ShieldedWalletOpened; let onAction: (ShieldedWalletAction.Kind) -> Void; let onOpenPrivacyPools: () -> Void; let onVerifyPrivacy: () -> Void
    var body: some View {
        let artifactReady = (wallet.artifactStatus ?? opened.artifacts).ready
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Label(wallet.network.hasRailgunPool ? "Shielded Pool" : "Base Shielded Account", systemImage: "lock.shield.fill").font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                if !opened.canSend { ShieldedWalletPill(words: "View only", color: .gray) }; Spacer(); Button("Privacy Audit…", action: onVerifyPrivacy).controlSize(.small).buttonStyle(.cloakPush)
            }
            if !wallet.network.hasRailgunPool {
                Text("RAILGUN has no native pool on Base. Use Privacy Pools v2 for shielded Base ETH and USDC (ppUSDC) over per-tx Tor circuits.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Button { onOpenPrivacyPools() } label: { Label("Open Privacy Pools v2", systemImage: "shield.lefthalf.filled") }.buttonStyle(.cloakProminent).controlSize(.large)
            } else {
                if let snap = wallet.snapshot, let primary = snap.privateTokens.first {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(ShieldedAmount(units: primary.available, decimals: primary.decimals, symbol: primary.symbol).formatted).font(.system(size: 30, weight: .semibold, design: .rounded)).monospacedDigit().privacySensitive()
                        if !primary.pending.isZero {
                            HStack(spacing: 6) { Text(ShieldedAmount(units: primary.pending, decimals: primary.decimals, symbol: primary.symbol).formatted).font(.callout).monospacedDigit().foregroundStyle(.secondary).privacySensitive(); ShieldedWalletPill(words: "Pending POI", color: .orange); InfoButton("Pending", note: "New funds wait for an innocence check before they can be spent.") }
                        }
                        let rest = Array(snap.privateTokens.dropFirst()); if !rest.isEmpty { VStack(alignment: .leading, spacing: 4) { ForEach(rest, id: \.token) { PrivateRow(token: $0).font(.callout.weight(.medium)) } }.padding(.top, 2) }
                    }
                } else { Text("Sync to reveal private balances.").font(.title3.weight(.medium)).foregroundStyle(.secondary).padding(.vertical, 4) }
                if opened.canSend {
                    HStack(spacing: 10) {
                        if wallet.snapshot != nil { Button { onAction(.deposit) } label: { Label("Deposit", systemImage: "arrow.down.circle.fill") }.buttonStyle(.cloakProminent) } else { Button { onAction(.deposit) } label: { Label("Deposit", systemImage: "arrow.down.circle.fill") }.buttonStyle(.cloakPush) }
                        Button { onAction(.send) } label: { Label("Send", systemImage: "paperplane.fill") }.buttonStyle(.cloakPush)
                        Button { onAction(.withdraw) } label: { Label("Withdraw", systemImage: "arrow.up.circle") }.buttonStyle(.cloakPush); Spacer()
                    }.controlSize(.large).disabled(!wallet.online)
                }
            }
            if (!artifactReady && wallet.network.hasRailgunPool) || wallet.custodyMetadata != nil {
                HStack(spacing: 6) {
                    if !artifactReady && wallet.network.hasRailgunPool { ShieldedWalletPill(words: "Artifacts pending", color: .secondary) }
                    if let hw = wallet.custodyMetadata { ShieldedWalletPill(words: hw.badgeLabel, color: .blue).tip(ShieldedHardwareDisclosure.summary) }; Spacer()
                }.padding(.top, 2)
            }
        }.padding(.vertical, 6)
    }
}
private struct SyncRow: View {
    let wallet: ShieldedWallet
    private var hasPausedCheckpoint: Bool { guard wallet.syncedCheckpointBlock > 0 else { return false }; guard let snap = wallet.snapshot, !snap.privateTokens.isEmpty else { return true }; return wallet.syncedCheckpointBlock > snap.block }
    var body: some View {
        HStack(spacing: 8) {
            TimelineView(.everyMinute) { _ in Text(status).monospacedDigit().foregroundStyle(.secondary) }; Spacer()
            if wallet.syncs > 0 { ProgressView().controlSize(.small); Button("Cancel") { wallet.endSession(); wallet.reopen() } }
            if wallet.snapshot == nil && wallet.syncs == 0 { Button(hasPausedCheckpoint ? "Resume" : "Sync") { wallet.sync() }.buttonStyle(.cloakProminent).disabled(!wallet.online) }
            else { Button(hasPausedCheckpoint ? "Resume" : "Sync") { wallet.sync() }.disabled(!wallet.online || wallet.syncs > 0) }
        }
    }
    private var status: String {
        if wallet.syncs > 0 { return wallet.syncProgress.map { "Block \($0.block.formatted()) of \($0.target.formatted())" } ?? "Syncing…" }
        if hasPausedCheckpoint { let b = "Paused at block \(wallet.syncedCheckpointBlock.formatted())"; return wallet.savedAt.map { "\(b) · \($0.formatted(.relative(presentation: .named)))" } ?? b }
        guard let snap = wallet.snapshot else { return "Not synced yet" }
        let block = "Block \(snap.block.formatted())"; return wallet.savedAt.map { "\(block) · \($0.formatted(.relative(presentation: .named)))" } ?? block
    }
}
private struct ForgetButton: View {
    let wallet: ShieldedWallet; @State private var asking = false
    var body: some View {
        Button(role: .destructive) { asking = true } label: { Text("Forget wallet").foregroundStyle(.red) }
            .alert("Forget this wallet?", isPresented: $asking) { Button("Forget wallet", role: .destructive) { wallet.forget() }; Button("Cancel", role: .cancel) {} } message: { Text("You’ll need its recovery phrase or viewing key to add it again.") }
    }
}
private struct CreateWallet: View {
    let wallet: ShieldedWallet; let finish: () -> Void
    @State private var phrase: String?; @State private var revealed = false; @State private var problem: String?; @State private var saved = false; @State private var attempt = 0
    var body: some View {
        Form {
            Section("Recovery phrase") {
                if let phrase {
                    if revealed {
                        PhraseGrid(words: phrase.split(whereSeparator: \.isWhitespace).map(String.init))
                        HStack(alignment: .top) { Text("Write these 12 words down. Anyone who has them can spend from this wallet, and nothing can recover them.").fixedSize(horizontal: false, vertical: true); Spacer(); ShieldedCopyButton(text: phrase, sensitive: true, label: "Copy") }
                        Toggle("I saved them", isOn: $saved).toggleStyle(.checkbox)
                    } else {
                        VStack(alignment: .leading, spacing: 10) { Text("Your 12-word recovery phrase is hidden until you reveal it. Make sure nobody can see your screen.").foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true); Button("Reveal recovery phrase") { revealed = true }.buttonStyle(.cloakProminent) }.padding(.vertical, 6)
                    }
                } else if problem == nil { ProgressView().frame(maxWidth: .infinity) }
                if let problem { ShieldedWalletProblemText(message: problem); if phrase == nil { Button("Try again") { attempt += 1 } } }
            }
            Section {
                HStack {
                    Spacer(); Button("Cancel") { ShieldedWalletClipboard.shared.clearNowIfOwned(); finish() }.keyboardShortcut(.cancelAction)
                    Button("Continue") { guard let phrase else { return }; do { try wallet.create(phrase: phrase); ShieldedWalletClipboard.shared.clearNowIfOwned(); finish() } catch { problem = ShieldedWallet.message(for: error) } }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(phrase == nil || !revealed || !saved)
                }
            }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).task(id: attempt) { problem = nil; do { phrase = try await wallet.newPhrase() } catch { problem = ShieldedWallet.message(for: error) } }
    }
}
private struct AddWallet: View {
    let wallet: ShieldedWallet; @Environment(\.dismiss) private var dismiss
    @State private var kind = Kind.phrase; @State private var secret = ""; @State private var problem: String?; @State private var adding = false
    private enum Kind { case phrase, viewingKey }
    var body: some View {
        ActionSheetChrome(title: "Add wallet", width: 440, minWidth: 320, onDismissRequest: { if !adding { dismiss() } }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Picker("Kind", selection: $kind) { Text("Phrase").tag(Kind.phrase); Text("Viewing key").tag(Kind.viewingKey) }.pickerStyle(.segmented).labelsHidden().disabled(adding)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(kind == .phrase ? "12-word recovery phrase" : "Viewing key (read-only)").font(.caption).foregroundStyle(.secondary)
                        SecureField("", text: $secret, prompt: Text(kind == .phrase ? "word1 word2 …" : "0zk…"))
                            .labelsHidden().textFieldStyle(.roundedBorder)
                            .font(kind == .viewingKey ? .system(.body, design: .monospaced) : .body)
                            .privacySensitive().disabled(adding)
                            .accessibilityLabel(kind == .phrase ? "12-word recovery phrase" : "Viewing key")
                    }
                    if let problem { ShieldedWalletProblemText(message: problem) }
                }.padding(20)
            }.frame(maxHeight: 380)
        } footer: {
            if adding { ProgressView().controlSize(.small) }; Spacer()
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(adding).fixedSize()
            Button("Add", action: add).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
                .disabled(secret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || adding).fixedSize()
        }.modalEditingGuard(adding).onChange(of: kind) { secret = ""; problem = nil }
    }
    private func add() {
        let entry: ShieldedWalletSecret = kind == .phrase ? .phrase(secret.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ")) : .viewingKey(secret.trimmingCharacters(in: .whitespacesAndNewlines))
        problem = nil; adding = true; Task { defer { adding = false }; do { try await wallet.add(entry); dismiss() } catch { problem = ShieldedWallet.message(for: error) } }
    }
}
private struct PhraseGrid: View {
    let words: [String]
    @ScaledMetric(relativeTo: .body) private var indexWidth: CGFloat = 22
    var body: some View {
        if words.isEmpty {
            Text("No recovery phrase words available.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        } else {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 120), spacing: 12)], alignment: .leading, spacing: 10) {
                ForEach(Array(words.enumerated()), id: \.offset) { i, word in
                    HStack(spacing: 6) {
                        Text("\(i + 1)").monospacedDigit().foregroundStyle(.secondary).frame(minWidth: indexWidth, alignment: .trailing)
                        Text(word).monospaced().lineLimit(1).minimumScaleFactor(0.85)
                    }
                }
            }.privacySensitive().padding(.vertical, 6)
        }
    }
}
private struct ProblemText: View { let wallet: ShieldedWallet; let place: ShieldedWallet.Place; var body: some View { if let p = wallet.problem, p.place == place { ShieldedWalletProblemText(message: p.message) } } }
struct ShieldedWalletOfflineNote: View { let wallet: ShieldedWallet; var body: some View { if !wallet.online { Text("Local only blocks all network access. Choose Anon only (Tor) or All modes in Settings to sync.").fixedSize(horizontal: false, vertical: true) } } }
struct ShieldedWalletProblemText: View {
    let message: String; @State private var showDetails = false
    private var isLong: Bool { message.count > 140 || message.contains("\n") }
    private var summaryLine: String { let first = message.split(whereSeparator: \.isNewline).first.map(String.init) ?? message; return first.count <= 140 ? first : String(first.prefix(137)).trimmingCharacters(in: .whitespacesAndNewlines) + "…" }
    var body: some View {
        if isLong {
            VStack(alignment: .leading, spacing: 6) {
                Label(summaryLine, systemImage: "exclamationmark.circle.fill").font(.callout).foregroundStyle(.red).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                DisclosureGroup("Technical details", isExpanded: $showDetails) {
                    VStack(alignment: .leading, spacing: 6) {
                        ScrollView { Text(message).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }.frame(maxHeight: 110)
                        HStack { Spacer(); ShieldedCopyButton(text: message, sensitive: false, label: "Copy details") }
                    }.padding(8).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                }.font(.caption).foregroundStyle(.secondary)
            }
        } else { Label(message, systemImage: "exclamationmark.circle.fill").font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
    }
}
struct ShieldedWalletPill: View {
    let words: String; let color: Color; var flexible = false; @Environment(\.colorScheme) private var scheme
    static var testFunds: Self { Self(words: "Test funds", color: .purple) }
    private var ink: Color { (color == .secondary || color == .gray) ? .secondary : (scheme == .dark ? color.mix(with: .white, by: 0.25) : color.mix(with: .black, by: 0.38)) }
    var body: some View { Text(words).font(.caption2.weight(.semibold)).lineLimit(1).truncationMode(.tail).foregroundStyle(ink).padding(.horizontal, 7).padding(.vertical, 2).background(color.opacity(scheme == .dark ? 0.22 : 0.14), in: Capsule()).fixedSize(horizontal: !flexible, vertical: true).help(words) }
}
struct ShieldedCopyButton: View {
    let text: String; var sensitive = false; var label: String? = nil; var accessibilityCopyLabel: String? = nil; @State private var copied = false
    var body: some View {
        Button { ShieldedWalletClipboard.shared.copy(text, sensitive: sensitive); copied = true; Task { try? await Task.sleep(for: .seconds(2)); copied = false } } label: {
            if let label { Label(copied ? (sensitive ? "Copied · 30s" : "Copied") : label, systemImage: copied ? "checkmark" : "doc.on.doc") } else { Image(systemName: copied ? "checkmark" : "doc.on.doc") }
        }.controlSize(.small).accessibilityLabel(accessibilityCopyLabel ?? label ?? "Copy").help(sensitive ? "Copy (this Mac only · clears automatically after 30s)" : "Copy (this Mac only)")
    }
}
struct ShieldedWalletAddress: View {
    let address: String; var sensitive = true; var wrappedFull = false; var copyLabel: String? = nil
    var body: some View {
        if wrappedFull {
            HStack(alignment: .top, spacing: 6) { Text(address).font(.caption.monospaced()).textSelection(.enabled).multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true).privacySensitive(sensitive); ShieldedCopyButton(text: address, sensitive: sensitive, accessibilityCopyLabel: copyLabel).buttonStyle(.borderless) }
        } else {
            HStack(spacing: 4) { Text(Self.short(address)).monospaced().lineLimit(1).tip(address).privacySensitive(sensitive); ShieldedCopyButton(text: address, sensitive: sensitive, accessibilityCopyLabel: copyLabel).buttonStyle(.borderless) }
        }
    }
    static func short(_ v: String) -> String {
        let pre = v.hasPrefix("st:") ? (v.range(of: ":0x").map { String(v[..<$0.upperBound]) } ?? "") : (v.hasPrefix("0zk") ? "0zk" : (v.hasPrefix("0x") ? "0x" : ""))
        let rest = v.dropFirst(pre.count); return rest.count > 8 ? "\(pre)\(rest.prefix(4))..\(rest.suffix(4))" : v
    }
}
