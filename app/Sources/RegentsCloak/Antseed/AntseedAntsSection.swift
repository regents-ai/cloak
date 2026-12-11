import CloakAntseed
import SwiftUI

/// ANTS: balances, staked positions, seller pools to stake with, rewards and Antseed's own dashboard.
struct AntseedAntsSection: View {
    fileprivate enum Lock: Identifiable {
        case stake(AntseedPools.Pool), extend(AntseedPositions.Position)
        var id: String { switch self { case .stake(let pool): "stake \(pool.id)"; case .extend(let position): "extend \(position.id)" } }
    }

    let mode: AntseedMode; let confirm: (AntseedConfirm) -> Void
    @State private var lock: Lock?; @State private var leaving: Int?; @State private var acceptBurn = false

    @State private var previewID: UUID?
    @State private var positionLimit = 20
    @State private var poolLimit = 20

    private var epochs: ClosedRange<Int> {
        let low = max(1, mode.positions?.config?.minStakeEpochs ?? 1), high = min(104, mode.positions?.config?.maxStakeEpochs ?? 104)
        return low <= high ? low...high : 1...104
    }

    var body: some View {
        Section {
            if !mode.canUseWallet {
                Text("An available Antseed wallet is required. Check setup in Use.").font(.callout).foregroundStyle(.secondary)
            } else if let failure = mode.antsFailure { AntseedFailureRow(failure: failure) { Task { await mode.refreshAnts() } } }
            if let ants = mode.ants {
                LabeledContent("ANTS") { Text(AntseedFormat.token(ants.wallet?.ants, "ANTS")).monospacedDigit() }
                LabeledContent("ETH") { Text(AntseedFormat.token(ants.wallet?.eth, "ETH")).monospacedDigit() }
                if let epoch = ants.epoch?.current {
                    LabeledContent("Epoch") { Text(ants.epoch?.secondsToBoundary.map { "\(epoch) · next in \(Duration.seconds($0).formatted(.units(allowed: [.days, .hours, .minutes], width: .abbreviated, maximumUnitCount: 2)))" } ?? "\(epoch)").monospacedDigit() }
                }
                LabeledContent("Rewards") { Text(AntseedFormat.token(ants.rewards?.total, "ANTS")).monospacedDigit() }
                if ants.wallet?.canTransfer == false { Text("ANTS transfers aren't open yet.").font(.caption).foregroundStyle(.secondary) }
                ForEach(ants.notices ?? [], id: \.self) { Text($0).font(.caption).foregroundStyle(.secondary) }
            } else if mode.canUseWallet && mode.antsFailure == nil {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity).accessibilityLabel("Loading ANTS")
            }
            HStack(spacing: 8) {
                Spacer()
                AntseedPressPill(mode: mode) { $0 == .claimRewards }
                Button("Claim Rewards") {
                    confirm(AntseedConfirm(title: "Claim rewards?", message: "Your pending ANTS rewards move to your wallet. The transaction needs a little ETH on Base.", button: "Claim Rewards", action: .claimRewards, reason: "Authenticate to claim ANTS rewards."))
                }.controlSize(.small).disabled(!mode.canUseWallet || mode.ants == nil)
            }
            LabeledContent("Dashboard") {
                HStack(spacing: 8) {
                    StatusPill(mode.dashboard)
                    switch mode.dashboard {
                    case .off: Button("Open") { mode.openDashboard() }.controlSize(.small)
                    case .starting, .on: Button("Stop") { Task { await mode.stopDashboard() } }.controlSize(.small)
                    case .stopping, .outside, .failed: EmptyView()
                    }
                }
            }
            if case .failed(let failure) = mode.dashboard {
                if mode.owns(.dashboard) {
                    AntseedFailureRow(failure: failure, action: "Retry Stop") { Task { await mode.stopDashboard() } }
                } else {
                    AntseedFailureRow(failure: failure, action: "Open Again") { mode.openDashboard() }
                }
            }
        } header: {
            HStack {
                Text("Staking"); Spacer()
                if mode.loadingAnts { ProgressView().controlSize(.mini).accessibilityLabel("Loading ANTS") }
                Button("Refresh") { Task { await mode.refreshAnts() } }.controlSize(.small).disabled(!mode.canUseWallet || mode.loadingAnts)
            }
        }
        if let positions = mode.positions?.positions, !positions.isEmpty {
            Section("Positions") {
                ForEach(positions.prefix(positionLimit)) { row($0) }
                if positionLimit < positions.count { Button("Show more positions") { positionLimit += 20 } }
            }
        }
        Section("Pools") {
            if let error = mode.pools?.sourceError { AntseedFailureRow(failure: AntseedFailure("Some pools missing", detail: error)) { Task { await mode.refreshAnts() } } }
            let pools = mode.pools?.pools ?? []
            if pools.isEmpty, mode.pools != nil { Text("No seller pools yet.").font(.callout).foregroundStyle(.secondary) }
            ForEach(pools.prefix(poolLimit)) { pool in
                VStack(alignment: .leading, spacing: 2) {
                    Text(pool.profile?.name ?? "Seller \(pool.agentId)").fontWeight(.medium).fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 8) {
                        Text(poolLine(pool)).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        Spacer()
                        if pool.stakeable == false { Text("Not open for stake").font(.caption).foregroundStyle(.secondary) }
                        AntseedPressPill(mode: mode) { if case .stake(_, pool.agentId, _) = $0 { true } else { false } }
                        Button("Stake") { lock = .stake(pool) }.controlSize(.small).disabled(pool.stakeable == false)
                    }
                }
            }
            if poolLimit < pools.count { Button("Show more pools") { poolLimit += 20 } }
        }
        .onChange(of: mode.wallet) { lock = nil; leaving = nil }
        .onChange(of: mode.positions) { leaving = nil; acceptBurn = false }
        .sheet(item: $lock) { AntseedLockSheet(lock: $0, epochs: epochs, epochSeconds: mode.ants?.epoch?.epochDuration, mode: mode) }
    }

    private func row(_ position: AntseedPositions.Position) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            TMFlowLayout(spacing: 8) {
                Text("#\(position.id)").monospaced()
                if let agent = position.agentId { Text("Seller \(agent)").foregroundStyle(.secondary) }
                Text(AntseedFormat.token(position.amount, "ANTS")).monospacedDigit()
                if let state = position.state { StatusPill(state.capitalized, state.lowercased() == "active" ? .ready : .off) }
                if position.maxLocked == true { StatusPill("Max Lock", .ready) }
                if let left = position.epochsRemaining {
                    Text(left == 1 ? "1 epoch left" : "\(left) epochs left").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
            }
            TMFlowLayout(spacing: 8) {
                AntseedPressPill(mode: mode) { if case .extend(position.id, _) = $0 { true } else { false } }
                Button("Extend") { lock = .extend(position) }.controlSize(.small)
                AntseedPressPill(mode: mode) { if case .maxLock(position.id, _) = $0 { true } else { false } }
                Button(position.maxLocked == true ? "Max Lock Off" : "Max Lock") { maxLock(position) }.controlSize(.small)
                AntseedPressPill(mode: mode) { $0 == .withdrawPreview(positions: [position.id]) }
                Button("Withdraw") {
                    let request = UUID()
                    previewID = request; leaving = position.id; acceptBurn = false
                    Task { await mode.press(.withdrawPreview(positions: [position.id]), title: "Withdrawal check for #\(position.id)", reason: "", id: request) }
                }.controlSize(.small)
            }
            if leaving == position.id { withdrawal(position) }
        }
    }

    @ViewBuilder private func withdrawal(_ position: AntseedPositions.Position) -> some View {
        let check = mode.activity.first { $0.id == previewID && $0.action == .withdrawPreview(positions: [position.id]) }
        let reviewed = check?.state == .succeeded && check?.lines.isEmpty == false
        if let check, !check.lines.isEmpty {
            Text(check.lines.joined(separator: "\n")).font(.caption.monospaced()).frame(maxWidth: .infinity, alignment: .leading)
                .padding(8).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        if !reviewed {
            Text(check?.state == .running ? "Checking withdrawal…" : "A successful withdrawal check is required. Choose Withdraw to retry.")
                .font(.caption).foregroundStyle(.secondary)
        }
        TMFlowLayout(spacing: 8) {
            Toggle("I accept the early-exit burn", isOn: $acceptBurn).toggleStyle(.checkbox)
            AntseedPressPill(mode: mode) { if case .withdraw(let ids, _) = $0 { ids == [position.id] } else { false } }
            Button("Withdraw ANTS", role: .destructive) {
                confirm(AntseedConfirm(
                    title: "Withdraw position #\(position.id)?",
                    message: acceptBurn ? "The ANTS returns to your wallet. Leaving before the lock ends burns part of it, as the check above shows." : "The ANTS returns to your wallet. If the lock hasn't ended, Antseed refuses unless you accept the burn.",
                    button: "Withdraw ANTS", action: .withdraw(positions: [position.id], acceptBurn: acceptBurn), reason: "Authenticate to withdraw ANTS position \(position.id).", destructive: true))
            }.controlSize(.small)
        }.disabled(!reviewed)
    }

    private func maxLock(_ position: AntseedPositions.Position) {
        let on = position.maxLocked != true
        confirm(AntseedConfirm(
            title: on ? "Turn on Max Lock for #\(position.id)?" : "Turn off Max Lock for #\(position.id)?",
            message: on ? "Position #\(position.id) keeps the longest lock and the most reward power until you turn Max Lock off. The transaction needs a little ETH on Base." : "A full lock countdown for position #\(position.id) starts next epoch. The transaction needs a little ETH on Base.",
            button: on ? "Turn On" : "Turn Off", action: .maxLock(position: position.id, on: on), reason: "Authenticate to change Max Lock on ANTS position \(position.id)."))
    }

    private func poolLine(_ pool: AntseedPools.Pool) -> String {
        var parts = ["Staked \(AntseedFormat.token(pool.activeStake, "ANTS"))"]
        if let bps = pool.powerShareBps { parts.append("Share \((Double(bps) / 10_000).formatted(.percent.precision(.fractionLength(0...2))))") }
        if let reward = pool.projectedRewardPer1kPower ?? pool.lastEpochRewardPer1kPower { parts.append("Reward \(AntseedFormat.token(reward, "ANTS")) per 1k power") }
        if let yours = pool.yourStake, yours != "0" { parts.append("Yours \(AntseedFormat.token(yours, "ANTS"))") }
        return parts.joined(separator: " · ")
    }
}

