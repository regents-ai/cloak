import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import Foundation
import LocalAuthentication
import Observation
import SwiftUI

struct CloakFundedSourceWallet: Identifiable, Equatable, Sendable {
    enum SourceKind: String, Sendable { case taskmarket, darkbloom, venice, surplus, openGradient }
    let id: String; let kind: SourceKind; let category, label: String; let address: String?; let stableMicroUsd: UInt64; let nativeWei: String
    var hasNonZeroNativeWei: Bool {
        let clean = nativeWei.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, clean.allSatisfy(\.isASCII), clean.allSatisfy(\.isNumber) else { return false }
        return clean.contains { $0 != "0" }
    }
    var hasNonZeroBalance: Bool { stableMicroUsd > 0 || hasNonZeroNativeWei }
    var hasBaseEthGas: Bool { hasNonZeroNativeWei && (Double(nativeWei.trimmingCharacters(in: .whitespacesAndNewlines)) ?? 0) >= 100_000_000_000_000 }
    var balanceSummary: String {
        var parts: [String] = []
        if stableMicroUsd > 0 { parts.append("\(TaskmarketHelpers.formatMicro(stableMicroUsd)) \(kind == .darkbloom ? "USD" : "USDC")") }
        if hasNonZeroNativeWei { parts.append("\(VeniceBaseTokens.format18Decimal(nativeWei, maxFractionDigits: 5)) ETH") }
        return parts.isEmpty ? "$0.00" : parts.joined(separator: " · ")
    }
}

@MainActor @Observable final class CloakFundedWalletsStore {
    static let shared = CloakFundedWalletsStore()
    private(set) var allSources: [CloakFundedSourceWallet] = []; private(set) var localPersonas: [KnownPersonaAddress] = []; private(set) var isScanning = false; private(set) var lastCheckedAt: Date?
    var fundedSources: [CloakFundedSourceWallet] { allSources.filter(\.hasNonZeroBalance) }
    func knownPersonaAddresses() -> [KnownPersonaAddress] {
        var seen = Set<String>(), out: [KnownPersonaAddress] = []
        for p in allSources.compactMap({ s in s.address.map { KnownPersonaAddress(label: s.label, address: $0) } }) + localPersonas {
            if seen.insert(p.address.lowercased()).inserted { out.append(p) }
        }
        return out
    }
    func ensureLocalPersonaAddressesLoaded() async {
        guard localPersonas.isEmpty else { return }
        let dataDir = Launch.layout.support.path
        let tmAddr: String? = await Task.detached(priority: .utility) { struct R: Encodable { let dataDir: String }; let s: TMSnapshot? = try? CloakFFI.invoke("taskmarket.snapshot", params: R(dataDir: dataDir)); return s?.walletStatus?.walletAddress ?? s?.config.wallet.walletAddress }.value
        var found: [KnownPersonaAddress] = []
        if let tmAddr, !tmAddr.isEmpty { found.append(.init(label: "Taskmarket · Base", address: tmAddr)) }
        if let v = try? await VeniceWalletKeychain.address(), !v.isEmpty { found.append(.init(label: "Venice · Base", address: v)) }
        if let s = try? await SurplusWalletKeychain.address(), !s.isEmpty { found.append(.init(label: "Surplus · Base", address: s)) }
        if let og = try? await OpenGradientWalletKeychain.address(), !og.isEmpty { found.append(.init(label: "OpenGradient · Base", address: og)) }
        localPersonas = found
    }
    func refresh(settings: AppSettings = .standard, supervisor: Supervisor = Launch.supervisor) async {
        guard !isScanning else { return }; isScanning = true; defer { isScanning = false }
        let torSocket = supervisor.torSocket, profileRaw = settings.securityProfile.rawValue, dataDir = Launch.layout.support.path
        let canQueryOverTor = settings.securityProfile != .localOnly && settings.tokenTor && supervisor.phase == .running && torSocket != nil
        let tmAddr: String? = await Task.detached(priority: .userInitiated) { struct R: Encodable { let dataDir: String }; let s: TMSnapshot? = try? CloakFFI.invoke("taskmarket.snapshot", params: R(dataDir: dataDir)); return s?.walletStatus?.walletAddress ?? s?.config.wallet.walletAddress }.value
        var candidates: [(CloakFundedSourceWallet.SourceKind, String, String, String)] = []
        if let tmAddr, !tmAddr.isEmpty { candidates.append((.taskmarket, "Work", "Taskmarket · Base", tmAddr)) }
        if let v = try? await VeniceWalletKeychain.address(), !v.isEmpty { candidates.append((.venice, "Cloud", "Venice · Base", v)) }
        if let s = try? await SurplusWalletKeychain.address(), !s.isEmpty { candidates.append((.surplus, "Cloud", "Surplus · Base", s)) }
        if let og = try? await OpenGradientWalletKeychain.address(), !og.isEmpty { candidates.append((.openGradient, "Cloud", "OpenGradient · Base", og)) }
        var results: [CloakFundedSourceWallet] = []
        for (kind, cat, label, addr) in candidates {
            var stable: UInt64 = 0; var wei = "0"
            if canQueryOverTor, let sock = torSocket {
                let bal: TMWalletBalance? = await Task.detached(priority: .userInitiated) { struct U: Encodable { let dataDir, securityProfile: String; let torSocksUnixPath: String? }; struct P: Encodable { let dataDir: String; let chainId: UInt64; let walletAddress: String }; _ = try? CloakFFI.invoke("taskmarket.update_config", params: U(dataDir: dataDir, securityProfile: profileRaw, torSocksUnixPath: sock)) as TMSnapshot; return try? CloakFFI.invoke("taskmarket.wallet_balance", params: P(dataDir: dataDir, chainId: 8453, walletAddress: addr)) as TMWalletBalance }.value
                if let bal, bal.rpcError == nil { stable = bal.stableMicroUsd; wei = bal.nativeWei }
            }
            results.append(CloakFundedSourceWallet(id: "\(kind.rawValue)-\(addr.lowercased())", kind: kind, category: cat, label: label, address: addr, stableMicroUsd: stable, nativeWei: wei))
        }
        #if DARKBLOOM
        if let db = AppDelegate.current?.madeDarkbloomMode, let bal = db.cloudEarnings?.balanceMicroUsd, bal > 0 { results.append(CloakFundedSourceWallet(id: "darkbloom-payout", kind: .darkbloom, category: "Work", label: "Darkbloom · Payout Balance", address: nil, stableMicroUsd: bal, nativeWei: "0")) }
        #endif
        allSources = results; lastCheckedAt = .now
    }
}

