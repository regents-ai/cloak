import CloakChat
import CloakSupervisor
import SwiftUI

/// Projects Cloak's self-custodial rails into a `UnifiedBalanceSummary` with zero extra network calls.
@MainActor
enum UnifiedBalanceBuilder {
    static func snapshot(
        settings: AppSettings, wallet: Wallet, veniceMode: VeniceMode,
        surplusMode: SurplusMode? = nil, arcMode: ArcMode, payer: Payer, nearMode: NearMode
    ) -> UnifiedBalanceSummary {
        let boundlessDeposit = (wallet.look?.deposit).flatMap { $0.gone == true ? nil : $0.left.units } ?? 0
        let base = AppDelegate.current?.boundless
        let referenced = [veniceMode.presence.address, surplusMode?.presence.address].compactMap { $0?.lowercased() }
        let isShared = base?.payer.map { referenced.contains($0.lowercased()) } ?? false
        let keyAccount = veniceMode.keyAccount
        let arcTotal = arcMode.status.map { $0.erc20Units.units &+ ($0.gatewayArcUnits?.units ?? 0) &+ ($0.gatewayBaseUnits?.units ?? 0) &+ ($0.gatewayEthUnits?.units ?? 0) } ?? 0
        return UnifiedBalanceSummary(inputs: .init(
            profile: settings.effectiveSecurityProfile,
            boundlessDepositMicroUSD: boundlessDeposit,
            boundlessWalletMicroUSD: wallet.look?.balance.units ?? 0,
            boundlessReadFailed: wallet.look == nil && wallet.readStop != nil,
            boundlessBaseMicroUSD: base?.rail == .base && !isShared ? base?.balance : nil,
            veniceCreditMicroUSD: settings.venicePays == .wallet ? UnifiedBalanceSummary.microUSD(fromDecimal: veniceMode.credit?.usd) : 0,
            veniceWalletMicroUSD: veniceMode.funds?.units ?? 0,
            veniceKeySaved: veniceMode.hasKey == true,
            veniceUsesKey: settings.venicePays == .key,
            veniceAccountDIEMMicroUSD: keyAccount?.diem.map { UnifiedBalanceSummary.microUSD(fromDecimal: $0) },
            veniceAccountUSDMicroUSD: keyAccount?.usd.map { UnifiedBalanceSummary.microUSD(fromDecimal: $0) },
            veniceAccountBundledMicroUSD: keyAccount?.bundledCredits.map { UnifiedBalanceSummary.microUSD(fromDecimal: $0) },
            veniceAccountAccessPermitted: keyAccount?.canSpend,
            veniceAccountExpired: keyAccount?.isExpired() ?? false,
            veniceAccountCheckFailed: keyAccount == nil && veniceMode.keyAccountStop != nil,
            surplusCreditMicroUSD: settings.surplusPays == .key ? UnifiedBalanceSummary.microUSD(fromDecimal: surplusMode?.keyAccount?.usd) : 0,
            surplusWalletMicroUSD: surplusMode?.funds?.units ?? 0,
            surplusKeySaved: surplusMode?.hasKey == true,
            surplusUsesKey: settings.surplusPays == .key,
            arcBridgeMicroUSD: arcTotal,
            nearKeySaved: nearMode.hasKey == true,
            nearKeyRejected: nearMode.keyVerification == .rejected,
            zkAPIPrivateGwei: payer.withdrawal?.privateBalance ?? 0,
            zkAPIFundingGwei: UnifiedBalanceSummary.gwei(fromWeiString: payer.funding?.ethBalance),
            zkAPIDepositExpired: payer.band(at: .now) == .due,
            zkAPIDepositClosed: payer.state == .taken,
            zkAPIReadFailed: payer.state == .unread && payer.readStop != nil))
    }
}

struct UnifiedBalanceCard: View {
    let summary: UnifiedBalanceSummary
    var primaryActionTitle: String? = nil
    var primaryActionBusy: Bool = false
    var lastRefreshedAt: Date? = nil
    var arrivalTarget: ArrivalTarget? = nil
    var primaryAction: (() -> Void)? = nil
    var embeddedInForm: Bool = true
    @ScaledMetric(relativeTo: .title) private var totalSize: CGFloat = 24

