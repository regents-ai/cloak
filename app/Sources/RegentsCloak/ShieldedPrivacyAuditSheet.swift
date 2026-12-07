#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import SwiftUI

/// Live 1-click cryptographic & privacy self-verification sheet backed directly by
/// the running sandboxed `cloak-wallet` engine's `privacyAudit` RPC.
struct ShieldedPrivacyAuditSheet: View {
    let wallet: ShieldedWallet
    @Environment(\.dismiss) private var dismiss
    @State private var report: PrivacyAuditReport?
    @State private var isRunning = false
    @State private var errorMessage: String?
    @State private var whirNumVariables: UInt8 = 15
    @State private var whirResult: LeanPcsWhirResponse?
    @State private var whirRunning = false
    @State private var whirError: String?

    private var torStatusLabel: String {
        switch wallet.torPosture {
        case .connected: "Tor Isolated (IsolateSOCKSAuth · Remote DNS)"
        case .bootstrapping: "Tor Connecting"
        case .directClearnet: "Direct HTTPS (Degraded · No Tor)"
        case .offline: "Offline (Local only)"
        case .failed(let msg): "Tor Failed (\(msg))"
        }
    }

    private var torIsHealthy: Bool {
        switch wallet.torPosture {
        case .connected, .offline: true
        default: false
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "checkmark.shield.fill")
                    .font(.title2)
                    .foregroundStyle(overallColor)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Live Privacy Self-Audit")
                        .font(.title2.weight(.semibold))
                    Text("Real cryptographic checks run inside the sandboxed wallet engine.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                if isRunning {
                    ProgressView()
                        .controlSize(.small)
                }
            }
            .padding([.horizontal, .top], 24)
            .padding(.bottom, 12)