struct SendToPrivateWalletSheet: View {
    let initialSourceKind: CloakFundedSourceWallet.SourceKind; var onClose: (() -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @Bindable var settings: AppSettings = .standard; @Bindable var shielded: ShieldedWallet = .shared; @Bindable var fundedStore: CloakFundedWalletsStore = .shared
    let supervisor: Supervisor = Launch.supervisor
    @State private var rail: PrivateDepositRailChoice = PrivateDepositRailChoice.saved; @State private var selectedSourceID = ""; @State private var asset = "USDC"; @State private var amountText = ""; @State private var useGaslessEthPPv2 = false
    @State private var busy = false; @State private var statusMessage: String?; @State private var errorMessage: String?; @State private var completedTxRef: String?; @State private var completedShield: ShieldedWallet.PendingShieldDeposit?
    @State private var freshDarkbloomDest: String?; @State private var allocatingDarkbloom = false; @State private var sweepingVaultIndex: UInt32?; @State private var vaultsLimit = 4
    private var isBusyAction: Bool { busy || allocatingDarkbloom || sweepingVaultIndex != nil }

    private var selectableSources: [CloakFundedSourceWallet] {
        var list = fundedStore.allSources
        if initialSourceKind == .darkbloom && !list.contains(where: { $0.kind == .darkbloom }) {
            list.insert(CloakFundedSourceWallet(id: "darkbloom-payout", kind: .darkbloom, category: "Work", label: "Darkbloom · Payout Balance", address: nil, stableMicroUsd: 0, nativeWei: "0"), at: 0)
        }
        return list
    }
    private var activeSource: CloakFundedSourceWallet? { selectableSources.first(where: { $0.id == selectedSourceID }) ?? selectableSources.first(where: { $0.kind == initialSourceKind }) ?? selectableSources.first }
    private var needsGaslessFallback: Bool { rail == .privacyPoolsV2 && asset == "USDC" && activeSource != nil && activeSource?.kind != .darkbloom && activeSource?.hasBaseEthGas == false }
    private var willUseRelayPermit: Bool { rail == .railgun || (needsGaslessFallback && useGaslessEthPPv2) }
    private var profileAllowed: Bool { settings.securityProfile != .localOnly }
    private var torReady: Bool { settings.tokenTor && !shielded.allowDirectWithoutTor && supervisor.phase == .running && supervisor.torSocket != nil }
    private var privateDest: String? { if case .ready(let opened) = shielded.phase { return opened.publicAddress }; return nil }
    private var guardsReady: Bool { profileAllowed && torReady && settings.anonFundsTermsAccepted && privateDest != nil }
    private var activePoolSnap: PoolAnonymitySnapshot? { rail == .privacyPoolsV2 ? (shielded.privacyPoolsPoolSnapshot ?? shielded.privacyPoolsState?.poolStats) : shielded.poolSnapshot }
    private var privacyBucketHint: CleanBucketSnap? {
        let sym = (rail == .privacyPoolsV2 && asset == "ETH") ? "ETH" : "USDC"
        return ShieldedPoolAdvisor.snapToCleanBucket(amountDecimal: amountText.replacingOccurrences(of: "$", with: ""), tokenSymbol: sym, snapshot: activePoolSnap, isExit: false)
    }

    var body: some View {
        ActionSheetChrome(title: "Deposit into Private Funds", subtitle: "2-step deposit over Tor: Step 1 transfers publicly to staging, Step 2 shields into the pool.", symbol: "lock.shield.fill", width: 600, minWidth: 320, minHeight: 460, height: 680, maxHeight: 740, onDismissRequest: { if !isBusyAction { close() } }) {
            Form {
                Section("2-Step Deposit Progress") {
                    let step1Done = completedTxRef != nil
                    let step1Label = Label(step1Done ? "Step 1 of 2 · Public transfer ✓" : "Step 1 of 2 · Public transfer", systemImage: step1Done ? "checkmark.circle.fill" : "1.circle.fill").font(.caption.weight(.semibold)).foregroundStyle(step1Done ? .green : .accentColor)
                    let step2Label = Label("Step 2 of 2 · Shield into pool (required)", systemImage: "2.circle.fill").font(.caption.weight(.semibold)).foregroundStyle(step1Done ? .orange : .secondary)
                    VStack(alignment: .leading, spacing: 6) {
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 6) {
                                step1Label.fixedSize()
                                Image(systemName: "arrow.forward").font(.caption2).foregroundStyle(.secondary).accessibilityHidden(true)
                                step2Label.fixedSize()
                            }
                            VStack(alignment: .leading, spacing: 4) {
                                step1Label.fixedSize(horizontal: false, vertical: true)
                                step2Label.fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        Label(step1Done ? "Step 1 complete — NOT private yet! Funds are sitting on your public 0x staging address. Complete Step 2 below to shield into \(rail.shortTitle)." : (activeSource?.kind == .darkbloom ? "Not private after Step 1: withdrawing from console.darkbloom.dev to a fresh 0x staging address is public on-chain. Complete Step 2 (Shield into pool) for privacy." : "Not private after Step 1: moving funds to your Private Funds 0x staging address is public on-chain. Complete Step 2 (Shield into pool) for privacy."), systemImage: step1Done ? "exclamationmark.triangle.fill" : "info.circle.fill").font(.caption).foregroundStyle(step1Done ? .orange : .secondary).fixedSize(horizontal: false, vertical: true)
                    }.padding(.vertical, 2)
                }
                Section("Privacy & Tor Gate (Required)") {
                    if guardsReady {
                        Label("All privacy gates verified · \(settings.securityProfile.title) · Isolated Tor · Vault ready", systemImage: "checkmark.shield.fill").font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true)
                    } else {
                        guardRow("Security profile", ok: profileAllowed, detail: profileAllowed ? settings.securityProfile.title : "Blocked by Local only") { Button("Open Settings") { AppDelegate.current?.showSettings(on: .general) }.controlSize(.small) }
                        guardRow("Tor isolation", ok: torReady, detail: torReady ? "Tor active · isolated circuits" : (!settings.tokenTor || shielded.allowDirectWithoutTor ? "Tor must be ON (clearnet blocked)" : "Cloak Tor not running")) { Button("Turn On Tor & Start") { settings.tokenTor = true; shielded.allowDirectWithoutTor = false; _ = supervisor.send(.start) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!profileAllowed) }
                        guardRow("Private Funds vault", ok: settings.anonFundsTermsAccepted && privateDest != nil, detail: privateDest.map { "Ready (\(ShieldedWalletAddress.short($0)))" } ?? (!settings.anonFundsTermsAccepted ? "Accept Private Funds Beta Terms first" : "Open & unlock Private Funds first")) { Button("Open Private Funds") { closeAndOpenPrivate(prefill: nil) }.controlSize(.small) }
                    }
                }
                Section("Private Destination Rail") {
                    ViewThatFits(in: .horizontal) {
                        Picker("Private Rail", selection: $rail) { ForEach(PrivateDepositRailChoice.allCases) { Text($0.title).tag($0) } }.pickerStyle(.segmented).labelsHidden().fixedSize()
                        Picker("Private Rail", selection: $rail) { ForEach(PrivateDepositRailChoice.allCases) { Text($0.shortTitle).tag($0) } }.pickerStyle(.segmented).labelsHidden()
                    }
                    Text(rail.subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let dest = privateDest { LabeledContent("Staging 0x address (Step 1 · public)") { ShieldedWalletAddress(address: dest, sensitive: false, copyLabel: "Copy staging address") } }
                }
                Section("Source Wallet & Amount") {
                    if !selectableSources.isEmpty { LabeledContent("From") { HStack(spacing: 8) { Picker("From", selection: $selectedSourceID) { ForEach(selectableSources) { w in Text("\(w.label) (\(w.balanceSummary))").tag(w.id) } }.pickerStyle(.menu).labelsHidden(); if fundedStore.isScanning { ProgressView().controlSize(.small) } else { Button { Task { await fundedStore.refresh() } } label: { Image(systemName: "arrow.clockwise") }.buttonStyle(.borderless).fixedSize().help("Refresh balances over Tor").accessibilityLabel("Refresh balances over Tor") } } } }
                    if activeSource?.kind == .darkbloom { darkbloomGuideRow }
                    else if let src = activeSource {
                        if let addr = src.address { LabeledContent("Source address") { ShieldedWalletAddress(address: addr, sensitive: false) } }
                        LabeledContent("Available") { Text(src.balanceSummary).font(.callout.weight(.semibold)).monospacedDigit().multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true) }
                        if rail == .privacyPoolsV2 {
                            LabeledContent("Asset") {
                                ViewThatFits(in: .horizontal) {
                                    Picker("Asset", selection: $asset) { Text("Base USDC").tag("USDC"); Text("Base ETH").tag("ETH") }.pickerStyle(.segmented).labelsHidden().fixedSize()
                                    Picker("Asset", selection: $asset) { Text("Base USDC").tag("USDC"); Text("Base ETH").tag("ETH") }.pickerStyle(.menu).labelsHidden().fixedSize()
                                }
                            }
                        }
                        else { LabeledContent("Bridge route") { Text("Base USDC → Ethereum ETH (gasless EIP-3009 over Tor)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
                        if needsGaslessFallback { Toggle(isOn: $useGaslessEthPPv2) { VStack(alignment: .leading, spacing: 2) { Text("Gasless Tor Permit ($0 Base ETH needed)").font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true); Text("\(src.label) has 0 Base ETH for L2 gas. Cross-wallet gas sponsoring is disabled to keep Work and Cloud addresses unlinkable — bridge gaslessly via EIP-3009 over Tor instead.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }.toggleStyle(.switch) }
                        let hasSelectedBalance = (rail == .privacyPoolsV2 && asset == "ETH") ? src.hasNonZeroNativeWei : (src.stableMicroUsd > 0)
                        let amountField = TextField("Amount", text: $amountText, prompt: Text(asset == "ETH" && rail == .privacyPoolsV2 ? "0.05" : "10.00")).labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit().disabled(busy)
                        let presetButtons = HStack(spacing: 6) {
                            Button("50%") { fillFraction(0.5, from: src) }.controlSize(.small).fixedSize().disabled(!hasSelectedBalance || busy)
                            Button("Max") { fillFraction(1.0, from: src) }.controlSize(.small).fixedSize().disabled(!hasSelectedBalance || busy)
                        }
                        LabeledContent("Amount (\(rail == .railgun ? "USDC" : asset))") {
                            ViewThatFits(in: .horizontal) {
                                HStack(spacing: 6) { amountField.frame(minWidth: 96, maxWidth: 150); presetButtons }
                                VStack(alignment: .trailing, spacing: 6) { amountField.frame(minWidth: 96); presetButtons }
                            }
                        }
                        if let hint = privacyBucketHint {
                            let sym = rail == .privacyPoolsV2 && asset == "ETH" ? "ETH" : "USDC"
                            ViewThatFits(in: .horizontal) {
                                HStack(spacing: 8) { Label("Unique amount reduces anonymity set.", systemImage: "eye.trianglebadge.exclamationmark").font(.caption).foregroundStyle(.orange).fixedSize(); Spacer(minLength: 4); Button("Snap to \(hint.suggestedAmount) \(sym)\(hint.remainderText.map { " (leave \($0))" } ?? "")") { amountText = hint.suggestedAmount }.buttonStyle(.cloakPush).controlSize(.mini).fixedSize() }
                                VStack(alignment: .leading, spacing: 5) { Label("Unique amount reduces anonymity set.", systemImage: "eye.trianglebadge.exclamationmark").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true); Button("Snap to \(hint.suggestedAmount) \(sym)") { amountText = hint.suggestedAmount }.buttonStyle(.cloakPush).controlSize(.mini).fixedSize() }
                            }
                        }
                    } else { Text("Create or fund a Work or Cloud Base wallet first.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                }
                if let statusMessage { Section { Label(statusMessage, systemImage: "checkmark.circle.fill").font(.callout).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) } }
                if let errorMessage { Section { Label(errorMessage, systemImage: "exclamationmark.triangle.fill").font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) } }
                if let tx = completedTxRef { Section("Step 2 of 2 — Shield into \(rail.shortTitle) (Required for Privacy)") { LabeledContent("Step 1 Transfer / Intent") { ShieldedWalletAddress(address: tx, sensitive: false) }; Button { closeAndOpenPrivate(prefill: completedShield) } label: { Label("Step 2: Open Private Funds & Shield Now", systemImage: "lock.shield.fill") }.buttonStyle(.cloakProminent) } }
            }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        } footer: {
            let showPrimary = activeSource?.kind != .darkbloom && completedTxRef == nil
            let primaryDisabled = !guardsReady || activeSource == nil || amountText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || busy
            let closeBtn = Button("Close") { if !isBusyAction { close() } }.keyboardShortcut(.cancelAction).disabled(isBusyAction).fixedSize()
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) {
                    if busy { ProgressView().controlSize(.small); Text("Submitting Step 1 over Tor…").font(.caption).foregroundStyle(.secondary).lineLimit(1).fixedSize() }
                    Spacer(minLength: 4)
                    closeBtn
                    if showPrimary { Button(willUseRelayPermit ? "Step 1: Bridge to Staging (Tor · $0 ETH)" : "Step 1: Transfer to Staging (Tor)") { Task { await executeTransfer() } }.buttonStyle(.cloakProminent).disabled(primaryDisabled).fixedSize() }
                }
                HStack(spacing: 8) {
                    if busy { ProgressView().controlSize(.small) }
                    Spacer(minLength: 4)
                    closeBtn
                    if showPrimary { Button(willUseRelayPermit ? "Step 1: Bridge (Tor)" : "Step 1: Transfer (Tor)") { Task { await executeTransfer() } }.buttonStyle(.cloakProminent).disabled(primaryDisabled).fixedSize() }
                }
                VStack(alignment: .trailing, spacing: 8) {
                    if busy { HStack(spacing: 6) { ProgressView().controlSize(.small); Text("Submitting Step 1 over Tor…").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }.frame(maxWidth: .infinity, alignment: .leading) }
                    HStack(spacing: 8) {
                        Spacer(minLength: 0); closeBtn
                        if showPrimary { Button(willUseRelayPermit ? "Bridge (Tor)" : "Transfer (Tor)") { Task { await executeTransfer() } }.buttonStyle(.cloakProminent).disabled(primaryDisabled).fixedSize() }
                    }
                }
            }
        }
        .onChange(of: rail) { _, next in PrivateDepositRailChoice.saved = next; if next == .railgun { asset = "USDC" }; errorMessage = nil }
        .modalEditingGuard(isBusyAction || !amountText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        .onChange(of: needsGaslessFallback, initial: true) { _, need in if need { useGaslessEthPPv2 = true } }
        .task { if settings.anonFundsTermsAccepted { shielded.setPaneVisible(true) }; await fundedStore.refresh(); if selectedSourceID.isEmpty, let match = selectableSources.first(where: { $0.kind == initialSourceKind }) ?? selectableSources.first { selectedSourceID = match.id }; if needsGaslessFallback { useGaslessEthPPv2 = true }; if guardsReady { _ = try? await shielded.loadEphemeralVaults() } }
    }

    private var darkbloomVaults: [EphemeralVaultStatus] { shielded.ephemeralVaults.filter { $0.target.lowercased().contains("darkbloom") && !$0.isSwept } }
    private var darkbloomGuideRow: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Step 1 (Public): Derive a fresh one-time staging 0x address below (so Darkbloom payouts never cluster with Taskmarket or personal deposits) and withdraw a round bucket amount from console.darkbloom.dev. Step 2 (Private): Once settled, shield directly below into \(rail.shortTitle) over Tor.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Label(rail == .privacyPoolsV2 ? "Gas tip (Base): ETH payouts shield directly. For Base USDC, include ~0.0002 Base ETH on that same fresh staging address (never from your main wallet) so Step 2 can approve & shield." : "Gas tip (Ethereum): ETH payouts shield directly into RAILGUN 0zk. ERC-20 USDC requires ETH gas on that same fresh staging address (never from your main wallet).", systemImage: "fuelpump").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let addr = freshDarkbloomDest { LabeledContent("Fresh Darkbloom staging 0x") { ShieldedWalletAddress(address: addr, sensitive: false, copyLabel: "Copy fresh Darkbloom address") } }
            TMFlowLayout(spacing: 8) {
                Button(allocatingDarkbloom ? "Deriving…" : (freshDarkbloomDest == nil ? "Step 1: Fresh Staging Address" : "New Staging Address")) {
                    allocatingDarkbloom = true; errorMessage = nil; let cid: UInt64 = rail == .privacyPoolsV2 ? 8453 : 1
                    Task { defer { allocatingDarkbloom = false }; do { freshDarkbloomDest = try await shielded.allocateEphemeralRecipient(purpose: "darkbloom_payout", destinationLabel: "Darkbloom Payout", chainId: cid).address; _ = try? await shielded.loadEphemeralVaults() } catch { errorMessage = ShieldedWallet.message(for: error) } }
                }.controlSize(.small).disabled(!guardsReady || allocatingDarkbloom)
                Button { NSWorkspace.shared.open(URL(string: "https://console.darkbloom.dev/")!) } label: { Label("Open Darkbloom Payouts", systemImage: "arrow.up.right.square") }.controlSize(.small)
                Button("Refresh Balances") { Task { _ = try? await shielded.loadEphemeralVaults() } }.controlSize(.small).disabled(!guardsReady || sweepingVaultIndex != nil)
                Button("Step 2: Open Private Funds…") { closeAndOpenPrivate(prefill: .init(rail: rail, network: rail == .privacyPoolsV2 ? .base : .ethereum, symbol: "USDC", amount: "")) }.controlSize(.small).disabled(!guardsReady)
            }
            if !darkbloomVaults.isEmpty {
                Divider(); Text("Darkbloom Staging Addresses (Step 2 Direct Shield)").font(.caption.weight(.semibold)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(darkbloomVaults.prefix(vaultsLimit)) { v in
                        let balancesText = "\(ShieldedDecimalParser.formattedDisplay(v.liveUsdcDecimal)) USDC · \(ShieldedDecimalParser.formattedDisplay(v.liveEthDecimal)) ETH"
                        let vaultAction = Group {
                            if sweepingVaultIndex == v.addressIndex { ProgressView().controlSize(.small) }
                            else if v.hasRecoverableBalance {
                                Button("Step 2: Shield into \(rail == .privacyPoolsV2 ? "PPv2" : "0zk")") {
                                    sweepingVaultIndex = v.addressIndex; errorMessage = nil; statusMessage = nil; let net: ShieldedWalletNetwork = rail == .privacyPoolsV2 ? .base : .ethereum
                                    Task { defer { sweepingVaultIndex = nil }; do { if shielded.network != net { shielded.network = net; try? await Task.sleep(for: .milliseconds(350)) }; let r = try await shielded.sweepEphemeralVault(addressIndex: v.addressIndex); completedTxRef = r.txHash; statusMessage = "Step 2 complete: shielded \(ShieldedDecimalParser.formattedDisplay(r.sweptAmountDecimal)) \(r.sweptTokenSymbol) from Vault #\(v.addressIndex.formatted()) directly into \(r.isPrivacyPoolsV2 ? "Privacy Pools v2" : "RAILGUN 0zk") over Tor." } catch { errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription } }
                                }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(!guardsReady || sweepingVaultIndex != nil)
                            } else { Text("Awaiting payout").font(.caption2).foregroundStyle(.tertiary).fixedSize() }
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) {
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Text("Vault #\(v.addressIndex.formatted())").font(.caption.weight(.semibold)).monospacedDigit().fixedSize()
                                        ShieldedWalletAddress(address: v.ephemeralAddress, sensitive: false).fixedSize()
                                    }
                                    Text(balancesText).font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize()
                                }
                                Spacer(minLength: 8); vaultAction
                            }
                            VStack(alignment: .leading, spacing: 6) {
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Text("Vault #\(v.addressIndex.formatted())").font(.caption.weight(.semibold)).monospacedDigit().fixedSize()
                                        ShieldedWalletAddress(address: v.ephemeralAddress, sensitive: false)
                                    }
                                    Text(balancesText).font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                }
                                HStack { Spacer(minLength: 0); vaultAction }
                            }
                        }.padding(8).background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                    }
                }
                if darkbloomVaults.count > vaultsLimit {
                    let rem = darkbloomVaults.count - vaultsLimit
                    Button("Show \(min(10, rem).formatted()) more (\(rem.formatted()) left)") { vaultsLimit += 10 }
                        .buttonStyle(.link).font(.caption).monospacedDigit()
                }
            }
        }
    }
    private func guardRow<Action: View>(_ title: String, ok: Bool, detail: String, @ViewBuilder action: () -> Action) -> some View {
        ViewThatFits(in: .horizontal) {
            LabeledContent(title) { HStack(spacing: 8) { Label(detail, systemImage: ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill").font(.caption).foregroundStyle(ok ? .green : .orange).fixedSize(); if !ok { action().fixedSize() } } }
            VStack(alignment: .leading, spacing: 4) { Text(title).font(.callout); Label(detail, systemImage: ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill").font(.caption).foregroundStyle(ok ? .green : .orange).fixedSize(horizontal: false, vertical: true); if !ok { action() } }
        }
    }
    private func fillFraction(_ fraction: Double, from src: CloakFundedSourceWallet) {
        if rail == .privacyPoolsV2 && asset == "ETH" { if let wei = Double(src.nativeWei.trimmingCharacters(in: .whitespacesAndNewlines)), wei > 0 { amountText = String(format: "%.6f", (wei / 1e18) * fraction) } }
        else if src.stableMicroUsd > 0 { amountText = String(format: "%.2f", Double(src.stableMicroUsd) * fraction / 1_000_000.0) }
    }
    nonisolated private static func loadSourceKeyHex(_ kind: CloakFundedSourceWallet.SourceKind) throws -> String? {
        let data: Data? = switch kind { case .taskmarket, .darkbloom: nil; case .venice: try VeniceWalletKeychain.key(); case .surplus: try SurplusWalletKeychain.key(); case .openGradient: try OpenGradientWalletKeychain.key() }
        return data.map { "0x" + $0.map { String(format: "%02x", $0) }.joined() }
    }
    private func executeTransfer() async {
        guard guardsReady, let src = activeSource, let dest = privateDest, let torSock = supervisor.torSocket else { errorMessage = "Tor and Private Funds prerequisites must all be green before depositing."; return }
        errorMessage = nil; statusMessage = nil; busy = true; defer { busy = false }
        let useRelay = willUseRelayPermit
        guard (try? await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "Deposit \(amountText) \(useRelay ? "USDC" : asset) from \(src.label) to Cloak Private Funds staging address over Tor")) == true else { errorMessage = "Touch ID / password authentication cancelled."; return }
        let dir = Launch.layout.support.path, profile = settings.securityProfile.rawValue, selAsset = asset
        let keyHex: String?; do { keyHex = try Self.loadSourceKeyHex(src.kind) } catch { errorMessage = "Could not read \(src.label) key from Keychain."; return }
        if !useRelay {
            guard let atomic = parseAtomic(amountText, decimals: selAsset == "ETH" ? 18 : 6) else { errorMessage = "Enter a valid positive \(selAsset) amount."; return }
            do {
                let r: TMBaseTorTransferReceipt = try await Task.detached(priority: .userInitiated) { struct P: Encodable { let dataDir: String; let chainId: UInt64; let to, asset, amountAtomic, securityProfile, torSocksUnixPath: String; let privateKeyHex: String? }; return try CloakFFI.invoke("taskmarket.base_transfer_tor", params: P(dataDir: dir, chainId: 8453, to: dest, asset: selAsset, amountAtomic: atomic, securityProfile: profile, torSocksUnixPath: torSock, privateKeyHex: keyHex)) }.value
                let cleanAmt = ShieldedPoolAdvisor.snapToCleanBucket(amountDecimal: amountText, tokenSymbol: selAsset, snapshot: activePoolSnap)?.suggestedAmount ?? amountText
                completedTxRef = r.txHash; completedShield = .init(rail: .privacyPoolsV2, network: .base, symbol: selAsset, amount: cleanAmt)
                statusMessage = "Step 1 complete (public transfer of \(amountText) Base \(selAsset) over Tor — NOT private yet). Finish Step 2 below to shield into clean bucket \(cleanAmt) \(selAsset)."; await fundedStore.refresh()
            } catch { errorMessage = error.localizedDescription }
        } else {
            guard let micros = BridgeAsset.baseUSDC.parseStablecoinMicros(amountText) else { errorMessage = "Enter a valid positive USDC amount."; return }
            do {
                let r: TMRelayBasePermitReceipt = try await Task.detached(priority: .userInitiated) { struct P: Encodable { let dataDir, to, destinationAsset, securityProfile, torSocksUnixPath: String; let amountMicroUsd: UInt64; let privateKeyHex: String? }; return try CloakFFI.invoke("taskmarket.relay_base_permit_tor", params: P(dataDir: dir, to: dest, destinationAsset: "ETH", securityProfile: profile, torSocksUnixPath: torSock, amountMicroUsd: micros, privateKeyHex: keyHex)) }.value
                let snapped = ShieldedPoolAdvisor.snapToCleanBucket(amountDecimal: r.amountOutFormatted, tokenSymbol: "ETH", snapshot: activePoolSnap)
                let cleanEth = snapped?.suggestedAmount ?? r.amountOutFormatted
                completedTxRef = r.requestId; completedShield = .init(rail: rail, network: .ethereum, symbol: "ETH", amount: cleanEth)
                statusMessage = "Step 1 complete (gasless bridge of \(amountText) Base USDC → ~\(r.amountOutFormatted) ETH over Tor — NOT private yet). Settlement takes ~5–30s; once ETH arrives, finish Step 2 below to shield into clean bucket \(cleanEth) ETH."; await fundedStore.refresh()
            } catch { errorMessage = error.localizedDescription }
        }
    }
    private func parseAtomic(_ raw: String, decimals: Int) -> String? {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "$", with: "")
        if let lastComma = s.lastIndex(of: ","), let lastDot = s.lastIndex(of: ".") {
            s = lastComma > lastDot ? s.replacingOccurrences(of: ".", with: "").replacingOccurrences(of: ",", with: ".") : s.replacingOccurrences(of: ",", with: "")
        } else if s.contains(",") {
            let parts = s.split(separator: ",", omittingEmptySubsequences: false)
            let isGrouping = parts.count >= 2 && (1...3).contains(parts[0].count) && parts[0] != "0" && parts.dropFirst().allSatisfy { $0.count == 3 }
            s = isGrouping ? s.replacingOccurrences(of: ",", with: "") : (parts.count == 2 ? s.replacingOccurrences(of: ",", with: ".") : s)
        }
        let parts = s.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false)
        guard let whole = parts.first, !whole.isEmpty || (parts.count == 2 && !parts[1].isEmpty), whole.allSatisfy(\.isNumber) else { return nil }
        let frac = parts.count == 2 ? String(parts[1]) : ""; guard frac.count <= decimals, frac.allSatisfy(\.isNumber) else { return nil }
        let stripped = String(((whole.isEmpty ? "0" : String(whole)) + frac.padding(toLength: decimals, withPad: "0", startingAt: 0)).drop { $0 == "0" }); return stripped.isEmpty ? nil : stripped
    }
    private func closeAndOpenPrivate(prefill: ShieldedWallet.PendingShieldDeposit?) { if let prefill { PrivateDepositRailChoice.saved = prefill.rail; shielded.network = prefill.network; shielded.pendingShieldDeposit = prefill }; close(); AppDelegate.current?.showShieldedWallet() }
    private func close() { onClose?(); dismiss() }
}

struct FundedWorkCloudWalletsSection: View {
    @Bindable var store: CloakFundedWalletsStore = .shared; @State private var depositSource: CloakFundedSourceWallet.SourceKind?
    var body: some View {
        Section {
            if store.fundedSources.isEmpty {
                HStack(spacing: 8) { Text(store.isScanning ? "Checking Work & Cloud wallets over Tor…" : (store.allSources.isEmpty ? "No Work or Cloud Base wallets created yet." : "No non-zero Work or Cloud balances detected right now.")).font(.caption).foregroundStyle(.secondary); Spacer(); if store.isScanning { ProgressView().controlSize(.small) } else { Button("Refresh") { Task { await store.refresh() } }.controlSize(.small) } }
            } else {
                ForEach(store.fundedSources) { w in
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) { HStack(spacing: 6) { Text(w.label).font(.callout.weight(.medium)); ShieldedWalletPill(words: w.category, color: w.category == "Work" ? .green : .blue) }; if let addr = w.address { Text(ShieldedWalletAddress.short(addr)).font(.caption2.monospaced()).foregroundStyle(.secondary) } }
                        Spacer(); Text(w.balanceSummary).font(.callout.weight(.semibold)).monospacedDigit(); Button("Deposit…") { depositSource = w.kind }.buttonStyle(.cloakProminent).controlSize(.small)
                    }.padding(.vertical, 2)
                }
            }
        } header: { HStack { Text("Deposit from Work & Cloud Wallets"); Spacer(); if !store.fundedSources.isEmpty && !store.isScanning { Button("Refresh") { Task { await store.refresh() } }.buttonStyle(.borderless).font(.caption) } } }
        footer: { Text("Funded Work (Taskmarket, Darkbloom) and Cloud (Venice, Surplus, OpenGradient) wallets can be deposited into Privacy Pools v2 or RAILGUN over Tor (Step 1: public transfer to staging 0x → Step 2: shield into pool — required for privacy).") }
        .task { if store.lastCheckedAt == nil { await store.refresh() } }
        .sheet(item: Binding(get: { depositSource.map { IdentKind(kind: $0) } }, set: { depositSource = $0?.kind })) { SendToPrivateWalletSheet(initialSourceKind: $0.kind) }
    }
    private struct IdentKind: Identifiable { let kind: CloakFundedSourceWallet.SourceKind; var id: String { kind.rawValue } }
}