    private var isETHOnly: Bool { summary.chains.count == 1 && summary.chains.first?.id == .ethereum }
    private var totalHeadline: String { isETHOnly ? "Total: \(UnifiedBalanceSummary.formatETH(gwei: summary.totalZkAPIGwei))" : "Total: \(summary.formattedTotalUSD)" }

    var body: some View {
        if embeddedInForm {
            Section { contentRows }
        } else {
            VStack(alignment: .leading, spacing: 10) { contentRows }
                .padding(14)
                .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
        }
    }

    @ViewBuilder private var contentRows: some View {
            let headline = HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(totalHeadline)
                    .font(.system(size: totalSize, weight: .semibold, design: .rounded).monospacedDigit())
                    .foregroundStyle(.primary).lineLimit(1).minimumScaleFactor(0.75)
                if !isETHOnly, let ethText = summary.zkAPIETHText {
                    Text("+ \(ethText)").font(.callout.weight(.medium).monospacedDigit()).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.8)
                }
            }
            let updatedView = Group {
                if let lastRefreshedAt, !primaryActionBusy, CloakDateFormat.isPlausible(lastRefreshedAt) {
                    Text("Updated \(lastRefreshedAt.formatted(date: .omitted, time: .standard))")
                        .font(.caption2.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1).fixedSize(horizontal: true, vertical: false)
                }
            }
            let actionButton = Group {
                if let primaryActionTitle, let primaryAction {
                    let btn = Button(action: primaryAction) {
                        HStack(spacing: 5) {
                            if primaryActionBusy { ProgressView().controlSize(.mini) }
                            Text(primaryActionBusy ? "Refreshing…" : primaryActionTitle).lineLimit(1)
                        }
                    }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(primaryActionBusy)
                    if let arrivalTarget { btn.arrivalPulse(arrivalTarget, cornerRadius: 7) } else { btn }
                }
            }
            let trailing = HStack(spacing: 8) { updatedView; actionButton }
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    headline.fixedSize(horizontal: true, vertical: false)
                    Spacer(minLength: 8); trailing.fixedSize(horizontal: true, vertical: false)
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(totalHeadline).font(.system(size: totalSize, weight: .semibold, design: .rounded).monospacedDigit()).foregroundStyle(.primary).lineLimit(1).minimumScaleFactor(0.75)
                    HStack(spacing: 8) {
                        if !isETHOnly, let ethText = summary.zkAPIETHText { Text("+ \(ethText)").font(.callout.weight(.medium).monospacedDigit()).foregroundStyle(.secondary).lineLimit(1).fixedSize(horizontal: true, vertical: false) }
                        Spacer(minLength: 4); trailing.fixedSize(horizontal: true, vertical: false)
                    }
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(totalHeadline).font(.system(size: totalSize, weight: .semibold, design: .rounded).monospacedDigit()).foregroundStyle(.primary).lineLimit(1).minimumScaleFactor(0.75)
                    if !isETHOnly, let ethText = summary.zkAPIETHText { Text("+ \(ethText)").font(.callout.weight(.medium).monospacedDigit()).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.8) }
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, minSpacer: 6, trailingWrap: .trailing) { updatedView } trailing: { actionButton }
                }
            }
            .padding(.vertical, 4)

            ForEach(summary.chains) { chain in
                let labelBlock = VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 6) {
                        Text(chain.name).font(.callout.weight(.medium))
                        Text(chain.assetLabel).font(.caption).foregroundStyle(.secondary)
                    }
                    if let detail = chain.detailText {
                        Text(detail).font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                let amountStyle = Text(chain.amountText)
                    .font(.callout.monospacedDigit().weight(chain.hasBalance ? .semibold : .regular))
                    .foregroundStyle(chain.hasBalance ? .primary : .secondary)
                    .lineLimit(1)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 10) {
                        labelBlock.frame(minWidth: 120, idealWidth: 160, maxWidth: .infinity, alignment: .leading)
                        amountStyle.fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        labelBlock
                        amountStyle.minimumScaleFactor(0.8)
                    }
                }
                .padding(.vertical, 1)
            }

            if summary.isLowBalance {
                Label("Running low — consider topping up $5–$20 on your preferred chain.", systemImage: "exclamationmark.circle.fill")
                    .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            } else if summary.exceedsBetaGuidance {
                Label("Beta reminder: keep cloud wallet balances small ($5–$20) and keep an encrypted .cloakvault backup.", systemImage: "shield.lefthalf.filled")
                    .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
    }
}
