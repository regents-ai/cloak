import AppKit
import CloakChat
import SwiftUI

struct VWallet: View {
    let payer: Payer; @Bindable var settings: AppSettings; let running: Bool
    @State private var depositText = "10"; @State private var transferDestination = ""; @State private var transferAmount = ""

    var body: some View {
        let isFailedNonTransfer: Bool = if case .failed = payer.state { payer.stopTarget != .transfer } else { false }
        if let stop = payer.stop, payer.stopTarget == nil || payer.state == .unread || isFailedNonTransfer {
            Section { PressStopRow(payer: payer, stop: stop) }.id("v-stop-banner")
        } else if let stop = payer.readStop {
            Section { ReadStopRow(payer: payer, stop: stop) }
        }
        switch payer.state {
        case .unread:
            if running, payer.readStop == nil {
                Section {
                    HStack(spacing: 10) {
                        ProgressView().controlSize(.small)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Reading Anon Inference wallet over Tor…").font(.callout.weight(.medium))
                            Text("Loading Ethereum address, balance, and deposit.").font(.caption).foregroundStyle(.secondary)
                        }
                    }.padding(.vertical, 2)
                }
            }
        case .failed(let fault):
            Section { Failed(payer: payer, fault: fault) }
            if let funding = payer.funding { AddressSection(payer: payer, funding: funding, securityProfile: settings.securityProfile, destination: $transferDestination, amount: $transferAmount) }
        default:
            if let funding = payer.funding { AddressSection(payer: payer, funding: funding, securityProfile: settings.securityProfile, destination: $transferDestination, amount: $transferAmount) }
            DepositSection(payer: payer, settings: settings, depositText: $depositText)
            ModelSection(payer: payer, settings: settings)
        }
    }
}

private struct AddressSection: View {
    let payer: Payer; let funding: FundingStatus; let securityProfile: SecurityProfile
    @Binding var destination: String; @Binding var amount: String; @State private var onRampTarget: CardOnRamp.Target?
    private static let only = "Send ETH on Ethereum Mainnet only — other assets can't be recovered."