            Form {
                if let errorMessage {
                    Section {
                        ShieldedWalletProblemText(message: errorMessage)
                    }
                }

                if let report {
                    Section("Network & Sandbox") {
                        AuditCheckRow(
                            title: "Tor & Sandbox Isolation",
                            detail: "\(torStatusLabel) · sandbox-exec deny-all · TLS resumption \(report.tlsResumptionDisabled ? "off" : "on")",
                            passed: torIsHealthy && report.tlsResumptionDisabled
                        )
                        AuditCheckRow(
                            title: "RPC Quorum",
                            detail: report.rpcQuorumCount >= 2
                                ? "\(report.rpcQuorumCount) independent RPCs · \(report.rpcQuorumAgreed ? "quorum agreed" : "unreachable")"
                                : "Single RPC · \(report.rpcQuorumAgreed ? "reachable" : "offline")",
                            passed: report.rpcQuorumAgreed
                        )
                    }

                    Section("Cryptography & Storage") {
                        AuditCheckRow(
                            title: "Encrypted Local State (CSW2 AEAD)",
                            detail: report.stateFileEncryptedV2
                                ? "Verified CSW2 magic · POSIX \(report.statePermissionsOctal) · opaque HMAC filename"
                                : "State \(report.statePermissionsOctal) · opaque filename \(report.opaqueStateFilename ? "ready" : "invalid")",
                            passed: report.opaqueStateFilename && (report.stateFileEncryptedV2 || report.statePermissionsOctal == "unsaved")
                        )
                        AuditCheckRow(
                            title: "Groth16 Circuit Artifacts (SHA-256)",
                            detail: report.tamperedArtifactPaths.isEmpty
                                ? "\(report.artifactsVerifiedCount)/\(report.artifactsTotalPinned) pinned .br files actively re-hashed with 0 mismatches"
                                : "TAMPERED: \(report.tamperedArtifactPaths.joined(separator: ", "))",
                            passed: report.tamperedArtifactPaths.isEmpty
                        )
                        AuditCheckRow(
                            title: "Chainlink On-Chain Oracles",
                            detail: oracleDetail(report),
                            passed: report.chainlinkLive
                        )
                        AuditCheckRow(
                            title: "Proof of Innocence",
                            detail: report.poiPosture == "local-merkle-poi"
                                ? "Range-synced local Merkle POI (zero per-note blinded queries)"
                                : "Local test chain (no external POI)",
                            passed: true
                        )
                    }

                    Section("Private Swaps & Ephemeral AI Vaults") {
                        let vaultWord = report.ephemeralVaultCount == 1 ? "vault" : "vaults"
                        let collisionWord = report.mainEoaCollisionCount == 1 ? "main-EOA collision" : "main-EOA collisions"
                        let quoteWord = report.consumedQuoteCount == 1 ? "burned quote" : "burned quotes"
                        AuditCheckRow(
                            title: "Ephemeral Address Uniqueness & EOA Disjointness",
                            detail: "\(report.ephemeralVaultCount) \(vaultWord) derived · \(report.ephemeralReuseCount) reuse · \(report.mainEoaCollisionCount) \(collisionWord) · \(report.consumedQuoteCount) \(quoteWord)",
                            passed: report.ephemeralReuseCount == 0 && report.mainEoaCollisionCount == 0
                        )
                    }

                    if let posture = report.cryptoPosture {
                        Section("Cryptographic Posture (5-Layer · 4 Unified Rails)") {
                            AuditCheckRow(
                                title: "Account Authorization & Proof System",
                                detail: "Auth: \(posture.accountAuthorization) · Proof: \(posture.applicationProofAndWrapper)",
                                passed: true
                            )
                            AuditCheckRow(
                                title: "Privacy Rail & Recovery Authority",
                                detail: "Spend: \(posture.privacyRailSpendAuth) · Notes: \(posture.noteEncryption) · Recovery: \(posture.recoveryAndUpgradeAuthority)",
                                passed: true
                            )
                            AuditCheckRow(
                                title: "Registered Wallet Rails (Honest Boundaries)",
                                detail: "1) RAILGUN v2 Kohaku (Groth16 BN254 classical ZK) · 2) Privacy Pools v2 @0xbow/sdk@1.1.0 (Groth16 BN254 + bulk ASP + Seatbelt) · 3) LeanSPHINCS + EIP-8141/8250 Frames (Daisugi devnet-0 software PQ auth only; no PQ pool claim) · 4) leanPCS WHIR PR #15 (synthetic non-ZK lab only)",
                                passed: true
                            )
                        }
                    }

                    if let inv = report.networkPrivacyInventory {
                        Section("Complete Network-Privacy Request Inventory") {
                            AuditCheckRow(
                                title: "Isolated Tor Request Classes (\(inv.isolatedTorRequestClasses.count))",
                                detail: "\(inv.isolatedTorRequestClasses.joined(separator: ", ")) · Zero witness egress guard \(inv.zeroWitnessEgressGuard ? "ON" : "OFF")",
                                passed: inv.tlsResumptionDisabled && inv.zeroWitnessEgressGuard && inv.isolatedTorRequestClasses.count >= 11
                            )
                        }
                    }

                    Section("Experimental leanPCS WHIR Lab (Non-ZK Synthetic Only)") {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 6) {
                                ShieldedWalletPill(words: "Non-ZK Prototype GF(2^192)", color: .orange)
                                ShieldedWalletPill(words: "Synthetic Data Only", color: .secondary)
                                Spacer()
                            }
                            HStack(spacing: 8) {
                                Picker("Variables (n)", selection: $whirNumVariables) {
                                    ForEach([UInt8(15), 16, 17, 18], id: \.self) { n in
                                        Text("n=\(n) (2^\(n))").tag(n)
                                    }
                                }
                                .labelsHidden()
                                .frame(width: 124)
                                Spacer()
                                Button(whirRunning ? "Proving…" : "Run WHIR Proof") {
                                    Task { await runWhir() }
                                }
                                .controlSize(.small)
                                .buttonStyle(.borderedProminent)
                                .disabled(whirRunning)
                            }
                            Text("Executes real upstream leanEthereum/leanPCS WHIR commit/open/verify inside the sandbox. Real wallet notes are hard-blocked until ZK-WHIR v1.")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                            if let whirError {
                                ShieldedWalletProblemText(message: whirError)
                            }
                            if let w = whirResult {
                                AuditCheckRow(
                                    title: "Upstream WHIR pcs_claim (n=\(w.numVariables), \(w.committedWords) words)",
                                    detail: "commit \(String(format: "%.2f", Double(w.commitTimeUs) / 1000.0))ms · open \(String(format: "%.2f", Double(w.openTimeUs) / 1000.0))ms · verify \(String(format: "%.2f", Double(w.verifyTimeUs) / 1000.0))ms · wire \(w.claimWireBytes) B · RSS \(String(format: "%.1f", Double(w.peakRssBytes) / 1_048_576.0)) MB",
                                    passed: w.verifiedByUpstreamWhir && !w.isZeroKnowledge
                                )
                            }
                        }
                        .padding(.vertical, 2)
                    }
                } else if isRunning {
                    Section {
                        HStack(spacing: 10) {
                            ProgressView()
                                .controlSize(.small)
                            Text("Re-hashing artifacts, inspecting .state2 permissions, and querying live Chainlink feeds…")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 8)
                    }
                }
            }
            .formStyle(.grouped)

            HStack {
                if let report {
                    let proof = report.redactedProofSummary(
                        torStatus: torStatusLabel,
                        securityProfileTitle: wallet.securityProfile.title
                    )
                    ShieldedCopyButton(text: proof, sensitive: false, label: "Copy redacted proof")
                }
                Spacer()
                Button("Re-run") {
                    Task { await runAudit() }
                }
                .disabled(isRunning)
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(20)
        }
        .frame(minWidth: 540, idealWidth: 600, minHeight: 520, idealHeight: 620)
        .task {
            await runAudit()
        }
    }

    private var overallColor: Color {
        guard let report else { return .secondary }
        return (report.allCriticalChecksPassing && torIsHealthy) ? .green : .orange
    }

    private func oracleDetail(_ report: PrivacyAuditReport) -> String {
        guard report.chainlinkLive, let eth = report.ethUsdPrice, let usdc = report.usdcUsdPrice else {
            return "Live Chainlink feed check unavailable (offline or unsupported chain)"
        }
        let age = NoteLockReason.formatCountdown(Int64(max(0, report.oracleAgeSeconds ?? 0)))
        return "ETH/USD $\(ShieldedDecimalParser.formattedDisplay(eth, maxFractionDigits: 2)) · USDC/USD $\(ShieldedDecimalParser.formattedDisplay(usdc, maxFractionDigits: 4)) · age \(age)"
    }

    private func runAudit() async {
        isRunning = true
        errorMessage = nil
        defer { isRunning = false }
        do {
            report = try await wallet.runPrivacyAudit()
        } catch {
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }

    private func runWhir() async {
        whirRunning = true
        whirError = nil
        defer { whirRunning = false }
        do {
            whirResult = try await wallet.runLeanPcsWhirClaim(numVariables: whirNumVariables)
        } catch {
            whirError = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }
}

private struct AuditCheckRow: View {
    let title: String
    let detail: String
    let passed: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: passed ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                .font(.body)
                .foregroundStyle(passed ? .green : .orange)
                .padding(.top, 1)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.body.weight(.medium))
                Text(detail)
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(title): \(passed ? "Passed" : "Attention"). \(detail)")
    }
}

