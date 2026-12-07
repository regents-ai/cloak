import CloakChat
import CloakSupervisor
import SwiftUI

/// Live builder that projects Cloak's 4 independent self-custodial rails into
/// a single honest `UnifiedBalanceSummary` with zero extra network calls.
@MainActor
enum UnifiedBalanceBuilder {
    static func snapshot(
        settings: AppSettings,
        wallet: Wallet,
        veniceMode: VeniceMode,
        surplusMode: SurplusMode? = nil,
        arcMode: ArcMode,
        payer: Payer,
        nearMode: NearMode
    ) -> UnifiedBalanceSummary {
        let boundlessDeposit: UInt64 = {
            guard let dep = wallet.look?.deposit, dep.gone != true else { return 0 }
            return dep.left.units
        }()
        let boundlessWallet = wallet.look?.balance.units ?? 0

        // Keep Venice x402 wallet prepaid credit separate from Venice account recurring DIEM / API-key credits.
        let veniceCredit: UInt64 = settings.venicePays == .wallet
            ? UnifiedBalanceSummary.microUSD(fromDecimal: veniceMode.credit?.usd)
            : 0
        let veniceWallet = veniceMode.funds?.units ?? 0
        let keyAccount = veniceMode.keyAccount
        let veniceAccountDIEM = keyAccount?.diem.map { UnifiedBalanceSummary.microUSD(fromDecimal: $0) }
        let veniceAccountUSD = keyAccount?.usd.map { UnifiedBalanceSummary.microUSD(fromDecimal: $0) }
        let veniceAccountBundled = keyAccount?.bundledCredits.map { UnifiedBalanceSummary.microUSD(fromDecimal: $0) }
        let surplusCredit: UInt64 = settings.surplusPays == .key
            ? UnifiedBalanceSummary.microUSD(fromDecimal: surplusMode?.keyAccount?.usd)
            : 0
        let surplusWallet = surplusMode?.funds?.units ?? 0

        let arcTotal: UInt64 = {
            guard let st = arcMode.status else { return 0 }
            return st.erc20Units.units
                &+ st.gatewayArcUnits.units
                &+ st.gatewayBaseUnits.units
                &+ st.gatewayEthUnits.units
        }()

        let zkPrivateGwei = payer.withdrawal?.privateBalance ?? 0
        let zkFundingGwei = UnifiedBalanceSummary.gwei(fromWeiString: payer.funding?.ethBalance)

        return UnifiedBalanceSummary(inputs: .init(
            profile: settings.securityProfile,
            boundlessDepositMicroUSD: boundlessDeposit,
            boundlessWalletMicroUSD: boundlessWallet,
            boundlessReadFailed: wallet.look == nil && wallet.readStop != nil,
            veniceCreditMicroUSD: veniceCredit,
            veniceWalletMicroUSD: veniceWallet,
            veniceKeySaved: veniceMode.hasKey == true,
            veniceUsesKey: settings.venicePays == .key,
            veniceAccountDIEMMicroUSD: veniceAccountDIEM,
            veniceAccountUSDMicroUSD: veniceAccountUSD,
            veniceAccountBundledMicroUSD: veniceAccountBundled,
            veniceAccountAccessPermitted: keyAccount?.canSpend,
            veniceAccountExpired: keyAccount?.isExpired() ?? false,
            veniceAccountCheckFailed: keyAccount == nil && veniceMode.keyAccountStop != nil,
            surplusCreditMicroUSD: surplusCredit,
            surplusWalletMicroUSD: surplusWallet,
            surplusKeySaved: surplusMode?.hasKey == true,
            surplusUsesKey: settings.surplusPays == .key,
            arcBridgeMicroUSD: arcTotal,
            nearKeySaved: nearMode.hasKey == true,
            nearKeyRejected: nearMode.keyVerification == .rejected,
            zkAPIPrivateGwei: zkPrivateGwei,
            zkAPIFundingGwei: zkFundingGwei,
            zkAPIDepositExpired: payer.band(at: .now) == .due,
            zkAPIDepositClosed: payer.state == .taken,
            zkAPIReadFailed: payer.state == .unread && payer.readStop != nil
        ))
    }
}

/// Wallet balance total and per-chain breakdown shown in both the Funds Overview
/// tab and `Settings → Wallets`.
struct UnifiedBalanceCard: View {
    let summary: UnifiedBalanceSummary
    var primaryActionTitle: String? = nil
    var primaryAction: (() -> Void)? = nil
    /// The total's size, between the title styles, which grows with the
    /// Mac's text size.
    @ScaledMetric(relativeTo: .title) private var totalSize: CGFloat = 24

    private var isETHOnly: Bool {
        summary.chains.count == 1 && summary.chains.first?.id == .ethereum
    }

    private var totalHeadline: String {
        if isETHOnly {
            return "Total: \(UnifiedBalanceSummary.formatETH(gwei: summary.totalZkAPIGwei))"
        }
        return "Total: \(summary.formattedTotalUSD)"
    }

    private var secondaryETHText: String? {
        guard !isETHOnly else { return nil }
        return summary.zkAPIETHText
    }

    var body: some View {
        Section {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(totalHeadline)
                    .font(.system(size: totalSize, weight: .semibold, design: .rounded).monospacedDigit())
                    .foregroundStyle(.primary)

                if let ethText = secondaryETHText {
                    Text("+ \(ethText)")
                        .font(.callout.weight(.medium).monospacedDigit())
                        .foregroundStyle(.secondary)
                }

                Spacer(minLength: 8)

                if let primaryActionTitle, let primaryAction {
                    Button(primaryActionTitle, action: primaryAction)
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                }
            }
            .padding(.vertical, 4)

            ForEach(summary.chains) { chain in
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 1) {
                        HStack(spacing: 6) {
                            Text(chain.name)
                                .font(.callout.weight(.medium))
                            Text(chain.assetLabel)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        if let detail = chain.detailText {
                            Text(detail)
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                    }
                    Spacer(minLength: 8)
                    Text(chain.amountText)
                        .font(.callout.monospacedDigit().weight(chain.hasBalance ? .semibold : .regular))
                        .foregroundStyle(chain.hasBalance ? .primary : .secondary)
                }
                .padding(.vertical, 1)
            }

            if summary.isLowBalance {
                Label("Running low — consider topping up $5–$20 on your preferred chain.", systemImage: "exclamationmark.circle.fill")
                    .font(.caption)
                    .foregroundStyle(.orange)
            } else if summary.exceedsBetaGuidance {
                Label("Beta reminder: keep cloud wallet balances small ($5–$20) and keep an encrypted .cloakvault backup.", systemImage: "shield.lefthalf.filled")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
        }
    }
}