/// Stake with a seller, or extend a position. The primary button states the lock, then Touch ID or the Mac password follows.
private struct AntseedLockSheet: View {
    let lock: AntseedAntsSection.Lock; let epochs: ClosedRange<Int>; let epochSeconds: Int?; let mode: AntseedMode
    @Environment(\.dismiss) private var dismiss; @State private var amount = ""; @State private var count: Int?

    var body: some View {
        let count = count ?? epochs.lowerBound, valid = AntseedAction.amount(amount, decimals: 18)
        VStack(alignment: .leading, spacing: 14) {
            switch lock {
            case .stake(let pool):
                Text("Stake ANTS").font(.headline)
                LabeledContent("Seller") { Text(pool.profile?.name ?? "Seller \(pool.agentId)") }
                LabeledContent("Amount") { HStack(spacing: 6) { TextField("Amount", text: $amount, prompt: Text("100")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 140); Text("ANTS").foregroundStyle(.secondary) } }
            case .extend(let position):
                Text("Extend #\(position.id)").font(.headline)
            }
            Stepper(value: Binding(get: { count }, set: { self.count = $0 }), in: epochs) { Text(length(count)).monospacedDigit() }
            Text(consequence(count, valid)).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Spacer()
                if case .stake = lock, valid == nil { Text("Enter an ANTS amount").font(.caption).foregroundStyle(.secondary) }
                Button("Cancel", role: .cancel) { dismiss() }
                Button(button(valid)) {
                    switch lock {
                    case .stake(let pool):
                        guard let valid else { return }
                        Task { await mode.press(.stake(ants: valid, agent: pool.agentId, epochs: count), title: "Stake \(valid) ANTS", reason: "Authenticate to stake \(valid) ANTS for \(count) epochs.") }
                    case .extend(let position):
                        Task { await mode.press(.extend(position: position.id, epochs: count), title: "Extend #\(position.id)", reason: "Authenticate to extend ANTS position \(position.id).") }
                    }
                    dismiss()
                }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled({ if case .stake = lock { valid == nil } else { false } }())
            }
        }
        .padding(20).frame(width: 400)
    }

    private func length(_ count: Int) -> String {
        let label = count == 1 ? "1 epoch" : "\(count) epochs"
        guard let epochSeconds, epochSeconds > 0, epochSeconds <= Int.max / count else { return label }
        return "\(label) · about \(Duration.seconds(count * epochSeconds).formatted(.units(allowed: [.weeks, .days], width: .wide, maximumUnitCount: 1)))"
    }

    private func consequence(_ count: Int, _ valid: String?) -> String {
        switch lock {
        case .stake(let pool): "\(valid ?? "Your") ANTS stays locked with \(pool.profile?.name ?? "Seller \(pool.agentId)") for \(count) epochs. Leaving early burns part of it. The transaction needs a little ETH on Base."
        case .extend(let position): "Position #\(position.id) stays locked \(count) epochs longer. Leaving early burns part of it. The transaction needs a little ETH on Base."
        }
    }

    private func button(_ valid: String?) -> String {
        switch lock {
        case .stake: valid.map { "Stake \($0) ANTS" } ?? "Stake"
        case .extend: "Extend"
        }
    }
}