/// Recovery drawer embedded in the Fund AI tab so leftover or interrupted funds
/// on one-time HD ephemeral AI addresses can be swept strictly back into the
/// user's shielded `0zk` pool (never back to the main public EOA).
struct ShieldedEphemeralVaultsRecoveryView: View {
    let wallet: ShieldedWallet
    @State private var isLoading = false
    @State private var sweepingIndex: UInt32?
    @State private var errorMessage: String?
    @State private var sweptNotice: String?
    @State private var visibleVaultCount = 50

    private static let pageSize = 50

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Label("One-time ephemeral vaults", systemImage: "arrow.uturn.backward.circle")
                    .font(.headline)
                Spacer()
                if isLoading {
                    ProgressView()
                        .controlSize(.small)
                }
                Button("Refresh") {
                    Task { await reload() }
                }
                .controlSize(.small)
                .disabled(isLoading || sweepingIndex != nil)
            }

            if let errorMessage {
                ShieldedWalletProblemText(message: errorMessage)
            }
            if let sweptNotice {
                Label(sweptNotice, systemImage: "checkmark.circle.fill")
                    .font(.caption)
                    .foregroundStyle(.green)
            }

            if wallet.ephemeralVaults.isEmpty {
                Text("One-time addresses derived for Private AI funding appear here so any leftover funds can always be re-shielded back to your private 0zk pool.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                LazyVStack(spacing: 8) {
                    ForEach(wallet.ephemeralVaults.prefix(visibleVaultCount)) { vault in
                        EphemeralVaultRow(
                            vault: vault,
                            isSweeping: sweepingIndex == vault.addressIndex,
                            canSweep: wallet.online && sweepingIndex == nil && vault.hasRecoverableBalance && !vault.isSwept
                        ) {
                            sweep(vault.addressIndex)
                        }
                    }
                    if wallet.ephemeralVaults.count > visibleVaultCount {
                        let remaining = wallet.ephemeralVaults.count - visibleVaultCount
                        Button("Load \(min(Self.pageSize, remaining)) more (\(remaining) remaining)") {
                            visibleVaultCount += Self.pageSize
                        }
                        .controlSize(.small)
                        .padding(.top, 4)
                    }
                }
            }

            Text("Sweeps always re-shield directly into your private 0zk pool and never touch your main public EOA.")
                .font(.caption2)
                .foregroundStyle(.tertiary)
        }
        .task {
            await reload()
        }
    }

    private func reload() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            _ = try await wallet.loadEphemeralVaults()
        } catch {
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }

    private func sweep(_ index: UInt32) {
        errorMessage = nil
        sweptNotice = nil
        sweepingIndex = index
        Task {
            defer { sweepingIndex = nil }
            do {
                let result = try await wallet.sweepEphemeralVault(addressIndex: index)
                sweptNotice = "Swept \(ShieldedDecimalParser.formattedDisplay(result.sweptAmountDecimal)) \(result.sweptTokenSymbol) from Vault #\(index) back into your shielded 0zk pool."
            } catch {
                if let msg = ShieldedWallet.message(for: error) {
                    errorMessage = msg
                }
            }
        }
    }
}