    var body: some View {
        Section {
            WalletAddressRow(address: funding.address, qrWarning: Self.only)
            LabeledContent("Asset", value: "ETH · Ethereum Mainnet")
            Only(words: Self.only)
            LabeledContent("Wallet Balance") { Text(Ether.text(wei: funding.ethBalance) ?? "—").monospacedDigit() }
            Text("Step 1: Send ETH here on Ethereum Mainnet. Step 2: Move ETH into your deposit below to unlock unlinkable one-time keys.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let r = payer.returning, r.phase == "return_pending" {
                LabeledContent("Pending") { HStack(spacing: 4) { ProgressView().controlSize(.small); if let h = r.transactionHash { Hash(h) } } }
            } else if let r = payer.returning, r.phase == "reverted" {
                Label("The last ETH transfer reverted on-chain. Your balance minus gas stays in this wallet.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            if let stop = payer.stop, payer.stopTarget == .transfer { PressStopRow(payer: payer, stop: stop).id("v-stop-banner") }
            if let review = payer.review, case .transfer = review {
                ReviewRows(payer: payer, review: review)
            } else {
                let leadingPart = HStack(spacing: 8) {
                    if CardOnRamp.isConfigured && securityProfile == .privateCloud {
                        Button { onRampTarget = .ethereumETH(address: funding.address) } label: { Label("Add ETH", systemImage: "creditcard") }.buttonStyle(.cloakProminent).fixedSize()
                    }
                    if payer.activity == .quotingTransfer { ProgressView().controlSize(.small); Text("Fetching transfer quote over Tor…").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                }
                let trailingPart = HStack(spacing: 8) {
                    if let block = payer.transferBlock, payer.activity != .quotingTransfer { Text(block.words).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    TransferButton(payer: payer, balance: funding.ethBalance, destination: $destination, amount: $amount).fixedSize().disabled(payer.transferBlock != nil || payer.activity != nil)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { leadingPart; Spacer(minLength: 8); trailingPart }
                    VStack(alignment: .leading, spacing: 8) { leadingPart; HStack { Spacer(minLength: 0); trailingPart } }
                }
            }
        } header: { Text("ETH Wallet") } footer: {
            Text("Beta: keep working balances small. This Ethereum Mainnet wallet stays encrypted on this Mac only (not synced to iCloud) and has no separate seed export — withdraw ETH before wiping or switching Macs, or funds will be permanently lost. [Wallet security & recovery](https://regents.sh/docs/cloak/wallets).").foregroundStyle(.secondary)
        }.sheet(item: $onRampTarget) { target in CardOnRampSheet(target: target) { payer.follow() } }
    }
}

private struct TransferButton: View {
    let payer: Payer; let balance: String; @Binding var destination: String; @Binding var amount: String
    @State private var open = false; @State private var wrong: Wrong?
    private enum Wrong: String {
        case address = "Enter an Ethereum address: 0x and 40 characters."
        case amount = "Enter an amount in ETH, such as 0.005."
        case tooMuch = "That's more than the balance."
    }
    var body: some View {
        Button("Transfer…") { open = true }.tip("Sends ETH from this wallet to an address you type.").popover(isPresented: $open, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 8) {
                Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 8, verticalSpacing: 8) {
                    GridRow { Text("To"); TextField("To", text: $destination, prompt: Text("0x…")).font(.body.monospaced()).textFieldStyle(.roundedBorder).frame(minWidth: 260, idealWidth: 360, maxWidth: 400).accessibilityLabel("Recipient Ethereum address") }
                    GridRow {
                        Text("Amount")
                        HStack(spacing: 8) {
                            TextField("Amount", text: $amount, prompt: Text("0.0")).monospacedDigit().textFieldStyle(.roundedBorder).frame(minWidth: 120, idealWidth: 160).accessibilityLabel("Amount in ETH")
                            Text("ETH").foregroundStyle(.secondary)
                            Button("Max") { amount = Ether.exact(wei: balance) ?? "" }.fixedSize().tip("All of the balance, less the fee.")
                        }
                    }
                }.labelsHidden().onSubmit(review)
                if let wrong { Text(wrong.rawValue).font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                Text("Beta: Ethereum Mainnet transfers are irreversible. Double-check the recipient address before confirming.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack { Spacer(); Button("Review", action: review).keyboardShortcut(.defaultAction).fixedSize() }
            }.padding(16)
        }
    }
    private func review() {
        let to = destination.trimmingCharacters(in: .whitespacesAndNewlines)
        guard to.wholeMatch(of: /0x[0-9a-fA-F]{40}/) != nil else { wrong = .address; return }
        guard let wei = Ether.wei(eth: amount.trimmingCharacters(in: .whitespaces)) else { wrong = .amount; return }
        let plain = Locale(identifier: "en_US_POSIX")
        if let asked = Decimal(string: wei, locale: plain), let held = Decimal(string: balance, locale: plain), asked > held { wrong = .tooMuch; return }
        wrong = nil; open = false; Task { await payer.quoteTransfer(to: to, wei: wei == balance ? "" : wei) }
    }
}

private struct DepositSection: View {
    let payer: Payer; @Bindable var settings: AppSettings; @Binding var depositText: String
    var body: some View {
        Section("Deposit") {
            if let stop = payer.stop, payer.stopTarget == .deposit || payer.stopTarget == .withdrawal { PressStopRow(payer: payer, stop: stop).id("v-stop-banner") }
            switch payer.state {
            case .none:
                LabeledContent("Active Deposit") {
                    HStack(spacing: 6) { Text("$0.00").font(.title3.weight(.semibold)).monospacedDigit(); Text("· None yet").font(.callout).foregroundStyle(.secondary) }
                }
                Text(payer.transferBlock == .nothingToTransfer
                    ? "Send ETH to your wallet above first, then deposit ETH here to unlock unlinkable one-time keys."
                    : "Moves ETH from your wallet above into the Anon Inference vault. Chats spend from this deposit using fresh one-time keys, and unused ETH can be withdrawn back to your wallet anytime within 30 days.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if let review = payer.review, case .deposit = review { ReviewRows(payer: payer, review: review) } else { Amount(payer: payer, text: $depositText) }
            case .depositing(let s):
                Moving(symbol: "arrow.down.circle", title: s == "reverted" ? "Deposit Reverted" : "Depositing", help: Self.stage(s), hash: payer.funding?.transactionHash)
                if s == "reverted" {
                    HStack {
                        Text("The last deposit reverted on-chain. Reset and request a new quote to try again.").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        Spacer(); Button("Try Again") { Task { await payer.retry() } }.controlSize(.small).disabled(payer.activity != nil)
                    }
                }
            case .ready, .settling: Held(payer: payer, settings: settings)
            case .withdrawing(let phase):
                Moving(symbol: "arrow.up.circle", title: "Withdrawing", help: Self.phase(phase), hash: payer.withdrawal?.transactionHash)
                if let dest = payer.withdrawal?.destination { LabeledContent("To") { Text(dest).font(.body.monospaced()).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(dest) } }
                if ["quoted", "waiting_settlement", "waiting_funds", "reverted"].contains(phase) { WithdrawRow(payer: payer, prominent: true, confirmBeforeQuote: false) }
            case .taken: Text("This deposit was closed on the chain. Any ETH still in the wallet above can still be transferred out.").foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            case .unread, .failed: EmptyView()
            }
        }
    }
    private static func stage(_ s: String) -> String {
        switch s { case "fee_wait": "Waiting for ETH for the fee."; case "finalizing": "Waiting for final confirmation."; case "activating": "Activating the deposit."; case "failed_finalizing": "Deposit reverted on-chain — waiting for finality."; case "reverted": "Deposit reverted on-chain. Press Try Again to reset and quote again."; default: "Submitted. Waiting for confirmation." }
    }
    private static func phase(_ p: String) -> String {
        switch p { case "waiting_settlement": "Waiting for the last request to settle."; case "waiting_funds": "Waiting for ETH for the fee."; case "confirming": "Confirming with the service."; case "withdrawal_pending": "Submitted. Waiting for confirmation."; case "reverted": "Last withdrawal reverted on-chain. Request a new quote to try again."; default: "Quoted. Review it to withdraw." }
    }
}

private struct Moving: View {
    let symbol, title, help: String; let hash: String?
    var body: some View { LabeledContent { if let hash { Hash(hash) } } label: { Label(title, systemImage: symbol).tip(help).accessibilityHint(help) } }
}

private struct Held: View {
    let payer: Payer; @Bindable var settings: AppSettings; @State private var notifPermission: ExpiryNotificationPermission = .notDetermined
    var body: some View {
        let queue = payer.queue
        TimelineView(.everyMinute) { ctx in
            let band = payer.band(at: ctx.date)
            LabeledContent {
                if let bal = payer.withdrawal?.privateBalance { Text(Ether.text(gwei: bal)).font(.title3.weight(.semibold)).monospacedDigit() }
            } label: {
                let (sym, words) = if queue.held || (payer.state == .settling && !queue.sending) { ("clock", "Settling the last request.") }
                    else if queue.sending { ("arrow.up.circle", queue.waiting == 0 ? "1 sending" : "1 sending, \(queue.waiting) waiting") }
                    else { ("checkmark.circle", "Ready") }
                Label("Balance", systemImage: sym).tip(words).accessibilityValue(words)
            }
            if let checkedAt = payer.checkedAt {
                LabeledContent("Verified") { Text(VeniceAccountCreditSection.freshnessText(checkedAt: checkedAt, now: ctx.date)).font(.caption).foregroundStyle(.secondary) }
            }
            if let expiry = payer.expiry {
                LabeledContent {
                    HStack(spacing: 6) {
                        Text(expiry.formatted(date: .abbreviated, time: .shortened))
                        if let cd = payer.expiryCountdownText(now: ctx.date) { Text("(\(cd))").font(.caption).foregroundStyle(band == .due ? .red : (band == .near ? .orange : .secondary)).monospacedDigit() }
                    }
                } label: {
                    HStack(spacing: 2) { Text("Expires"); InfoButton("About Expiry", note: "After this date the service's operator can claim the deposit, spent or not. Cloak notifies you at 10 days, 5 days, 2 days, and 24 hours before expiry — withdraw before then.") }
                }
                LabeledContent("Expiry Alerts") {
                    HStack(spacing: 8) {
                        notifPermission.pill.fixedSize()
                        if notifPermission == .notDetermined {
                            Button("Enable Alerts") { Task { notifPermission = await ExpiryNotificationPermission.requestAndSchedule(for: expiry) } }
                                .controlSize(.small).fixedSize().tip("Request macOS notification permission for 10, 5, 2-day and 24-hour expiry reminders.")
                        } else if notifPermission == .denied {
                            Button("System Settings…") { ExpiryNotificationPermission.openSystemNotificationSettings() }.controlSize(.small).fixedSize()
                        } else if notifPermission == .unavailable {
                            Text(ExpiryNotificationPermission.lastError ?? "Unavailable on this build").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                Toggle("Auto-withdraw 3 days before expiry", isOn: $settings.autoWithdrawBeforeExpiry).tip("Automatically withdraws unspent ETH back to your wallet 3 days before expiry while Cloak is open and running.")
                if band == .near { Label("Expires \(expiry.formatted(.dateTime.day().month())). Withdraw before then.", systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                else if band == .due { Label("Expired. Withdraw now.", systemImage: "exclamationmark.octagon.fill").foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
            }
            Text("Turns spend from this deposit automatically using fresh one-time keys. To add more ETH, withdraw first and make a new deposit.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            WithdrawRow(payer: payer, prominent: band == .near || band == .due, confirmBeforeQuote: true)
        }
        .task {
            notifPermission = await ExpiryNotificationPermission.check()
            for await _ in NotificationCenter.default.notifications(named: NSApplication.didBecomeActiveNotification) { notifPermission = await ExpiryNotificationPermission.check() }
        }
    }
}

private struct WithdrawRow: View {
    let payer: Payer; let prominent, confirmBeforeQuote: Bool
    var body: some View {
        if let review = payer.review, case .withdrawal = review { ReviewRows(payer: payer, review: review) }
        else if confirmBeforeQuote, let preview = payer.withdrawalPreview { WithdrawalPreviewRows(payer: payer, preview: preview) }
        else {
            let previewing = payer.activity == .previewingWithdrawal, quoting = payer.activity == .quotingWithdrawal, busy = previewing || quoting
            let statusPart = Group {
                if busy { HStack(spacing: 8) { ProgressView().controlSize(.small); Text(previewing ? "Estimating Ethereum gas fee over Tor…" : "Preparing withdrawal quote over Tor…").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
                else if let block = payer.withdrawBlock { Text(block.words).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            }
            let rawBtn = Button(previewing ? "Estimating…" : quoting ? "Quoting…" : "Withdraw") {
                Task { if confirmBeforeQuote { await payer.previewWithdrawal() } else { await payer.quoteWithdrawal() } }
            }.fixedSize().tip("Checks live Ethereum gas fees before starting a withdrawal.").disabled(payer.withdrawBlock != nil || payer.activity != nil)
            let withdrawBtn = Group { if prominent { rawBtn.buttonStyle(.cloakProminent) } else { rawBtn } }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { statusPart; Spacer(minLength: 8); withdrawBtn }
                VStack(alignment: .leading, spacing: 8) { statusPart; HStack { Spacer(minLength: 0); withdrawBtn } }
            }
        }
    }
}

private struct WithdrawalPreviewRows: View {
    let payer: Payer; let preview: WithdrawalFeeEstimate
    var body: some View {
        let block = payer.previewBlock(preview), quoting = payer.activity == .quotingWithdrawal
        Group {
            if let bal = payer.withdrawal?.privateBalance { LabeledContent("Amount") { Text(Ether.text(gwei: bal)).monospacedDigit() } }
            if let dest = payer.funding?.address { LabeledContent("To") { Text(dest).font(.body.monospaced()).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(dest) } }
            LabeledContent("Estimated Fee") { Text(Ether.text(wei: preview.feeReserveWei).map { "Up to \($0)" } ?? "—").monospacedDigit() }
            VStack(alignment: .leading, spacing: 8) {
                if let block, !quoting {
                    let note: String = if case .needs(let sf) = block, let eth = Ether.text(wei: NSDecimalNumber(decimal: sf).stringValue) {
                        "Your wallet needs at least \(eth) more ETH for Ethereum gas before starting a withdrawal. Your deposit is still active for chat."
                    } else { "\(block.words) Your deposit is still active for chat." }
                    Label(note, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                } else if !quoting {
                    Text("Starting withdrawal reserves this deposit and pauses Anon Inference spending until the withdrawal completes. Canceling now keeps your deposit active.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                let actionButtons = HStack(spacing: 8) {
                    Button("Cancel", action: payer.cancelReview).fixedSize().disabled(quoting)
                    Button(quoting ? "Preparing…" : "Start Withdrawal") { Task { await payer.quoteWithdrawal() } }.buttonStyle(.cloakProminent).fixedSize().disabled(quoting || block != nil || payer.activity != nil)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        if quoting { ProgressView().controlSize(.small); Text("Preparing withdrawal proof & quote over Tor…").font(.callout).foregroundStyle(.secondary) }
                        Spacer(minLength: 8); actionButtons
                    }
                    VStack(alignment: .leading, spacing: 8) {
                        if quoting { HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Preparing withdrawal proof & quote over Tor…").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
                        HStack { Spacer(minLength: 0); actionButtons }
                    }
                }
            }.id("v-withdrawal-preview-actions")
        }
    }
}

private struct Amount: View {
    let payer: Payer; @Binding var text: String; @State private var wrong = false
    var body: some View {
        let dollars = Self.dollars(text)
        let presets = ForEach(["5", "10", "20"], id: \.self) { p in
            Button("$\(p)") { text = p; wrong = false }.controlSize(.small).buttonStyle(.cloakPush).fixedSize().tint(text == p ? .accentColor : nil)
        }
        let fieldGroup = HStack(spacing: 6) {
            Text("$").foregroundStyle(.secondary)
            TextField("Amount", text: $text, prompt: Text("10")).labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit()
                .accessibilityLabel("Deposit amount in US dollars").frame(minWidth: 72, maxWidth: 110)
                .onSubmit { if payer.depositBlock == nil && payer.activity == nil { deposit() } }.onChange(of: text) { wrong = false }
        }
        ViewThatFits(in: .horizontal) {
            LabeledContent("Amount") { HStack(spacing: 6) { presets; fieldGroup.padding(.leading, 4) } }
            VStack(alignment: .leading, spacing: 6) {
                Text("Amount")
                HStack(spacing: 8) { TMFlowLayout(spacing: 6) { presets }; Spacer(minLength: 4); fieldGroup }
            }
        }
        Text("Start with $5–$10 ($5 unlocks up to Tier 25 models; $10+ gives room for multiple flagship turns). Keep a small ETH buffer in your wallet for withdrawal gas. Beta · 30-day protocol limit: untouched Anon Inference deposits expire after 30 days at the protocol layer and can be claimed by the operator — withdraw unused ETH before day 30. [Wallet security & 30-day limit](https://regents.sh/docs/cloak/wallets).")
            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        if wrong { Text("Enter an amount in dollars, like 10.").foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
        else if let dollars, dollars > 50 { Text("Over $50. Deposit only what you'll spend.").foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
        let quoting = payer.activity == .quotingDeposit
        let quoteBtn = Button(quoting ? "Quoting…" : "Get Deposit Quote", action: deposit)
            .fixedSize().tip("Shows what the deposit and Ethereum fee cost in ETH before anything is sent.").disabled(payer.depositBlock != nil || payer.activity != nil)
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                if quoting { ProgressView().controlSize(.small); Text("Fetching ETH quote over Tor…").font(.callout).foregroundStyle(.secondary) }
                Spacer(minLength: 8)
                if let block = payer.depositBlock, !quoting { Text(block.words).foregroundStyle(.secondary) }
                quoteBtn
            }
            VStack(alignment: .leading, spacing: 8) {
                if quoting { HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Fetching ETH quote over Tor…").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
                else if let block = payer.depositBlock { Text(block.words).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                HStack { Spacer(minLength: 0); quoteBtn }
            }
        }
    }
    private func deposit() {
        guard let dollars = Self.dollars(text), dollars > 0, dollars <= 1_000_000 else { wrong = true; return }
        wrong = false; var micro = dollars * 1_000_000, whole = Decimal(); NSDecimalRound(&whole, &micro, 0, .plain)
        Task { await payer.quoteDeposit(microUSD: NSDecimalNumber(decimal: whole).uint64Value) }
    }
    private static func dollars(_ text: String) -> Decimal? {
        let typed = text.trimmingCharacters(in: .whitespaces).replacing("$", with: "")
        guard typed.wholeMatch(of: /[0-9]+(\.[0-9]{0,6})?/) != nil else { return nil }
        return Decimal(string: typed, locale: Locale(identifier: "en_US_POSIX"))
    }
}

private struct ReviewRows: View {
    let payer: Payer; let review: Payer.Review
    var body: some View {
        let quote = review.quote
        Group {
            switch review {
            case .deposit(_, let microUSD):
                LabeledContent("Amount") { Text((Decimal(quote.inputMicroUsd ?? microUSD) / 1_000_000).formatted(.currency(code: "USD"))).monospacedDigit() }
                LabeledContent("Deposit") { Text(Ether.text(wei: quote.principalWei) ?? "—").monospacedDigit() }
            case .withdrawal: LabeledContent("Amount") { Text(Ether.text(gwei: quote.amount)).monospacedDigit() }
            case .transfer: LabeledContent("Amount") { Text(Ether.text(wei: quote.principalWei) ?? "—").monospacedDigit() }
            }
            if let dest = quote.destination { LabeledContent("To") { Text(dest).font(.body.monospaced()).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(dest) } }
            LabeledContent("Fee") { Text(cost(wei: quote.requiredFeeWei).map { "Up to \($0)" } ?? "—").monospacedDigit() }
            LabeledContent("Total") { Text(cost(wei: quote.requiredTotalWei) ?? "—").monospacedDigit() }
            TimelineView(.periodic(from: .now, by: 1)) { ctx in
                let expired = quote.expired(at: ctx.date), block = payer.confirmBlock(review), busy = isQuoting || isApproving
                let statusArea = Group {
                    if isQuoting { HStack(spacing: 6) { ProgressView().controlSize(.small); Text("Refreshing quote over Tor…").font(.callout).foregroundStyle(.secondary) } }
                    else if isApproving { HStack(spacing: 6) { ProgressView().controlSize(.small); Text("Submitting on Ethereum over Tor…").font(.callout).foregroundStyle(.secondary) } }
                    else if timed {
                        if !expired {
                            HStack(spacing: 4) { Text("Quote valid for").foregroundStyle(.secondary); Text(quote.expires, style: .timer).monospacedDigit().fontWeight(.medium) }
                                .font(.callout).tip("Quotes hold for 30 seconds while ETH rate and gas are locked.")
                        } else { Label("Quote expired", systemImage: "clock.badge.exclamationmark").font(.callout).foregroundStyle(.orange) }
                    }
                }
                let actionButtons = HStack(spacing: 8) {
                    Button(isWithdrawal ? "Close" : "Cancel", action: payer.cancelReview).fixedSize().disabled(isApproving)
                    Button(isQuoting ? "Quoting…" : isApproving ? "Submitting…" : (expired ? again : title)) { Task { await payer.confirm() } }
                        .buttonStyle(.cloakProminent).fixedSize().disabled(busy || (!expired && block != nil))
                }
                VStack(alignment: .leading, spacing: 8) {
                    if !busy, timed {
                        Text(expired ? "This 30-second quote expired before confirmation. Click New Quote to fetch a fresh ETH rate and fee." : "Click \(title) before the timer runs out to sign and submit on Ethereum Mainnet.")
                            .font(.caption).foregroundStyle(expired ? .orange : .secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    if !busy, lowWithdrawGasBuffer {
                        Label("Leaves less than one transaction's gas in your wallet — keep a small ETH buffer so you can withdraw unused funds before day 30.", systemImage: "exclamationmark.triangle.fill")
                            .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    }
                    if !busy { Text(disclaimer).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) {
                            statusArea.fixedSize(horizontal: true, vertical: false)
                            Spacer(minLength: 8)
                            if let block, !busy { Text(block.words).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: true, vertical: false) }
                            actionButtons
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            statusArea
                            if let block, !busy { Text(block.words).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                            HStack { Spacer(minLength: 0); actionButtons }
                        }
                    }
                }.id("v-review-actions")
            }
        }
    }
    private func cost(wei: String) -> String? {
        guard let eth = Ether.text(wei: wei) else { return nil }
        guard let d = review.quote.dollars(wei: wei) else { return eth }
        return "\(eth), about \(d.formatted(.currency(code: "USD")))"
    }
    private var isWithdrawal: Bool { if case .withdrawal = review { true } else { false } }
    private var timed: Bool { if case .transfer = review { false } else { true } }
    private var again: String { timed ? "New Quote" : "Update Fee" }
    private var title: String { switch review { case .deposit: "Confirm Deposit"; case .withdrawal: "Confirm Withdrawal"; case .transfer: "Confirm Transfer" } }
    private var disclaimer: String {
        switch review {
        case .deposit: "Beta: irreversible Ethereum Mainnet deposit. Untouched Anon Inference deposits expire after 30 days at the protocol layer — withdraw unused ETH before day 30."
        case .transfer: "Beta: irreversible Ethereum Mainnet transfer. Verify the recipient address and fee before confirming."
        case .withdrawal: "This withdrawal is reserved and Anon Inference spending is paused until it completes. Click Confirm Withdrawal to sign and submit on Ethereum Mainnet, or Close to finish it later."
        }
    }
    private var isQuoting: Bool { switch (review, payer.activity) { case (.deposit, .quotingDeposit), (.withdrawal, .quotingWithdrawal), (.transfer, .quotingTransfer): true; default: false } }
    private var isApproving: Bool { switch (review, payer.activity) { case (.deposit, .approvingDeposit), (.withdrawal, .approvingWithdrawal), (.transfer, .approvingTransfer): true; default: false } }
    private var lowWithdrawGasBuffer: Bool {
        let p = Locale(identifier: "en_US_POSIX")
        guard case .deposit(let q, _) = review, let bt = payer.view?.chain?.balanceWei,
              let bal = Decimal(string: bt, locale: p), let tot = Decimal(string: q.requiredTotalWei, locale: p),
              let fee = Decimal(string: q.requiredFeeWei, locale: p), bal >= tot else { return false }
        return (bal - tot) < fee
    }
}

private struct Failed: View {
    let payer: Payer; let fault: String
    var body: some View {
        HStack(spacing: 8) {
            StatusPill("Stopped", .blocked).fixedSize().tip(fault).accessibilityValue(fault); Spacer()
            if payer.activity != nil { ProgressView().controlSize(.mini) }
            Button(payer.activity != nil ? "Retrying…" : "Try Again") { Task { await payer.retry() } }.fixedSize().disabled(payer.activity != nil)
        }
    }
}

private struct ModelSection: View {
    let payer: Payer; @Bindable var settings: AppSettings; @State private var stopped = false
    private struct DepositTier: Identifiable { let id: UInt64; let holdLabel, depositLabel, tierLabel, examples: String; let badge: String? }
    private static let depositTiers: [DepositTier] = [
        .init(id: 4_500_000, holdLabel: "$4.50", depositLabel: "$5+", tierLabel: "Tier 25", examples: "Claude Fable 5.2, GPT-5.6 Terra Pro, GPT-5.6 Sol Pro", badge: "Best"),
        .init(id: 3_000_000, holdLabel: "$3.00", depositLabel: "$3+", tierLabel: "Tier 5", examples: "Claude Opus 5.5, GPT-5.6 Sol, Qwen 3.8 Max Prime", badge: "Best"),
        .init(id: 2_000_000, holdLabel: "$2.00", depositLabel: "$2+", tierLabel: "Tier 3", examples: "Claude Sonnet 5.5 (default), GPT-5.6 Terra, Grok 4.7", badge: nil),
        .init(id: 1_000_000, holdLabel: "$1.00", depositLabel: "$1+", tierLabel: "Tier 1", examples: "Claude Haiku 5.5, GPT-5.6 Luna, Gemini 3.8 Flash, DeepSeek V4.1 Flash", badge: nil),
    ]
    var body: some View {
        Section {
            if let models = payer.models, let prices = payer.prices, let model = payer.model, let chosen = models.first(where: { $0.id == model }) {
                let byID = Dictionary(uniqueKeysWithValues: models.map { ($0.id, $0) })
                let rec = Payer.recommendedModels.compactMap { byID[$0] }, recIDs = Set(rec.map(\.id)), rest = models.filter { !recIDs.contains($0.id) }
                let chosenHold = Money.dollars(microUSD: chosen.cap)
                let help = "Prices per million tokens: in | out. Up to \(chosenHold) is temporarily held from your deposit while a turn runs; only actual tokens are spent and the rest stays in your deposit."
                SettingsMenuRow("Model", value: modelLabel(chosen, prices: prices), selection: Binding(get: { model }, set: { settings.vModel = $0 })) {
                    if !rec.isEmpty {
                        Section("Recommended") { ForEach(rec) { modelOption($0, prices: prices) } }
                        Section("All Models") { ForEach(rest) { modelOption($0, prices: prices) } }
                    } else { ForEach(models) { modelOption($0, prices: prices) } }
                }.tip(help).accessibilityHint(help)
                Text("Temporarily holds up to \(chosenHold) per turn while running — only actual tokens are charged; unused funds stay in your deposit.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                depositTierTable(selectedCap: chosen.cap)
            } else {
                LabeledContent("Model") {
                    if payer.models != nil, payer.prices != nil { Text("None listed").foregroundStyle(.secondary) }
                    else if stopped { HStack(spacing: 8) { Text("Couldn't load the list").foregroundStyle(.secondary); Button("Try Again") { Task { await load() } } } }
                    else { ProgressView().controlSize(.small) }
                }
                depositTierTable(selectedCap: nil)
            }
        } footer: {
            Text("A $5 deposit unlocks every model up through Tier 25 ($4.50 hold); $10+ gives room for multiple flagship turns. Powered by [Open Anonymity](https://zkapi.openanonymity.ai) ([GitHub](https://github.com/ethereum/zkapi) · [Vitalik's post](https://x.com/VitalikButerin/status/2111046730959433793)).").foregroundStyle(.secondary)
        }.task(id: payer.state == .unread) { guard payer.state != .unread else { return }; await load() }
    }
    private func modelOption(_ item: PayModel, prices: [String: PayPrice]) -> some View {
        let hold = Money.dollars(microUSD: item.cap)
        let a11y = prices[item.id]?.perMillion.map { "\(item.id), \(Money.price($0.input)) in, \(Money.price($0.output)) out, \(hold) temporary hold" } ?? "\(item.id), \(hold) temporary hold"
        return Text(modelLabel(item, prices: prices)).accessibilityLabel(a11y).tag(item.id)
    }
    private func modelLabel(_ item: PayModel, prices: [String: PayPrice]) -> String {
        let hold = Money.dollars(microUSD: item.cap)
        if let p = prices[item.id]?.perMillion { return "\(item.id): \(Money.price(p.input)) | \(Money.price(p.output)) · \(hold) hold" }
        return "\(item.id) · \(hold) hold"
    }
    private func depositTierTable(selectedCap: UInt64?) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Tiers").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            Grid(alignment: .topLeading, horizontalSpacing: 12, verticalSpacing: 6) {
                GridRow {
                    Text("Deposit").fixedSize(); Text("Hold").fixedSize(); Text("Unlocks").frame(maxWidth: .infinity, alignment: .leading)
                }.font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                Divider().gridCellUnsizedAxes(.horizontal)
                ForEach(Self.depositTiers) { t in
                    let sel = selectedCap == t.id
                    GridRow {
                        Text(t.depositLabel).font(.caption.monospacedDigit().weight(sel ? .semibold : .medium)).foregroundStyle(sel ? Color.accentColor : .primary).fixedSize()
                        Text(t.holdLabel).font(.caption.monospacedDigit()).foregroundStyle(sel ? Color.accentColor : .secondary).fixedSize()
                        VStack(alignment: .leading, spacing: 2) {
                            if let badge = t.badge {
                                Text("\(t.tierLabel) · \(badge)").font(.caption2.weight(.semibold)).padding(.horizontal, 5).padding(.vertical, 1)
                                    .background(Capsule().fill(sel ? Color.accentColor.opacity(0.22) : Color.secondary.opacity(0.14))).foregroundStyle(sel ? Color.accentColor : .primary)
                            } else { Text(t.tierLabel).font(.caption2.weight(.medium)).foregroundStyle(.secondary) }
                            Text(t.examples).font(.caption).foregroundStyle(sel ? .primary : .secondary).fixedSize(horizontal: false, vertical: true)
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }.padding(10).frame(maxWidth: .infinity, alignment: .leading).background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.primary.opacity(0.035)))
        }.padding(.top, 2)
    }
    private func load() async {
        stopped = false
        do { try await payer.loadModels(); try await payer.loadPrices() } catch { stopped = true }
    }
}

private struct Hash: View {
    let hash: String; init(_ hash: String) { self.hash = hash }
    var body: some View { HStack(spacing: 4) { Text(hash).font(.body.monospaced()).lineLimit(1).truncationMode(.middle).frame(maxWidth: 160).textSelection(.enabled).help(hash); CopyButton(text: hash) } }
}

private struct PressStopRow: View {
    let payer: Payer; let stop: Payer.Stop
    var body: some View { StopLine(title: stop.title, words: stop.words) { if stop == .unread { ReadAgain(payer: payer) }; DismissButton(action: payer.dismiss) } }
}
private struct ReadStopRow: View {
    let payer: Payer; let stop: PayStop
    var body: some View { StopLine(title: stop.title, words: stop.readWords) { ReadAgain(payer: payer) } }
}
private struct ReadAgain: View {
    let payer: Payer
    var body: some View { if payer.reading { ProgressView().controlSize(.small) } else { Button("Try Again", action: payer.follow) } }
}

struct PayStopRow: View {
    let stop: PayStop; var verb = "send"; var showWallet: (() -> Void)?; let dismiss: () -> Void
    var body: some View {
        let noDep = stop.code == .noDeposit
        StopLine(title: noDep ? "Deposit to \(verb)." : stop.title, words: noDep ? nil : stop.words) {
            if noDep || stop.code == .modelUnavailable || stop.code == .depositTooLow, let showWallet { Button("Funds…", action: showWallet) }
            DismissButton(action: dismiss)
        }
    }
}

private struct StopLine<Actions: View>: View {
    let title: String; let words: String?; @ViewBuilder let actions: Actions
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) { Text(title).fontWeight(.medium); if let words { Text(words).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
            Spacer(); actions
        }
    }
}
private struct DismissButton: View {
    let action: () -> Void
    var body: some View { Button("Dismiss", systemImage: "xmark", action: action).labelStyle(.iconOnly).buttonStyle(.borderless).hover(Circle(), outset: 4).tip("Dismiss") }
}

extension Payer.Stop {
    var title: String { switch self { case .quote: "Couldn't get quote"; case .approve(let s): s.code == .failed ? "Couldn't submit transaction" : s.title; case .unread: "Unavailable" } }
    var words: String {
        switch self {
        case .quote(let s):
            if let r = Self.specificDaemonReason(s.detail) { return "Nothing was sent. \(r)" }
            if Self.looksLikeRPCUnavailable(s.detail) { return "The Ethereum RPC was temporarily unreachable over Tor. Nothing was sent — wait a moment and try again." }
            return s.unanswered ? "No quote came back over Tor. Nothing was sent — try again." : "Nothing was sent. \(s.words)"
        case .approve(let s):
            let l = s.detail.lowercased()
            if l.contains("expired") || (l.contains("quote") && l.contains("changed")) { return "That 30-second quote changed or expired before submission. Nothing was sent — request a new quote to try again." }
            if let r = Self.specificDaemonReason(s.detail) { return r }
            if Self.looksLikeRPCUnavailable(s.detail) { return "The Ethereum RPC was temporarily unreachable over Tor. Refresh in a moment to verify, then try again." }
            return s.unanswered ? "No answer came back over Tor. The transaction may have been sent — refresh in a moment to check." : s.words
        case .unread: return "Cloak hasn't loaded your Anon Inference deposit yet, so nothing was sent. Try again."
        }
    }
    private static func specificDaemonReason(_ detail: String) -> String? {
        let l = detail.lowercased()
        if l.contains("active deposit") || l.contains("active note") || (l.contains("withdraw") && l.contains("before")) { return "Withdraw your active Anon Inference deposit before transferring ETH out of this wallet." }
        if l.contains("pending") && ["transaction", "return", "deposit", "withdrawal", "settlement"].contains(where: l.contains) { return "Wait for your pending transaction or settlement to finish, then try again." }
        if ["insufficient", "shortfall", "exceeds balance", "not enough"].contains(where: l.contains) { return "Not enough ETH in this wallet to cover the amount plus Ethereum Mainnet gas fees." }
        if l.contains("contract") && l.contains("address") { return "Transfers to contract addresses aren't supported here. Enter a standard Ethereum (EOA) address." }
        if l.contains("self") || l.contains("same address") || (l.contains("funding address") && l.contains("destination")) { return "Destination address can't be the same as this Cloak wallet." }
        if l.contains("revert") || l.contains("simulation") { return "Transaction simulation reverted on Ethereum Mainnet. Check the balance, address, and deposit status." }
        if l.contains("paused") { return "Deposits and withdrawals are temporarily paused by the Anon Inference operator." }
        return nil
    }
    private static func looksLikeRPCUnavailable(_ detail: String) -> Bool {
        let l = detail.lowercased()
        return ["payment rpc unavailable", "dial tcp", "context deadline exceeded", "connection refused", "eof", "socks5", "tor", "tls handshake timeout", "403", "429", "502 bad gateway", "503", "504"].contains(where: l.contains)
    }
}

extension PayStop {
    var title: String {
        switch code {
        case .unreachable: "Unreachable"; case .noDeposit: "No deposit"; case .withdrawing: "Withdrawing"; case .busy: "Busy"
        case .modelUnavailable: "Model unavailable"; case .depositTooLow: "Model or deposit limit"; case .torDown: "Tor connection failed"
        case .refused: "Declined"; case .providerFailed: "Provider or Tor error"; case .answerRefused: "No answer"; case .heldTooLong: "Settling"
        case .timedOut: "Timed out over Tor"; case .ended: "Dropped over Tor"; case .cancelled: "Stopped"; case .failed: "Couldn't complete"
        }
    }
    var readWords: String {
        switch code {
        case .timedOut, .ended, .providerFailed: "Couldn't load your Anon Inference wallet over Tor. Nothing was sent — try again for a fresh Tor circuit."
        case .failed: "Couldn't load your Anon Inference ETH balance or deposit status over Tor. Wait a moment and try again."
        default: words
        }
    }
    fileprivate var unanswered: Bool { code == .timedOut || code == .ended || code == .providerFailed }
    var words: String {
        switch code {
        case .unreachable: "Couldn't reach the Anon Inference payment service. Pause and start Cloak, then try again."
        case .noDeposit: "Make a deposit in Funds, then try again."
        case .withdrawing: "The deposit is being withdrawn, so it can't pay for requests now."
        case .busy: "Anon Inference is busy with another request. Try again in a moment."
        case .modelUnavailable: "The service can't use this model now. Pick another in Funds."
        case .depositTooLow: "This model isn't available for your active deposit (balance may be below its temporary hold, or the model is no longer priced). Pick another model in Funds, or withdraw and deposit more ETH."
        case .torDown: "Tor couldn't reach the Anon Inference service (slow or blocked Tor exit). Try again to switch to a fresh Tor circuit."
        case .refused: "The service declined the request."
        case .providerFailed: "The provider or Tor exit failed. The request may have been paid for — try again for a fresh Tor circuit."
        case .answerRefused: "The model declined to answer."
        case .heldTooLong: "The last request is still settling, so nothing was sent. Try again in a minute."
        case .timedOut: "No answer came back over Tor in time. The request may have been paid for — try again for a fresh Tor circuit."
        case .ended: "The Tor circuit dropped before the answer finished. The request may have been paid for — try again."
        case .cancelled: "The request was stopped."
        case .failed: "Anon Inference couldn't complete this over Tor. Wait a moment and try again."
        }
    }
}

extension Payer.Block {
    var words: String {
        switch self {
        case .paused: "Paused by operator"; case .oneAtATime: "One deposit at a time"; case .nothingToWithdraw: "Nothing to withdraw"
        case .needs(let wei): "Insufficient balance: \(Ether.text(Decimal(sign: .plus, exponent: -18, significand: wei), up: true)) more needed"
        case .needsFee: "Insufficient ETH for the fee"; case .nothingToTransfer: "Nothing to transfer"
        case .activeDeposit: "Withdraw active deposit first"; case .pendingTransaction: "Transaction pending"
        }
    }
}

enum Ether {
    static func text(wei: String) -> String? {
        guard let wei = Decimal(string: wei, locale: Locale(identifier: "en_US_POSIX")) else { return nil }
        return text(Decimal(sign: .plus, exponent: -18, significand: wei))
    }
    static func text(gwei: UInt64) -> String { text(Decimal(sign: .plus, exponent: -9, significand: Decimal(gwei))) }
    static func exact(wei: String) -> String? {
        guard wei.wholeMatch(of: /[0-9]+/) != nil else { return nil }
        let digits = String(repeating: "0", count: max(0, 19 - wei.count)) + wei
        let whole = digits.dropLast(18).drop { $0 == "0" }
        let fraction = String(digits.suffix(18)).replacing(/0+$/, with: "")
        return (whole.isEmpty ? "0" : String(whole)) + (fraction.isEmpty ? "" : "." + fraction)
    }
    static func wei(eth typed: String) -> String? {
        guard let match = typed.wholeMatch(of: /([0-9]*)(?:\.([0-9]{0,18}))?/) else { return nil }
        let fraction = String(match.2 ?? "")
        let digits = (match.1 + fraction + String(repeating: "0", count: 18 - fraction.count)).drop { $0 == "0" }
        return digits.isEmpty ? nil : String(digits)
    }
    static func text(_ eth: Decimal, up: Bool = false) -> String {
        let fmt = Decimal.FormatStyle.number.precision(.fractionLength(0...6))
        return "\(eth.formatted(up ? fmt.rounded(rule: .up) : fmt)) ETH"
    }
}

extension ExpiryNotificationPermission {
    @MainActor var pill: StatusPill {
        switch self {
        case .authorized: StatusPill("On", .ready); case .notDetermined: StatusPill("Off", .attention)
        case .denied: StatusPill("Blocked", .blocked); case .unavailable: StatusPill("Unavailable", .off)
        }
    }
}
