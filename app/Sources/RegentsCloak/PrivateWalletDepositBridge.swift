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
    var hasNonZeroBalance: Bool { stableMicroUsd > 0 || (nativeWei != "0" && !nativeWei.isEmpty) }
    var hasBaseEthGas: Bool { (Double(nativeWei) ?? 0) >= 100_000_000_000_000 }
    var balanceSummary: String {
        var parts: [String] = []
        if stableMicroUsd > 0 { parts.append("\(TaskmarketHelpers.formatMicro(stableMicroUsd)) \(kind == .darkbloom ? "USD" : "USDC")") }
        if nativeWei != "0" && !nativeWei.isEmpty { parts.append("\(VeniceBaseTokens.format18Decimal(nativeWei, maxFractionDigits: 5)) ETH") }
        return parts.isEmpty ? "$0.00" : parts.joined(separator: " · ")
    }
}

@MainActor @Observable final class CloakFundedWalletsStore {
    static let shared = CloakFundedWalletsStore()
    private(set) var allSources: [CloakFundedSourceWallet] = []; private(set) var isScanning = false; private(set) var lastCheckedAt: Date?
    var fundedSources: [CloakFundedSourceWallet] { allSources.filter(\.hasNonZeroBalance) }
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

    private static let usdcBuckets: [Double] = [5, 10, 25, 50, 100, 250, 500], ethBuckets: [Double] = [0.01, 0.05, 0.1, 0.25, 0.5, 1.0]
    private var activeSource: CloakFundedSourceWallet? { fundedStore.allSources.first(where: { $0.id == selectedSourceID }) ?? fundedStore.allSources.first(where: { $0.kind == initialSourceKind }) ?? fundedStore.allSources.first }
    private var gasSponsorSource: CloakFundedSourceWallet? { guard let src = activeSource, !src.hasBaseEthGas else { return nil }; return fundedStore.allSources.first { $0.kind != .darkbloom && $0.id != src.id && $0.hasBaseEthGas && $0.address?.caseInsensitiveCompare(src.address ?? "") != .orderedSame } }
    private var needsGaslessFallback: Bool { rail == .privacyPoolsV2 && asset == "USDC" && activeSource != nil && activeSource?.kind != .darkbloom && activeSource?.hasBaseEthGas == false && gasSponsorSource == nil }
    private var willUseRelayPermit: Bool { rail == .railgun || (needsGaslessFallback && useGaslessEthPPv2) }
    private var profileAllowed: Bool { settings.securityProfile != .localOnly }
    private var torReady: Bool { settings.tokenTor && !shielded.allowDirectWithoutTor && supervisor.phase == .running && supervisor.torSocket != nil }
    private var privateDest: String? { if case .ready(let opened) = shielded.phase { return opened.publicAddress }; return nil }
    private var guardsReady: Bool { profileAllowed && torReady && settings.anonFundsTermsAccepted && privateDest != nil }
    private var privacyBucketHint: (suggested: String, remainder: String?)? {
        guard let val = Double(amountText.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "$", with: "")), val > 0 else { return nil }
        let isEth = rail == .privacyPoolsV2 && asset == "ETH", buckets = isEth ? Self.ethBuckets : Self.usdcBuckets
        if buckets.contains(where: { abs($0 - val) < (isEth ? 0.00001 : 0.001) }) { return nil }
        guard let best = buckets.last(where: { $0 <= val }) else { return nil }
        let rem = val - best
        return (String(format: "%.2f", best), rem > (isEth ? 0.0001 : 0.005) ? (isEth ? String(format: "%.4f ETH", rem) : String(format: "$%.2f", rem)) : nil)
    }

    var body: some View {
        ActionSheetChrome(title: "Send to Private Wallet", subtitle: "Move Work or Cloud earnings into Cloak Private Funds strictly over Tor.", symbol: "lock.shield.fill", width: 600, height: 710) {
            Form {
                Section("Privacy & Tor Gate (Required)") {
                    guardRow("Security profile", ok: profileAllowed, detail: profileAllowed ? settings.securityProfile.title : "Blocked by Local only") { Button("Open Settings") { AppDelegate.current?.showSettings(on: .general) }.controlSize(.small) }
                    guardRow("Tor isolation", ok: torReady, detail: torReady ? "Tor active · isolated circuits" : (!settings.tokenTor || shielded.allowDirectWithoutTor ? "Tor must be ON (clearnet blocked)" : "Cloak Tor not running")) { Button("Turn On Tor & Start") { settings.tokenTor = true; shielded.allowDirectWithoutTor = false; _ = supervisor.send(.start) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!profileAllowed) }
                    guardRow("Private Funds vault", ok: settings.anonFundsTermsAccepted && privateDest != nil, detail: privateDest.map { "Ready (\(ShieldedWalletAddress.short($0)))" } ?? (!settings.anonFundsTermsAccepted ? "Accept Private Funds Beta Terms first" : "Open & unlock Private Funds first")) { Button("Open Private Funds") { closeAndOpenPrivate(prefill: nil) }.controlSize(.small) }
                }
                Section("Private Destination Rail") {
                    Picker("Private Rail", selection: $rail) { ForEach(PrivateDepositRailChoice.allCases) { Text($0.title).tag($0) } }.pickerStyle(.segmented).labelsHidden()
                    Text(rail.subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let dest = privateDest { LabeledContent("Private Funds 0x deposit") { ShieldedWalletAddress(address: dest, sensitive: false, copyLabel: "Copy deposit address") } }
                }
                Section("Source Wallet & Amount") {
                    if fundedStore.allSources.isEmpty && initialSourceKind == .darkbloom { darkbloomGuideRow }
                    else {
                        if !fundedStore.allSources.isEmpty { LabeledContent("From") { HStack(spacing: 8) { Picker("From", selection: $selectedSourceID) { ForEach(fundedStore.allSources) { w in Text("\(w.label) (\(w.balanceSummary))").tag(w.id) } }.pickerStyle(.menu).labelsHidden(); if fundedStore.isScanning { ProgressView().controlSize(.small) } else { Button { Task { await fundedStore.refresh() } } label: { Image(systemName: "arrow.clockwise") }.buttonStyle(.borderless).help("Refresh balances over Tor") } } } }
                        if activeSource?.kind == .darkbloom { darkbloomGuideRow }
                        else if let src = activeSource {
                            if let addr = src.address { LabeledContent("Source address") { ShieldedWalletAddress(address: addr, sensitive: false) } }
                            LabeledContent("Available") { Text(src.balanceSummary).font(.callout.weight(.semibold)).monospacedDigit() }
                            if rail == .privacyPoolsV2 { LabeledContent("Asset") { Picker("Asset", selection: $asset) { Text("Base USDC").tag("USDC"); Text("Base ETH").tag("ETH") }.pickerStyle(.segmented).labelsHidden().frame(width: 210) } }
                            else { LabeledContent("Bridge route") { Text("Base USDC → Ethereum ETH (gasless EIP-3009 over Tor)").font(.caption).foregroundStyle(.secondary) } }
                            if let sp = gasSponsorSource, rail == .privacyPoolsV2, asset == "USDC" { Label("$0 Base ETH in \(src.label) — Cloak will gas-sponsor EIP-3009 via \(sp.label) over Tor.", systemImage: "bolt.shield.fill").font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) }
                            else if needsGaslessFallback { Toggle(isOn: $useGaslessEthPPv2) { VStack(alignment: .leading, spacing: 2) { Text("Gasless Tor Permit ($0 Base ETH needed)").font(.callout.weight(.medium)); Text("\(src.label) has 0 Base ETH for L2 gas. Bridge Base USDC → Ethereum ETH via gasless EIP-3009 permit over Tor and shield in Privacy Pools v2 on Ethereum.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }.toggleStyle(.switch) }
                            LabeledContent("Amount (\(rail == .railgun ? "USDC" : asset))") { HStack(spacing: 6) { TextField("", text: $amountText, prompt: Text(asset == "ETH" && rail == .privacyPoolsV2 ? "0.05" : "10.00")).labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit().frame(width: 110); Button("50%") { fillFraction(0.5, from: src) }.controlSize(.small); Button("Max") { fillFraction(1.0, from: src) }.controlSize(.small) } }
                            if let hint = privacyBucketHint { HStack(spacing: 8) { Label("Unique amount reduces anonymity set.", systemImage: "eye.trianglebadge.exclamationmark").font(.caption).foregroundStyle(.orange); Spacer(); Button("Round to \(rail == .privacyPoolsV2 && asset == "ETH" ? "\(hint.suggested) ETH" : "$\(hint.suggested)")\(hint.remainder.map { " (leave \($0))" } ?? "")") { amountText = hint.suggested }.buttonStyle(.cloakPush).controlSize(.mini) } }
                        } else { Text("Create or fund a Work or Cloud Base wallet first.").font(.caption).foregroundStyle(.secondary) }
                    }
                }
                if let statusMessage { Section { Label(statusMessage, systemImage: "checkmark.circle.fill").font(.callout).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) } }
                if let errorMessage { Section { Label(errorMessage, systemImage: "exclamationmark.triangle.fill").font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) } }
                if let tx = completedTxRef { Section("Next Step — Auto-Filled Shield in \(rail.shortTitle)") { LabeledContent("Transfer / Intent") { ShieldedWalletAddress(address: tx, sensitive: false) }; Button { closeAndOpenPrivate(prefill: completedShield) } label: { Label("Open Private Funds & Shield Now", systemImage: "lock.shield.fill") }.buttonStyle(.cloakProminent) } }
            }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        } footer: {
            if busy { ProgressView().controlSize(.small); Text("Sending over Tor…").font(.caption).foregroundStyle(.secondary) }
            Spacer(); Button("Close") { close() }.keyboardShortcut(.cancelAction).disabled(busy)
            if activeSource?.kind != .darkbloom && completedTxRef == nil { Button(willUseRelayPermit ? "Bridge Gaslessly over Tor ($0 ETH)" : "Send to Base Deposit (Tor)") { Task { await executeTransfer() } }.buttonStyle(.cloakProminent).disabled(!guardsReady || activeSource == nil || amountText.trimmingCharacters(in: .whitespaces).isEmpty || busy) }
        }
        .onChange(of: rail) { _, next in PrivateDepositRailChoice.saved = next; if next == .railgun { asset = "USDC" }; errorMessage = nil }
        .onChange(of: needsGaslessFallback, initial: true) { _, need in if need { useGaslessEthPPv2 = true } }
        .task { if settings.anonFundsTermsAccepted { shielded.setPaneVisible(true) }; await fundedStore.refresh(); if selectedSourceID.isEmpty, let match = fundedStore.allSources.first(where: { $0.kind == initialSourceKind }) ?? fundedStore.allSources.first { selectedSourceID = match.id }; if needsGaslessFallback { useGaslessEthPPv2 = true } }
    }

    private var darkbloomGuideRow: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Darkbloom payouts accrue on console.darkbloom.dev. Withdraw a round amount to your Cloak Private Funds 0x address above (Base for Privacy Pools v2, or Ethereum for RAILGUN), then shield over Tor.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                if let dest = privateDest { ShieldedCopyButton(text: dest, sensitive: false, label: "Copy Private 0x Address") }
                Button { NSWorkspace.shared.open(URL(string: "https://console.darkbloom.dev/")!) } label: { Label("Open Darkbloom Payouts", systemImage: "arrow.up.right.square") }.controlSize(.small)
                Button("Open Private Funds") { closeAndOpenPrivate(prefill: .init(rail: rail, network: rail == .privacyPoolsV2 ? .base : .ethereum, symbol: "USDC", amount: "")) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!guardsReady)
            }
        }
    }
    private func guardRow<Action: View>(_ title: String, ok: Bool, detail: String, @ViewBuilder action: () -> Action) -> some View { LabeledContent(title) { HStack(spacing: 8) { Label(detail, systemImage: ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill").font(.caption).foregroundStyle(ok ? .green : .orange); if !ok { action() } } } }
    private func fillFraction(_ fraction: Double, from src: CloakFundedSourceWallet) {
        if rail == .privacyPoolsV2 && asset == "ETH" { if let wei = Double(src.nativeWei), wei > 0 { amountText = String(format: "%.6f", (wei / 1e18) * fraction) } }
        else if src.stableMicroUsd > 0 { amountText = String(format: "%.2f", Double(src.stableMicroUsd) * fraction / 1_000_000.0) }
    }
    nonisolated private static func loadSourceKeyHex(_ kind: CloakFundedSourceWallet.SourceKind) throws -> String? {
        let data: Data? = switch kind { case .taskmarket, .darkbloom: nil; case .venice: try VeniceWalletKeychain.key(); case .surplus: try SurplusWalletKeychain.key(); case .openGradient: try OpenGradientWalletKeychain.key() }
        return data.map { "0x" + $0.map { String(format: "%02x", $0) }.joined() }
    }
    private func executeTransfer() async {
        guard guardsReady, let src = activeSource, let dest = privateDest, let torSock = supervisor.torSocket else { errorMessage = "Tor and Private Funds prerequisites must all be green before sending."; return }
        errorMessage = nil; statusMessage = nil; busy = true; defer { busy = false }
        let useRelay = willUseRelayPermit
        guard (try? await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "Send \(amountText) \(useRelay ? "USDC" : asset) from \(src.label) to Cloak Private Funds over Tor")) == true else { errorMessage = "Touch ID / password authentication cancelled."; return }
        let dir = Launch.layout.support.path, profile = settings.securityProfile.rawValue, selAsset = asset
        let keyHex: String?; do { keyHex = try Self.loadSourceKeyHex(src.kind) } catch { errorMessage = "Could not read \(src.label) key from Keychain."; return }
        if !useRelay {
            guard let atomic = parseAtomic(amountText, decimals: selAsset == "ETH" ? 18 : 6) else { errorMessage = "Enter a valid positive \(selAsset) amount."; return }
            let sponsorHex: String? = gasSponsorSource.flatMap { try? Self.loadSourceKeyHex($0.kind) }
            do {
                let r: TMBaseTorTransferReceipt = try await Task.detached(priority: .userInitiated) { struct P: Encodable { let dataDir: String; let chainId: UInt64; let to, asset, amountAtomic, securityProfile, torSocksUnixPath: String; let privateKeyHex, gasSponsorPrivateKeyHex: String? }; return try CloakFFI.invoke("taskmarket.base_transfer_tor", params: P(dataDir: dir, chainId: 8453, to: dest, asset: selAsset, amountAtomic: atomic, securityProfile: profile, torSocksUnixPath: torSock, privateKeyHex: keyHex, gasSponsorPrivateKeyHex: sponsorHex)) }.value
                completedTxRef = r.txHash; completedShield = .init(rail: .privacyPoolsV2, network: .base, symbol: selAsset, amount: amountText)
                statusMessage = r.gasSponsoredBy != nil ? "Sent \(amountText) Base \(selAsset) gaslessly over Tor (sponsored). Click below to auto-fill Privacy Pools v2 deposit." : "Sent \(amountText) Base \(selAsset) over Tor. Click below to auto-fill Privacy Pools v2 deposit."; await fundedStore.refresh()
            } catch { errorMessage = error.localizedDescription }
        } else {
            guard let micros = BridgeAsset.baseUSDC.parseStablecoinMicros(amountText) else { errorMessage = "Enter a valid positive USDC amount."; return }
            do {
                let r: TMRelayBasePermitReceipt = try await Task.detached(priority: .userInitiated) { struct P: Encodable { let dataDir, to, destinationAsset, securityProfile, torSocksUnixPath: String; let amountMicroUsd: UInt64; let privateKeyHex: String? }; return try CloakFFI.invoke("taskmarket.relay_base_permit_tor", params: P(dataDir: dir, to: dest, destinationAsset: "ETH", securityProfile: profile, torSocksUnixPath: torSock, amountMicroUsd: micros, privateKeyHex: keyHex)) }.value
                completedTxRef = r.requestId; completedShield = .init(rail: rail, network: .ethereum, symbol: "ETH", amount: r.amountOutFormatted)
                statusMessage = "Bridged \(amountText) Base USDC → ~\(r.amountOutFormatted) ETH on Ethereum gaslessly over Tor ($0 Base ETH). Click below to auto-fill \(rail.shortTitle) deposit."; await fundedStore.refresh()
            } catch { errorMessage = error.localizedDescription }
        }
    }
    private func parseAtomic(_ raw: String, decimals: Int) -> String? {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "$", with: ""), parts = s.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false)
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
        footer: { Text("Funded Cloak Work (Taskmarket, Darkbloom) and Cloud (Venice, Surplus, OpenGradient) wallets can be routed into Privacy Pools v2 or RAILGUN strictly over Tor.") }
        .task { if store.lastCheckedAt == nil { await store.refresh() } }
        .sheet(item: Binding(get: { depositSource.map { IdentKind(kind: $0) } }, set: { depositSource = $0?.kind })) { SendToPrivateWalletSheet(initialSourceKind: $0.kind) }
    }
    private struct IdentKind: Identifiable { let kind: CloakFundedSourceWallet.SourceKind; var id: String { kind.rawValue } }
}
