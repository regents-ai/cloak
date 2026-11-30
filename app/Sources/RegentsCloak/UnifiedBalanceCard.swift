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
        arcMode: ArcMode,
        payer: Payer,
        nearMode: NearMode
    ) -> UnifiedBalanceSummary {
        let boundlessDeposit: UInt64 = {
            guard let dep = wallet.look?.deposit, dep.gone != true else { return 0 }
            return dep.left.units
        }()
        let boundlessWallet = wallet.look?.balance.units ?? 0

        let veniceCredit: UInt64
        if settings.venicePays == .key {
            veniceCredit = UnifiedBalanceSummary.microUSD(fromDecimal: veniceMode.keyAccount?.usd)
        } else {
            veniceCredit = UnifiedBalanceSummary.microUSD(fromDecimal: veniceMode.credit?.usd)
        }
        let veniceWallet = veniceMode.funds?.units ?? 0

        let arcTotal: UInt64 = {
            guard let st = arcMode.status else { return 0 }
            return st.erc20Units.units
                &+ st.gatewayArcUnits.units
                &+ st.gatewayBaseUnits.units
                &+ st.gatewayEthUnits.units
        }()

        let zkPrivateGwei = payer.withdrawal?.privateBalance ?? 0
        let zkFundingWei = payer.funding.flatMap { UInt64($0.ethBalance) } ?? 0

        return UnifiedBalanceSummary(inputs: .init(
            profile: settings.securityProfile,
            boundlessDepositMicroUSD: boundlessDeposit,
            boundlessWalletMicroUSD: boundlessWallet,
            veniceCreditMicroUSD: veniceCredit,
            veniceWalletMicroUSD: veniceWallet,
            veniceKeySaved: veniceMode.hasKey == true,
            veniceUsesKey: settings.venicePays == .key,
            arcBridgeMicroUSD: arcTotal,
            nearKeySaved: nearMode.hasKey == true,
            zkAPIPrivateGwei: zkPrivateGwei,
            zkAPIFundingWei: zkFundingWei
        ))
    }
}

/// Hero Unified Private Balance card shown in both the Funds Overview tab and
/// `Settings → Private Cloud → Wallets`.
struct UnifiedBalanceCard: View {
    let summary: UnifiedBalanceSummary
    var primaryActionTitle: String? = nil
    var primaryAction: (() -> Void)? = nil

    private var subtitleText: String {
        if summary.readyProviderCount == 0 {
            return "No private cloud balance loaded yet — fund any rail below or chat free with Local AI ($0)."
        }
        let plural = summary.readyProviderCount == 1 ? "provider" : "providers"
        return "Spendable across \(summary.readyProviderCount) private cloud \(plural). All keys stay on this Mac only."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text("Unified Private Balance")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .textCase(.uppercase)
                Text("Self-Custodial")
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(.green)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1)
                    .background(Color.green.opacity(0.13), in: Capsule())
                Spacer(minLength: 8)
                if let primaryActionTitle, let primaryAction {
                    Button(primaryActionTitle, action: primaryAction)
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                }
            }

            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(summary.formattedTotalUSD)
                    .font(.system(size: 30, weight: .semibold, design: .rounded).monospacedDigit())
                    .foregroundStyle(.primary)

                if let ethText = summary.zkAPIETHText {
                    Text("+ \(ethText) (zkAPI)")
                        .font(.callout.weight(.medium).monospacedDigit())
                        .foregroundStyle(.purple)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Color.purple.opacity(0.14), in: Capsule())
                }

                if summary.nearReady {
                    Label("NEAR AI Ready", systemImage: "checkmark.seal.fill")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.teal)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Color.teal.opacity(0.14), in: Capsule())
                }
                Spacer(minLength: 0)
            }

            Text(subtitleText)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            if summary.isLowBalance {
                Label("Running low — consider topping up $5–$20 on your preferred rail.", systemImage: "exclamationmark.circle.fill")
                    .font(.caption)
                    .foregroundStyle(.orange)
            } else if summary.exceedsBetaGuidance {
                Label("Beta reminder: keep cloud wallet balances small ($5–$20) and keep an encrypted .cloakvault backup.", systemImage: "shield.lefthalf.filled")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
        }
        .padding(.vertical, 4)
    }
}