private struct EphemeralVaultRow: View {
    let vault: EphemeralVaultStatus
    let isSweeping: Bool
    let canSweep: Bool
    let onSweep: () -> Void

    private var targetDisplayTitle: String {
        if let target = PrivateAIFundingTarget(rawValue: vault.target) {
            return target.title
        }
        switch vault.target.lowercased() {
        case "swap:cow": return "CoW Swap"
        case "swap:across": return "Across Bridge"
        case "swap:cctp": return "CCTP Bridge"
        default: return vault.target
        }
    }

    private var statusBadge: (words: String, color: Color) {
        if vault.isSwept { return ("Swept to 0zk", .secondary) }
        if vault.status == "order_submitted" || vault.activationStatus == "order_submitted" {
            return ("Order submitted", .orange)
        }
        if vault.isActivated { return ("Activated (2-hop)", .blue) }
        return ("Funded", .green)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                ShieldedWalletPill(words: "#\(vault.addressIndex)", color: .secondary)
                Text(targetDisplayTitle)
                    .font(.callout.weight(.medium))
                    .lineLimit(1)
                let badge = statusBadge
                ShieldedWalletPill(words: badge.words, color: badge.color)
                Spacer()
                ShieldedWalletAddress(address: vault.ephemeralAddress)
            }

            if let dest = vault.destinationDepositAddress, !dest.isEmpty {
                HStack(spacing: 6) {
                    Text("Provider:")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                    ShieldedWalletAddress(address: dest)
                    if let actHash = vault.activationTxHash, !actHash.isEmpty {
                        Text("· Hop 2:")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                        ShieldedWalletAddress(address: actHash)
                    }
                }
            }

            HStack(spacing: 10) {
                Text("Live: \(ShieldedDecimalParser.formattedDisplay(vault.liveUsdcDecimal)) USDC · \(ShieldedDecimalParser.formattedDisplay(vault.liveEthDecimal)) ETH")
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                Spacer()
                if isSweeping {
                    ProgressView()
                        .controlSize(.small)
                    Text("Re-shielding…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else if canSweep {
                    Button("Sweep to 0zk", action: onSweep)
                        .controlSize(.small)
                        .buttonStyle(.bordered)
                }
            }
        }
        .padding(10)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.06), lineWidth: 1)
        )
    }
}
#endif
