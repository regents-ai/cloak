import AppKit
import CloakChat
import CloakControl
import SwiftUI

// MARK: - Sheet Router & Unified Mode Composer Sheets

struct TaskmarketSheetRouter: View {
    @Bindable var store: TaskmarketStore
    let sheet: TaskmarketSheet
    @Binding var overlapConfirmedOpID: String?
    var onExternalURL: (URL) -> Void

    var body: some View {
        switch sheet {
        case .approval(let op): TaskmarketApprovalSheet(store: store, op: op, overlapConfirmedOpID: $overlapConfirmedOpID)
        case .activityAudit: TaskmarketActivityAuditSheet(store: store)
        case .reviewSubmissions(let eval): TaskmarketReviewStudioSheet(store: store, evaluatorAddress: eval)
        case .legalConsent: TMLegalConsentSheet(store: store, onExternalURL: onExternalURL)
        case .tour: TaskmarketTourSheet(store: store, onExternalURL: onExternalURL)
        case .sendToPrivate: SendToPrivateWalletSheet(initialSourceKind: .taskmarket)
        case .recoveryCode(let info): TMRecoveryCodeSheet(store: store, info: info)
        case .withdraw: TMWithdrawSheet(store: store)
        case .bidComposer(let tid, let title, let floor, let lowest):
            TMModeComposerSheet(store: store, mode: .bid(taskID: tid, title: title, floorMicro: floor, lowestMicro: lowest))
        case .pitchComposer(let tid, let title): TMModeComposerSheet(store: store, mode: .pitch(taskID: tid, title: title))
        case .campaignTopUp(let tid, let title): TMModeComposerSheet(store: store, mode: .campaignTopUp(taskID: tid, title: title))
        case .updateTaskComposer(let tid, let title): TMModeComposerSheet(store: store, mode: .updateTask(taskID: tid, title: title))
        case .appealComposer(let tid, let title): TMModeComposerSheet(store: store, mode: .appeal(taskID: tid, title: title))
        case .hookCallComposer(let tid, let title, let addr):
            TMModeComposerSheet(store: store, mode: .hookCall(taskID: tid, title: title, hookAddress: addr))
        case .bountyEntryComposer(let tid, let title, let free, let tap, let gif):
            TMBountyEntryComposerSheet(store: store, taskID: tid, taskTitle: title, isFreeSubmit: free, requiresTap: tap, expectsGif: gif)
        }
    }
}

private struct TMModeComposerSheet: View {
    enum Mode {
        case bid(taskID: String, title: String, floorMicro: UInt64?, lowestMicro: UInt64?)
        case pitch(taskID: String, title: String), campaignTopUp(taskID: String, title: String)
        case updateTask(taskID: String, title: String), appeal(taskID: String, title: String)
        case hookCall(taskID: String, title: String, hookAddress: String)
    }

    @Bindable var store: TaskmarketStore
    let mode: Mode

    private var hookPayloadValid: Bool {
        let raw = TMH.nonEmpty(store.hookCallPayloadJSON) ?? "{}"
        let parsed = raw.data(using: .utf8).flatMap { try? JSONSerialization.jsonObject(with: $0) }
        return parsed is [String: Any] || parsed is [Any]
    }

    private struct ComposerSpec {
        let title, subtitle, symbol: String
        let w, h: CGFloat
        let dirty, blockDirty, disabled: Bool
    }

    private var spec: ComposerSpec {
        switch mode {
        case .bid(_, let t, _, _):
            return ComposerSpec(
                title: "Place Auction Bid", subtitle: t, symbol: "hammer.fill", w: 460, h: 300,
                dirty: TMH.nonEmpty(store.bidNote) != nil, blockDirty: true, disabled: TMH.parseMicro(store.bidAmountUSD) == 0
            )
        case .pitch(_, let t):
            let has = TMH.nonEmpty(store.pitchSummary) != nil
            return ComposerSpec(
                title: "Submit Worker Pitch", subtitle: t, symbol: "megaphone.fill",
                w: 520, h: 340, dirty: has, blockDirty: true, disabled: !has
            )
        case .campaignTopUp(_, let t):
            let trimmed = store.topUpAmountUSD.trimmingCharacters(in: .whitespacesAndNewlines)
            return ComposerSpec(
                title: "Top Up Campaign Budget", subtitle: t, symbol: "plus.circle.fill", w: 440, h: 260,
                dirty: !trimmed.isEmpty && trimmed != "5.00", blockDirty: false, disabled: TMH.parseMicro(store.topUpAmountUSD) == 0
            )
        case .updateTask(_, let t):
            let ok = TMH.parseMicro(store.updateRewardUSD) > 0 || TMH.parseDurationSeconds(store.updateDurationHours) != nil
            return ComposerSpec(
                title: "Update Open Task", subtitle: t, symbol: "slider.horizontal.3", w: 460, h: 290,
                dirty: TMH.nonEmpty(store.updateDurationHours) != nil, blockDirty: false, disabled: !ok
            )
        case .appeal(_, let t):
            let has = TMH.nonEmpty(store.appealReason) != nil
            return ComposerSpec(
                title: "Appeal Evaluator Verdict", subtitle: t, symbol: "exclamationmark.bubble.fill",
                w: 500, h: 320, dirty: has, blockDirty: true, disabled: !has
            )
        case .hookCall(_, let t, let addr):
            let raw = TMH.nonEmpty(store.hookCallPayloadJSON) ?? "{}"
            let def = "{\"hook\":\(TMH.jsonString(addr))}"
            return ComposerSpec(
                title: "Call Attached Hook", subtitle: "\(t) · \(TMH.shortMiddle(addr))", symbol: "link",
                w: 500, h: 330, dirty: raw != "{}" && raw != def, blockDirty: true, disabled: !hookPayloadValid
            )
        }
    }

    var body: some View {
        let s = spec
        ActionSheetChrome(
            title: s.title, subtitle: s.subtitle, symbol: s.symbol, width: s.w, height: s.h,
            onDismissRequest: { if !store.isBusy && (!s.blockDirty || !s.dirty) { store.activeSheet = nil } }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let err = store.errorText, !err.isEmpty { InlineNoticeBanner(err, tone: .blocked) }
                    formBody
                }
                .padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Button("Cancel") { store.activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
            if store.isBusy { ProgressView().controlSize(.small) }
            Spacer(minLength: 4)
            Button("Continue to Touch ID…", action: submit)
                .buttonStyle(.cloakProminent).fixedSize().disabled(s.disabled || store.isBusy)
        }
        .modalEditingGuard(store.isBusy || s.dirty)
    }

    @ViewBuilder
    private var formBody: some View {
        switch mode {
        case .bid(_, _, let floor, let lowest):
            TMBalanceGuidanceBanner(store: store, requiredMicro: TMH.parseMicro(store.actionFeeUSD))
            if let floor {
                Text(verbatim: "Floor price: \(TMH.formatMicro(floor))").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            }
            if let lowest {
                Text(verbatim: "Current lowest bid: \(TMH.formatMicro(lowest))")
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            }
            TMLabeledInput("Your Bid (USD)", text: $store.bidAmountUSD, placeholder: "1.00", width: 140, maxWidth: 220)
            TMLabeledInput("Optional Note", text: $store.bidNote, placeholder: "Delivery timeline or method", width: 320, maxWidth: 420)
        case .pitch:
            TMBalanceGuidanceBanner(store: store, requiredMicro: TMH.parseMicro(store.actionFeeUSD))
            Text("Proposal Summary").font(.caption).foregroundStyle(.secondary)
            TMEditorBox(text: $store.pitchSummary, minHeight: 110)
            TMLabeledInput("Proposed Price (USD, optional)", text: $store.pitchPriceUSD, placeholder: "1.00", width: 140)
        case .campaignTopUp:
            TMBalanceGuidanceBanner(store: store, requiredMicro: TMH.parseMicro(store.topUpAmountUSD))
            TMLabeledInput("Additional Funding (USD)", text: $store.topUpAmountUSD, placeholder: "5.00", width: 140)
            Text("Adds funded entry slots to this active campaign.").font(.caption).foregroundStyle(.secondary).tmWrapText()
        case .updateTask:
            TMLabeledInput("New Reward (USD, optional)", text: $store.updateRewardUSD, placeholder: "2.00", width: 140)
            TMLabeledInput("Extend Duration (hours, optional)", text: $store.updateDurationHours, placeholder: "48", width: 140)
            if spec.disabled {
                Text("Enter a positive new reward amount or a valid duration in hours.").font(.caption2).foregroundStyle(.secondary)
            }
        case .appeal:
            Text("Appeal Justification").font(.caption).foregroundStyle(.secondary)
            TMEditorBox(text: $store.appealReason, minHeight: 100)
        case .hookCall:
            Text("Hook Call Payload (JSON)").font(.caption).foregroundStyle(.secondary)
            TMEditorBox(
                text: $store.hookCallPayloadJSON, minHeight: 110,
                font: .caption.monospaced(), monospacedLTR: true, invalid: !hookPayloadValid
            )
            if !hookPayloadValid { Text("Enter a valid JSON object or array payload.").font(.caption2).foregroundStyle(.red) }
        }
    }

    private func submit() {
        switch mode {
        case .bid(let tid, _, _, _):
            var obj: [String: Any] = ["amount": String(TMH.parseMicro(store.bidAmountUSD))]
            if let n = TMH.nonEmpty(store.bidNote) { obj["note"] = n }
            let json = TMH.encodeJSONObject(obj)
            Task { await store.prepareActionWithGate(kind: "submitBid", taskID: tid, bodyJSON: json, escrowMicro: 0) }
        case .pitch(let tid, _):
            let clean = store.pitchSummary.trimmingCharacters(in: .whitespacesAndNewlines)
            var obj: [String: Any] = ["pitch": clean, "summary": clean]
            let p = TMH.parseMicro(store.pitchPriceUSD)
            if p > 0 { obj["proposedPrice"] = String(p) }
            let json = TMH.encodeJSONObject(obj)
            Task { await store.prepareActionWithGate(kind: "submitPitch", taskID: tid, bodyJSON: json) }
        case .campaignTopUp(let tid, _):
            let micro = TMH.parseMicro(store.topUpAmountUSD)
            let json = "{\"amount\":\"\(micro)\"}"
            Task { await store.prepareActionWithGate(kind: "campaignTopUp", taskID: tid, bodyJSON: json, escrowMicro: micro) }
        case .updateTask(let tid, _):
            let rewardMicro = TMH.parseMicro(store.updateRewardUSD)
            var obj: [String: Any] = [:]
            if rewardMicro > 0 { obj["reward"] = String(rewardMicro) }
            if let dur = TMH.parseDurationSeconds(store.updateDurationHours) { obj["duration"] = dur }
            guard !obj.isEmpty else {
                store.errorText = "Enter a new reward or valid duration before updating."
                return
            }
            let json = TMH.encodeJSONObject(obj)
            Task { await store.prepareActionWithGate(kind: "updateTask", taskID: tid, bodyJSON: json, escrowMicro: rewardMicro) }
        case .appeal(let tid, _):
            let reason = store.appealReason.trimmingCharacters(in: .whitespacesAndNewlines)
            let json = "{\"reason\":\(TMH.jsonString(reason))}"
            Task { await store.prepareActionWithGate(kind: "appealVerdict", taskID: tid, bodyJSON: json) }
        case .hookCall(let tid, _, _):
            let rawText = TMH.nonEmpty(store.hookCallPayloadJSON) ?? "{}"
            guard let data = rawText.data(using: .utf8),
                  let obj = try? JSONSerialization.jsonObject(with: data),
                  let canonData = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]),
                  let canon = String(data: canonData, encoding: .utf8) else {
                store.errorText = "Hook call payload must be valid JSON (object or array)."
                return
            }
            Task { await store.prepareActionWithGate(kind: "hookCall", taskID: tid, bodyJSON: canon) }
        }
    }
}

private struct TMLegalConsentSheet: View {
    @Bindable var store: TaskmarketStore
    var onExternalURL: (URL) -> Void

    var body: some View {
        let isDraft = (store.combinedLegalDoc?.isDraftNotRequired == true) || (store.legalStatus?.isDraftNotRequired == true)
        let accepted = store.legalAccepted
        let signReason: String? = store.isBusy ? "Signing legal terms…"
            : (!store.vaultWalletSealed ? "Create or seal a Taskmarket wallet first."
            : (!store.legalHumanConfirmed ? "Check the agreement box above first." : nil))
        ActionSheetChrome(
            title: "Taskmarket Legal Terms",
            subtitle: "Combined Terms of Service, Privacy Policy, Risk Disclosure & Acceptable Use Policy",
            symbol: "doc.text.fill", width: 640, minWidth: 320, minHeight: 420, height: 600,
            onDismissRequest: { if !store.isBusy { store.finishOnboardingOrLegalSheet(completed: accepted || isDraft) } }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let err = store.errorText, !err.isEmpty { InlineNoticeBanner(err, tone: .blocked) }
                    CombinedLegalTosView(store: store, showAcceptControls: !accepted, onExternalURL: onExternalURL)
                }
                .padding(20).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Button("Close") { store.finishOnboardingOrLegalSheet(completed: accepted || isDraft) }
                .keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
            if store.isBusy { ProgressView().controlSize(.small) }
            Spacer(minLength: 0)
            if !accepted && !isDraft && store.legalStatus?.isAcceptanceAvailable == true {
                Button("Sign & Accept Terms") { Task { await store.acceptLegalBundle() } }
                    .buttonStyle(.cloakProminent).disabled(signReason != nil)
                    .tip(signReason ?? "Sign and accept Taskmarket legal terms.").fixedSize()
            }
        }
        .modalEditingGuard(store.isBusy)
    }
}

private struct TMRecoveryCodeSheet: View {
    @Bindable var store: TaskmarketStore
    let info: TMRecoveryCodeInfo

    var body: some View {
        let cleanAddr = info.address.trimmingCharacters(in: .whitespacesAndNewlines)
        let addrNote = cleanAddr.isEmpty
            ? "Taskmarket displays this recovery code ONLY ONCE for chain \(info.chainID)."
            : "Taskmarket displays this recovery code ONLY ONCE. Chain \(info.chainID) withdrawal address is now set to \(cleanAddr)."
        ActionSheetChrome(
            title: "Save One-Time Account Recovery Code", symbol: "key.fill", symbolTint: .orange,
            width: 580, minWidth: 320, minHeight: 280, height: 340,
            onDismissRequest: { if store.recoverySavedAcknowledged { store.activeSheet = nil } }
        ) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    Text(verbatim: addrNote).font(.callout).tmWrapText()
                    AdaptiveSplitRow(alignment: .top, spacing: 10, verticalSpacing: 8, trailingWrap: .trailing) {
                        Text(verbatim: info.code).font(.title3.monospaced().weight(.bold))
                            .tmWrapText().environment(\.layoutDirection, .leftToRight)
                    } trailing: {
                        CopyActionButton(
                            "Copy (60s clear)", copiedTitle: "Copied (60s clear)", text: info.code, concealedClearAfter: 60
                        )
                        .tmPushButton()
                    }
                    .padding(12).frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
                    Toggle("I have safely stored this one-time recovery code offline.", isOn: $store.recoverySavedAcknowledged)
                        .toggleStyle(.checkbox)
                }
                .padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Spacer(minLength: 0)
            Button("Done") { store.activeSheet = nil }
                .buttonStyle(.cloakProminent).disabled(!store.recoverySavedAcknowledged).fixedSize()
        }
        .modalEditingGuard(!store.recoverySavedAcknowledged)
    }
}

private struct TMWithdrawSheet: View {
    @Bindable var store: TaskmarketStore
    @ScaledMetric(relativeTo: .body) private var withdrawFieldWidth: CGFloat = 120

    var body: some View {
        let net = TaskmarketNetwork(rawValue: store.activeChainID) ?? .base
        let amt = TMH.parseMicro(store.withdrawAmountUSD)
        let wdReason: String? = store.isBusy ? "Preparing withdrawal…"
            : (!store.vaultWalletSealed ? "Create or seal a Taskmarket wallet first."
            : (store.activePin == nil ? "Pin a withdrawal address for \(net.badgeLabel) first."
            : (amt == 0 ? "Enter an amount greater than $0." : nil)))
        let chainCopy = "Chain: \(net.displayLabel). "
            + "Cloak re-verifies your server withdrawal address against your local pin before signing."
        ActionSheetChrome(
            title: "Withdraw to Pinned Address", symbol: "arrow.up.right.circle.fill",
            width: 480, minWidth: 320, minHeight: 240, height: 320,
            onDismissRequest: { if !store.isBusy { store.activeSheet = nil } }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let err = store.errorText, !err.isEmpty { InlineNoticeBanner(err, tone: .blocked) }
                    Text(chainCopy).font(.caption).foregroundStyle(.secondary).tmWrapText()
                    if let pin = store.activePin {
                        CopyableAddressRow("Pinned Destination", value: pin.pinnedAddress, wrap: true)
                    } else {
                        InlineNoticeBanner("Pin a withdrawal address for \(net.badgeLabel) in Agents & Setup first.", tone: .attention)
                    }
                    if let bal = store.walletBalance {
                        if let rpcErr = TMH.nonEmpty(bal.rpcError) {
                            HStack(spacing: 6) {
                                Text("Available: Balance unavailable").font(.caption).foregroundStyle(.orange).help(rpcErr)
                                Button("Retry") { Task { await store.refreshWalletBalance() } }
                                    .buttonStyle(.link).font(.caption).disabled(store.isBusy)
                            }
                        } else {
                            Text(verbatim: "Available: \(TMH.formatMicro(bal.stableMicroUsd)) \(bal.stableSymbol)")
                                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }
                    LabeledContent("Amount (\(net.stableSymbol))") {
                        HStack(spacing: 6) {
                            TextField("Withdrawal amount", text: $store.withdrawAmountUSD, prompt: Text("1.00"))
                                .labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit().frame(width: withdrawFieldWidth)
                            if let bal = store.walletBalance, bal.rpcError == nil, bal.stableMicroUsd > 0 {
                                Button("Use Max") {
                                    store.withdrawAmountUSD = ArcUSDC(microUnits: bal.stableMicroUsd).plainUSDString
                                }
                                .tmPushButton().disabled(store.isBusy)
                            }
                        }
                    }
                    TMBalanceGuidanceBanner(store: store, requiredMicro: amt)
                }
                .padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Button("Cancel") { store.activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
            if store.isBusy { ProgressView().controlSize(.small) }
            Spacer(minLength: 0)
            Button("Continue to Touch ID…") {
                let body = "{\"amount\":\"\(amt)\"}"
                Task {
                    await store.prepareActionWithGate(kind: "withdraw", taskID: nil, bodyJSON: body, escrowMicro: amt, feeMicro: 0)
                }
            }
            .buttonStyle(.cloakProminent).disabled(wdReason != nil).tip(wdReason ?? "Withdraw to pinned address.").fixedSize()
        }
        .modalEditingGuard(store.isBusy)
    }
}

// MARK: - One-Click Touch ID Confirmation Sheet

struct TaskmarketApprovalSheet: View {
    @Bindable var store: TaskmarketStore
    let op: TMOp
    @Binding var overlapConfirmedOpID: String?

    var body: some View {
        let liveOp = store.snap?.operations.first(where: { $0.opId == op.opId }) ?? op
        let linkedArt = liveOp.artifactId.flatMap { aid in store.snap?.artifacts.first(where: { $0.artifactId == aid }) }
        let blockedByLeak = linkedArt?.leakScan.isBlocked == true
        let blockedByChecks = linkedArt.map { !$0.checkReport.passed } ?? false
        let needsBio = (store.snap?.config.requireBiometricOnFinancialOps ?? true) && TMH.isFinancial(liveOp.kind)
        let needsOverlapAck = !(linkedArt?.leakScan.corpusOverlapHits ?? []).isEmpty && overlapConfirmedOpID != liveOp.opId
        let budget = liveOp.taskId.flatMap { store.snap?.taskBudgets?[$0] }
        let busyOrReviewing = store.isBusy || store.advisoryReviewLoading
        let phase = liveOp.phase
        let isRec = TMH.isRecoverable(phase)
        let opErr: String? = TMH.nonEmpty(store.errorText)
            ?? (phase != "completed" ? (TMH.nonEmpty(liveOp.userMessage) ?? TMH.nonEmpty(liveOp.lastError)) : nil)
        let sheetTitle = phase == "approved"
            ? "Retry Approved Action"
            : (isRec ? "Reconcile Taskmarket Action" : "Confirm Taskmarket Action")
        let sheetSymbol = isRec
            ? "arrow.trianglehead.2.clockwise.rotate.90"
            : (needsBio && phase == "prepared" ? "touchid" : "checkmark.shield.fill")

        ActionSheetChrome(
            title: sheetTitle, subtitle: liveOp.approvalSummary, symbol: sheetSymbol,
            width: 600, minWidth: 320, minHeight: 360, height: 520,
            onDismissRequest: { if !busyOrReviewing { store.activeSheet = nil } }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let err = opErr {
                        InlineNoticeBanner(text: err, tone: isRec ? .attention : .blocked) {
                            if store.isLegalAcceptanceError {
                                Button("Review Legal Terms…") {
                                    store.openLegalConsent(resuming: .approval(liveOp))
                                }
                                .tmPrimaryButton()
                            }
                        }
                    }
                    if phase != "prepared" {
                        let phaseColor: Color = phase == "completed" ? .green
                            : (phase == "failed" ? .red : (isRec ? .orange : .secondary))
                        TMFlowLayout(spacing: 5) {
                            Text(verbatim: "Status: \(phase.capitalized)").font(.caption.weight(.medium)).foregroundStyle(phaseColor)
                            if phase == "approved" {
                                Text("· Already approved — retry execution without a second Touch ID prompt.")
                                    .font(.caption).foregroundStyle(.secondary)
                            } else if isRec {
                                Text("· Do not repay — reconcile intent with the server first.")
                                    .font(.caption).foregroundStyle(.orange)
                            }
                        }
                    }
                    Text(verbatim: liveOp.exactEffect).font(.headline).tmWrapText()
                    Divider()
                    if liveOp.kind == "createTask" {
                        VStack(alignment: .leading, spacing: 4) {
                            Label("Public Task — visible to anyone on Taskmarket", systemImage: "globe")
                                .font(.callout.weight(.semibold)).foregroundStyle(.orange)
                            if let desc = liveOp.createTaskDescriptionPreview {
                                Text(verbatim: desc).font(.caption).tmWrapText()
                                    .padding(8).frame(maxWidth: .infinity, alignment: .leading)
                                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                            }
                        }
                        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                    }
                    if let by = TMH.nonEmpty(liveOp.proposedBy) { KeyValueRow("Proposed by", value: by) }
                    if let tid = TMH.nonEmpty(liveOp.taskId) { KeyValueRow("Task ID", value: tid, monospaced: true) }
                    if let w = TMH.nonEmpty(liveOp.workerAddress) { CopyableAddressRow("Worker", value: w, wrap: true) }
                    if let sid = TMH.nonEmpty(liveOp.submissionId) { KeyValueRow("Submission ID", value: sid, monospaced: true) }
                    let feeStr = TMH.formatMicro(liveOp.feeCeilingMicroUsd)
                    let escrowStr = TMH.formatMicro(liveOp.escrowMicroUsd)
                    let maxStr = TMH.formatMicro(liveOp.approvedMaxMicroUsd)
                    KeyValueRow("Escrow / Fee / Max", value: "\(escrowStr) · \(feeStr) · \(maxStr)", monospaced: true)
                    if liveOp.kind == "submitWork", let b = budget, (b.rewardMicroUsd > 0 || b.spentCloudMicroUsd > 0) {
                        let projNet = TMH.netMicro(reward: b.rewardMicroUsd, cloud: b.spentCloudMicroUsd, fee: liveOp.feeCeilingMicroUsd)
                        let rewStr = TMH.formatMicro(b.rewardMicroUsd)
                        let cloudStr = TMH.formatMicro(b.spentCloudMicroUsd)
                        let val = "\(rewStr) − \(cloudStr) cloud − \(feeStr) fee = \(TMH.formatSignedMicro(projNet))"
                        KeyValueRow("Projected Net", value: val, monospaced: true)
                    }
                    if let art = linkedArt {
                        Divider()
                        CopyableAddressRow("Frozen SHA-256", value: art.frozenSha256, wrap: true)
                        TMFlowLayout(spacing: 5) {
                            Text(art.checkReport.passed ? "Checks passed" : "Checks failed")
                                .font(.caption.weight(.medium)).foregroundStyle(art.checkReport.passed ? Color.secondary : Color.red)
                            TMDotSep()
                            TMLeakStatusText(scan: art.leakScan)
                            if art.metadataScrubbed?.scrubbed == true {
                                TMDotSep()
                                Text("Metadata scrubbed").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            }
                        }
                        if blockedByLeak {
                            let findings = art.leakScan.findings.joined(separator: ", ")
                            InlineNoticeBanner("Blocked by Private Data Mask: \(findings)", tone: .blocked)
                        }
                        if let hits = art.leakScan.corpusOverlapHits, !hits.isEmpty {
                            let desc = hits.map { "\($0.sourceLabel) (\(TMH.plural($0.matchedWords, "word")))" }
                                .joined(separator: ", ")
                            InlineNoticeBanner("Overlap with local private docs: \(desc)", tone: .attention)
                            Toggle(
                                "I reviewed the private-doc overlap above and confirm this deliverable is safe to publish.",
                                isOn: Binding(
                                    get: { overlapConfirmedOpID == liveOp.opId },
                                    set: { overlapConfirmedOpID = $0 ? liveOp.opId : nil }
                                )
                            )
                            .toggleStyle(.checkbox).font(.caption)
                        }
                    }
                    if liveOp.kind == "createTask" || linkedArt != nil {
                        TMFlowLayout(spacing: 8) {
                            Button(store.advisoryReviewLoading ? "Reviewing Locally…" : "Run $0 Local Disclosure Check") {
                                Task { await store.runAdvisoryDisclosureReview(for: liveOp, linkedArtifact: linkedArt) }
                            }
                            .tmPushButton().disabled(busyOrReviewing)
                            Text("Loopback local model only").font(.caption2).foregroundStyle(.secondary)
                        }
                        if store.advisoryReviewOpID == liveOp.opId, let rev = store.advisoryReview {
                            InlineNoticeBanner(
                                rev.summary,
                                title: rev.flagged ? "Local Reviewer Flagged Concerns" : "Local Reviewer Clean",
                                tone: rev.flagged ? .attention : .ready
                            )
                        }
                    }
                }
                .padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            approvalFooter(
                liveOp: liveOp, phase: phase, needsBio: needsBio, isRec: isRec,
                blockedByLeak: blockedByLeak, blockedByChecks: blockedByChecks,
                needsOverlapAck: needsOverlapAck, busyOrReviewing: busyOrReviewing
            )
        }
        .modalEditingGuard(busyOrReviewing)
    }

    private func approvalFooter(
        liveOp: TMOp, phase: String, needsBio: Bool, isRec: Bool,
        blockedByLeak: Bool, blockedByChecks: Bool, needsOverlapAck: Bool, busyOrReviewing: Bool
    ) -> some View {
        let confirmReason: String? = store.isBusy ? "Working…"
            : (!store.vaultWalletSealed ? "Create or seal a Taskmarket wallet first."
            : (blockedByLeak ? "Blocked by Private Data Mask — remove detected secrets and re-stage."
            : (blockedByChecks ? "Fix failing acceptance checks and re-stage before submitting."
            : (needsOverlapAck ? "Confirm the private-doc overlap checkbox above first." : nil))))
        let leadingFooter = Group {
            Button(phase == "completed" ? "Done" : "Close") { store.activeSheet = nil }
                .buttonStyle(.cloakPush).keyboardShortcut(.cancelAction).disabled(busyOrReviewing).fixedSize()
            if phase != "prepared" && TMH.isCancelable(phase) {
                Button("Cancel Action") {
                    Task {
                        await store.cancelOp(liveOp.opId)
                        store.activeSheet = nil
                    }
                }
                .buttonStyle(.cloakPush).disabled(busyOrReviewing).fixedSize()
            }
            if busyOrReviewing { ProgressView().controlSize(.small) }
        }
        let primaryBtn = Group {
            if phase == "prepared" {
                Button { Task { _ = await store.approveOp(liveOp, executeAfter: true) } } label: {
                    Label(
                        needsBio ? "Confirm with Touch ID" : "Confirm & Execute",
                        systemImage: needsBio ? "touchid" : "checkmark.circle.fill"
                    )
                }
                .buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(confirmReason != nil)
                .tip(confirmReason ?? (needsBio
                    ? "Verify with Touch ID and execute this action."
                    : "Confirm and execute this action."))
                .fixedSize().accessibilityIdentifier("cloak.taskmarket.approval.approveExecute")
            } else if phase == "approved" {
                let retryReason: String? = store.isBusy ? "Working…"
                    : (!store.vaultWalletSealed ? "Create or seal a Taskmarket wallet first."
                    : (blockedByLeak ? "Blocked by Private Data Mask."
                    : (blockedByChecks ? "Staged deliverable failed acceptance checks." : nil)))
                Button { Task { await store.executeOp(liveOp.opId) } } label: {
                    Label("Retry Execution", systemImage: "arrow.clockwise.circle.fill")
                }
                .buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(retryReason != nil)
                .tip(retryReason ?? "Retry executing this already-approved action.").fixedSize()
                .accessibilityIdentifier("cloak.taskmarket.approval.retryExecute")
            } else if isRec {
                Button { Task { await store.retryOp(liveOp.opId) } } label: {
                    Label("Reconcile Intent", systemImage: "arrow.trianglehead.2.clockwise.rotate.90")
                }
                .buttonStyle(.cloakProminent).tint(.orange).keyboardShortcut(.defaultAction).disabled(store.isBusy)
                .fixedSize().accessibilityIdentifier("cloak.taskmarket.approval.reconcile")
            }
        }
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                leadingFooter
                Spacer(minLength: 4)
                primaryBtn
            }
            TMFlowLayout(spacing: 8) {
                leadingFooter
                primaryBtn
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

// MARK: - Rich In-App Deliverable Review Studio Sheet

struct TaskmarketReviewStudioSheet: View {
    @Bindable var store: TaskmarketStore
    var evaluatorAddress: String? = nil
    @State private var submissionsQuery = ""
    @State private var showRequesterControls = false
    @ScaledMetric(relativeTo: .body) private var escrowWidth: CGFloat = 92
    @ScaledMetric(relativeTo: .body) private var feeWidth: CGFloat = 82

    init(store: TaskmarketStore, evaluatorAddress: String? = nil) {
        self.store = store
        self.evaluatorAddress = evaluatorAddress
    }

    init(store: TaskmarketStore, pageLimits _: Binding<[String: Int]>, evaluatorAddress: String? = nil) {
        self.store = store
        self.evaluatorAddress = evaluatorAddress
    }

    var body: some View {
        let hasFeedback = TMH.nonEmpty(store.reviewFeedback) != nil
        let busyOrHoldouts = store.isBusy || store.runningSandboxHoldouts
        ActionSheetChrome(
            title: "Deliverable Review Studio",
            subtitle: TMH.nonEmpty(store.reviewTaskID).map { "Task \($0)" },
            symbol: "checkmark.rectangle.stack", width: 860, minWidth: 340, minHeight: 460, height: 640,
            onDismissRequest: { if !busyOrHoldouts && !hasFeedback { store.activeSheet = nil } }
        ) {
            VStack(alignment: .leading, spacing: 10) {
                if let err = store.errorText, !err.isEmpty { InlineNoticeBanner(err, tone: .blocked) }
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 140, trailingWrap: .trailing) {
                    TextField("Task ID", text: $store.reviewTaskID, prompt: Text("Task ID"))
                        .labelsHidden().textFieldStyle(.roundedBorder)
                        .environment(\.layoutDirection, .leftToRight).disabled(busyOrHoldouts)
                } trailing: {
                    Button("Load Submissions") { Task { await store.loadSubmissions() } }
                        .tmPrimaryButton().disabled(TMH.nonEmpty(store.reviewTaskID) == nil || busyOrHoldouts)
                }
                if store.reviewList?.submissions.isEmpty != false {
                    if store.isBusy {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text("Loading submissions…").font(.caption).foregroundStyle(.secondary)
                        }
                    } else {
                        let emptyMsg = store.reviewList != nil
                            ? "No submissions for this task yet." : "Enter a Task ID and click Load Submissions."
                        Text(emptyMsg).font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 0)
                } else if let list = store.reviewList {
                    let activeBundle = store.selectedTaskBundle?.id == list.taskId ? store.selectedTaskBundle : nil
                    let isPublicGallery = activeBundle.map {
                        $0.detail.summary.hasPublicSubmissions && !store.isMyTask($0.detail.summary)
                    } ?? false
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 12) {
                            if isPublicGallery, let b = activeBundle {
                                let sum = b.detail.summary
                                TMSurface {
                                    AdaptiveSplitRow(spacing: 10, trailingWrap: .trailing) {
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text("Public Competition Gallery (\(TMH.formatCount(list.submissions.count)) entries)")
                                                .font(.callout.weight(.semibold))
                                            Text(
                                                "Inspect existing entries and animated GIFs below, then brainstorm "
                                                    + "a stronger angle or submit your own entry."
                                            )
                                                .font(.caption).foregroundStyle(.secondary).tmWrapText()
                                        }
                                    } trailing: {
                                        TMFlowLayout(spacing: 6) {
                                            Button {
                                                Task { await store.beatCompetitionInCloakChat(bundle: b, submissions: list.submissions) }
                                            } label: {
                                                Label("Beat These Entries in Cloak Chat", systemImage: "sparkles")
                                            }
                                            .tmPrimaryButton()
                                            if sum.submissionWindowOpen {
                                                Button("Compose My Entry…") { store.openBountyComposer(for: sum) }
                                                    .tmPushButton()
                                            }
                                        }
                                    }
                                }
                            }
                            submissionsSelector(list: list)
                            if let sub = store.selectedSubmission, let sid = TMH.nonEmpty(sub.submissionId) {
                                Divider()
                                if let mdPreview = TMH.nonEmpty(sub.entryTextPreview) {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text("Entry Write-Up Preview (Untrusted External Text)")
                                            .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                        Text(verbatim: mdPreview)
                                            .font(.callout).tmWrapText()
                                            .frame(maxWidth: .infinity, alignment: .leading)
                                            .padding(10)
                                            .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                                    }
                                }
                                manifestPreviewSection(list: list, sid: sid)
                                inspectionActionsBar(list: list, sid: sid, busyOrHoldouts: busyOrHoldouts)
                                quarantinedAndHoldoutResults(sid: sid, busyOrHoldouts: busyOrHoldouts)
                                Divider()
                                if isPublicGallery {
                                    DisclosureGroup("Requester Decision Controls", isExpanded: $showRequesterControls) {
                                        requesterDecisionControls(list: list, sub: sub, sid: sid, busyOrHoldouts: busyOrHoldouts)
                                            .padding(.top, 6)
                                    }
                                    .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                } else {
                                    requesterDecisionControls(list: list, sub: sub, sid: sid, busyOrHoldouts: busyOrHoldouts)
                                }
                            }
                        }
                    }
                }
            }
            .padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        } footer: {
            if busyOrHoldouts { ProgressView().controlSize(.small) }
            Spacer(minLength: 0)
            Button("Close") { store.activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(busyOrHoldouts).fixedSize()
        }
        .modalEditingGuard(busyOrHoldouts || hasFeedback)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("cloak.taskmarket.reviewSubmissions")
    }

    private func submissionsSelector(list: TMSubmissionsRes) -> some View {
        TaskmarketFilterableList(
            list.submissions, noun: "submissions", prompt: "Filter submissions by author, code, write-up, or status",
            query: $submissionsQuery, spacing: 6, boundedHeight: 240,
            search: {
                "\($0.submissionId ?? "") \($0.referenceCode ?? "") \($0.workerDisplayName ?? "") "
                    + "\($0.workerAddress ?? "") \($0.entryTextPreview ?? "") \($0.status ?? "")"
            }
        ) { sub in
            let sel = store.selectedSubmission?.id == sub.id
            let sid = TMH.nonEmpty(sub.submissionId)
            let authorLabel = TMH.nonEmpty(sub.workerDisplayName)
                ?? TMH.shortMiddle(sub.workerAddress ?? "(unknown)", head: 8, tail: 6)
            let codeLabel = TMH.nonEmpty(sub.referenceCode) ?? sid ?? "Submission"
            AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                VStack(alignment: .leading, spacing: 2) {
                    TMFlowLayout(spacing: 5) {
                        Text(verbatim: authorLabel).font(.callout.weight(.semibold))
                        TMDotSep()
                        Text(verbatim: codeLabel).tmLTRMono(.caption).foregroundStyle(.secondary).help(sid ?? codeLabel)
                        if sub.rejected {
                            TMDotSep()
                            Text("Rejected").font(.caption.weight(.medium)).foregroundStyle(.red)
                        } else if let st = TMH.nonEmpty(sub.status) {
                            TMDotSep()
                            Text(verbatim: st.capitalized).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        }
                    }
                    let filesList = (sub.artifacts ?? []).compactMap(\.fileName).joined(separator: ", ")
                    let fileMeta = filesList.isEmpty ? TMH.plural(sub.artifactCount ?? 0, "file") : filesList
                    Text(verbatim: fileMeta).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    if let snippet = TMH.nonEmpty(sub.entryTextPreview) {
                        Text(verbatim: snippet.replacingOccurrences(of: "\n", with: " "))
                            .font(.caption).foregroundStyle(.secondary).lineLimit(2).tmWrapText()
                    }
                }
            } trailing: {
                Button(sel ? "Selected" : "Inspect") {
                    store.selectedSubmission = sub
                    if let sid {
                        Task {
                            await store.loadSubmissionManifest(taskID: list.taskId, submissionID: sid)
                            await store.loadSandboxHoldoutVerdicts(taskID: list.taskId, submissionID: sid)
                        }
                    }
                }
                .buttonStyle(sel ? .cloakProminent : .cloakPush).controlSize(.small).fixedSize()
                .disabled(store.runningSandboxHoldouts)
            }
            .padding(8)
            .background(sel ? Color.accentColor.opacity(0.09) : Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
        }
    }

    @ViewBuilder
    private func manifestPreviewSection(list: TMSubmissionsRes, sid: String) -> some View {
        if let man = store.reviewedManifest, man.submissionId == sid {
            VStack(alignment: .leading, spacing: 8) {
                TMFlowLayout(spacing: 5) {
                    if man.commitmentVerified == true {
                        Text("Chain commitment verified").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        TMDotSep()
                    }
                    Text(man.allArtifactsHaveSha256 ? "All SHA-256 present" : "Missing SHA-256")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(man.allArtifactsHaveSha256 ? Color.secondary : Color.orange)
                }
                Text("Select a file to preview in-app:").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                TMFlowLayout(spacing: 6) {
                    ForEach(tmUniqueRows(man.artifacts)) { entry in
                        let art = entry.item
                        let aid = store.resolvedPreviewArtifactID(for: art, in: store.selectedSubmission) ?? art.id
                        let isSel = store.selectedPreviewArtifactID == aid
                        let isImg = (art.mimeType ?? "").lowercased().hasPrefix("image/")
                            || (art.fileName ?? "").lowercased().hasSuffix(".gif")
                        Button {
                            Task {
                                await store.fetchArtifactPreview(
                                    taskID: list.taskId, submissionID: sid, artifactID: aid,
                                    fileName: art.fileName, mimeType: art.mimeType, expectedSha256: art.sha256
                                )
                            }
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: isImg ? "photo.on.rectangle.angled" : "doc.text")
                                Text(verbatim: art.fileName ?? aid).lineLimit(1).truncationMode(.middle)
                                if let sz = art.sizeBytes {
                                    Text(verbatim: "(\(CloakByteFormat.string(sz)))")
                                        .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                                }
                            }
                        }
                        .buttonStyle(isSel ? .cloakProminent : .cloakPush).controlSize(.small)
                    }
                }
                if store.loadingPreviewArtifactID != nil {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Loading safe artifact preview…").font(.caption).foregroundStyle(.secondary)
                    }
                } else if let perr = store.previewError {
                    InlineNoticeBanner(perr, tone: .attention)
                } else if let selID = store.selectedPreviewArtifactID,
                          let preview = store.artifactPreview(taskID: list.taskId, submissionID: sid, artifactID: selID) {
                    ArtifactRichPreviewCard(preview: preview)
                }
            }
        }
    }

    private func inspectionActionsBar(list: TMSubmissionsRes, sid: String, busyOrHoldouts: Bool) -> some View {
        let sandboxCmdChecks: [(id: String, command: String)] = (store.quarantinedReport?.holdoutReport?.results ?? [])
            .filter { $0.status == "unsupported" }
            .compactMap { chk in TMH.nonEmpty(chk.command).map { (chk.id, $0) } }
        let hasCleanRoom = (store.snap?.cleanRooms ?? []).contains { $0.taskId == list.taskId || $0.cleanRoomId == list.taskId }
        return TMFlowLayout(spacing: 8) {
            Button("Inspect & Run Hidden Auto-Grading") {
                Task { await store.inspectSubmissionQuarantined(taskID: list.taskId, submissionID: sid) }
            }
            .tmPushButton().disabled(busyOrHoldouts)
            if !sandboxCmdChecks.isEmpty {
                if store.runningSandboxHoldouts {
                    Button("Stop Hidden Tests") { store.cancelSandboxHoldouts() }.tmPushButton().tint(.orange)
                } else {
                    Button("Run Hidden Tests in Pi Sandbox") {
                        Task { await store.runSandboxHoldoutsInPi(taskID: list.taskId, submissionID: sid, checks: sandboxCmdChecks) }
                    }
                    .tmPrimaryButton().disabled(store.isBusy)
                }
            }
            if hasCleanRoom {
                Button("Pick Project Folder…") {
                    Task { await store.pickReintegrationProjectFolder() }
                }
                .tmPushButton().disabled(busyOrHoldouts)
                Button("Restore Redacted Terms & Diff") {
                    Task { await store.deabstractReviewedSubmission(taskID: list.taskId, submissionID: sid) }
                }
                .tmPushButton().disabled(busyOrHoldouts)
            }
        }
    }

    @ViewBuilder
    private func quarantinedAndHoldoutResults(sid: String, busyOrHoldouts: Bool) -> some View {
        if let q = store.quarantinedReport, q.submissionId == sid {
            let risk = q.safetyRiskLevel.lowercased()
            let color: Color = risk == "low" ? .secondary : ((risk == "high" || risk == "critical") ? .red : .orange)
            VStack(alignment: .leading, spacing: 6) {
                TMFlowLayout(spacing: 5) {
                    if let hr = q.holdoutReport {
                        let score = "\(TMH.formatCount(hr.passedCount))/\(TMH.formatCount(hr.totalCount))"
                            + " (\(TMH.formatPct(hr.scorePct)))"
                        Text(verbatim: "Hidden tests: \(score)")
                            .font(.caption.weight(.medium).monospacedDigit()).foregroundStyle(hr.passed ? Color.green : Color.red)
                        TMDotSep()
                    }
                    Text(verbatim: "Safety: \(q.safetyRiskLevel.capitalized)").font(.caption.weight(.medium)).foregroundStyle(color)
                }
                if let hr = q.holdoutReport {
                    ForEach(tmUniqueRows(hr.results)) { entry in
                        let r = entry.item
                        let detail = r.status == "unsupported"
                            ? "Requires the isolated Pi MicroVM sandbox to evaluate (never runs on your Mac host)."
                            : r.detail
                        let col: Color = r.status == "passed" ? .green : (r.status == "unsupported" ? .orange : .red)
                        Text(verbatim: "• [\(r.status.uppercased())] \(r.label): \(detail)")
                            .font(.caption2).foregroundStyle(col).tmWrapText()
                    }
                }
            }
            .tmItemCard(padding: 10, radius: 8)
        }
        if !store.sandboxHoldoutVerdicts.isEmpty {
            VStack(alignment: .leading, spacing: 4) {
                Text("Pi MicroVM Holdout Verdicts").font(.caption.weight(.semibold))
                ForEach(tmUniqueRows(store.sandboxHoldoutVerdicts)) { entry in
                    let v = entry.item
                    AdaptiveSplitRow(spacing: 6, trailingWrap: .trailing) {
                        TMFlowLayout(spacing: 5) {
                            Text(verbatim: v.passed ? "Pass (exit 0)" : "Fail (exit \(v.exitStatus))")
                                .font(.caption.weight(.medium).monospacedDigit()).foregroundStyle(v.passed ? Color.green : Color.red)
                            TMDotSep()
                            Text(verbatim: v.command).font(.caption.monospaced()).lineLimit(1).truncationMode(.tail)
                                .environment(\.layoutDirection, .leftToRight).help(v.command)
                        }
                    } trailing: {
                        Text(verbatim: "sha256 \(v.outputSha256.prefix(10))…")
                            .tmLTRMono(.caption2.monospaced()).foregroundStyle(.secondary).help(v.outputSha256)
                    }
                }
            }
            .tmItemCard(padding: 10, radius: 8)
        }
        if let deabs = store.deabstractResult {
            VStack(alignment: .leading, spacing: 6) {
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    Text(verbatim: "\(TMH.plural(deabs.totalRestored, "term")) restored")
                        .font(.caption.weight(.medium).monospacedDigit()).foregroundStyle(.secondary)
                } trailing: {
                    if deabs.stagedDiffManifest != nil {
                        Button(store.reintegrationOutcome != nil ? "Applied" : "Apply Diff to Project") {
                            Task { await store.applyCleanRoomReintegration() }
                        }
                        .tmPrimaryButton().disabled(busyOrHoldouts || store.reintegrationOutcome != nil)
                    }
                }
                if let applied = store.reintegrationOutcome {
                    Text(verbatim: "Applied cleanly: \(applied.appliedPaths.joined(separator: ", "))")
                        .font(.caption2).foregroundStyle(.green)
                }
            }
            .padding(10).background(Color.accentColor.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
        }
    }

    private func requesterDecisionControls(
        list: TMSubmissionsRes, sub: TMSubmissionSummary, sid: String, busyOrHoldouts: Bool
    ) -> some View {
        let bundleEval = store.selectedTaskBundle?.id == list.taskId
            ? TMH.nonEmpty(store.selectedTaskBundle?.detail.summary.settlement.evaluator) : nil
        let resolvedEval = TMH.nonEmpty(evaluatorAddress) ?? bundleEval
        let w = sub.workerAddress ?? ""
        let acceptReason: String? = busyOrHoldouts ? "Working…"
            : (resolvedEval != nil ? "Settled automatically by assigned evaluator."
            : (sub.rejected ? "This submission was already rejected."
            : (w.isEmpty ? "Worker address is missing on this submission." : nil)))
        return VStack(alignment: .leading, spacing: 8) {
            if let evalAddr = resolvedEval {
                let shortEval = TMH.shortMiddle(evalAddr, head: 8, tail: 6)
                InlineNoticeBanner(
                    text: "Settled automatically by assigned evaluator (\(shortEval)) — direct Accept & Pay is disabled.",
                    tone: .attention, symbol: "person.badge.shield.checkmark"
                ) {
                    Button("Appeal Verdict…") {
                        store.appealReason = ""
                        let tTitle = "Task \(TMH.shortMiddle(list.taskId, head: 10, tail: 6))"
                        store.activeSheet = .appealComposer(taskID: list.taskId, title: tTitle)
                    }
                    .tmPushButton()
                }
            }
            TMFlowLayout(spacing: 8) {
                TMLabeledInput("Escrow USD", text: $store.reviewEscrowUSD, placeholder: "1.00", width: escrowWidth)
                TMLabeledInput("Fee USD", text: $store.reviewFeeUSD, placeholder: "0.05", width: feeWidth)
                TMLabeledInput(
                    "Structured Feedback / Rejection Reason", text: $store.reviewFeedback,
                    placeholder: "What should be revised or why rejected?", width: 160, maxWidth: 380
                )
            }
            TMFlowLayout(spacing: 8) {
                Button("Accept & Pay Worker (Touch ID)") {
                    let body = TMH.encodeJSONObject(["worker": w, "submissionId": sid])
                    Task {
                        await store.prepareActionWithGate(
                            kind: "acceptSubmission", taskID: list.taskId, worker: w, submissionID: sid, bodyJSON: body,
                            escrowMicro: TMH.parseMicro(store.reviewEscrowUSD), feeMicro: TMH.parseMicro(store.reviewFeeUSD)
                        )
                    }
                }
                .buttonStyle(.cloakProminent).disabled(acceptReason != nil)
                .tip(acceptReason ?? "Accept this submission and release escrowed payout with Touch ID.")
                decisionBtn(
                    "Request Revision", kind: "requestRevision", taskID: list.taskId, worker: w, submissionID: sid,
                    bodyJSON: "{\"feedback\":\(TMH.jsonString(store.reviewFeedback))}", disabled: sub.rejected || busyOrHoldouts
                )
                decisionBtn(
                    "Reject Delivery (Claim)", kind: "rejectDelivery", taskID: list.taskId, worker: w, submissionID: sid,
                    bodyJSON: "{\"reason\":\(TMH.jsonString(store.reviewFeedback))}",
                    tint: .red, disabled: sub.rejected || busyOrHoldouts
                )
                decisionBtn(
                    "Reject Entry (Bounty)", kind: "rejectSubmission", taskID: list.taskId, worker: w, submissionID: sid,
                    bodyJSON: TMH.encodeJSONObject(["worker": w, "reason": store.reviewFeedback]),
                    tint: .red, disabled: w.isEmpty || sub.rejected || busyOrHoldouts
                )
            }
        }
    }

    private func decisionBtn(
        _ title: String, kind: String, taskID: String, worker: String, submissionID: String,
        bodyJSON: String, tint: Color? = nil, disabled: Bool
    ) -> some View {
        Button(title) {
            Task {
                await store.prepareActionWithGate(
                    kind: kind, taskID: taskID, worker: worker, submissionID: submissionID,
                    bodyJSON: bodyJSON, feeMicro: TMH.parseMicro(store.reviewFeeUSD)
                )
            }
        }
        .buttonStyle(.cloakPush).tint(tint).disabled(disabled)
    }
}

// MARK: - Rich In-App Artifact Renderer

struct ArtifactRichPreviewCard: View {
    let preview: TMArtifactPreview
    @State private var decodedImageData: Data?
    @Environment(\.colorScheme) private var colorScheme

    private var shaMeta: (label: String, color: Color) {
        let pfx = preview.sha256.prefix(10)
        if !preview.truncated && preview.hashMatched == true { return ("SHA-256 verified · \(pfx)…", .secondary) }
        if !preview.truncated && preview.hashMatched == false { return ("SHA-256 mismatch", .red) }
        if preview.truncated { return ("Truncated — SHA-256 unverified · \(pfx)…", .orange) }
        return ("Preview SHA-256 · \(pfx)…", .secondary)
    }

    var body: some View {
        let sha = shaMeta
        VStack(alignment: .leading, spacing: 8) {
            AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                VStack(alignment: .leading, spacing: 2) {
                    TMFlowLayout(spacing: 5) {
                        Text(verbatim: preview.fileName).font(.callout.weight(.semibold))
                            .lineLimit(1).truncationMode(.middle).help(preview.fileName)
                        TMDotSep()
                        Text(verbatim: "\(CloakByteFormat.string(preview.sizeBytes)) · \(preview.renderKind.uppercased())")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    Text(verbatim: sha.label).font(.caption.weight(.medium).monospaced()).foregroundStyle(sha.color)
                        .environment(\.layoutDirection, .leftToRight).help(preview.sha256)
                }
            } trailing: {
                if let text = preview.textPreview, !text.isEmpty {
                    CopyActionButton("Copy", text: text).controlSize(.mini).fixedSize()
                }
            }
            if preview.safety.flagged {
                let risk = preview.safety.riskLevel.uppercased()
                let reasons = preview.safety.reasons.joined(separator: " · ")
                InlineNoticeBanner(
                    "Untrusted submission warning (\(risk)): \(reasons)",
                    tone: .blocked, symbol: "exclamationmark.shield.fill"
                )
            } else {
                Text(verbatim: preview.untrustedDataWarning).font(.caption2).foregroundStyle(.secondary)
            }
            switch preview.renderKind.lowercased() {
            case "csv": csvGridView
            case "diff": diffPreviewView
            case "image": imagePreviewView
            case "markdown": markdownPreviewView
            case "code", "json", "text":
                ScrollView([.horizontal, .vertical]) {
                    Text(verbatim: preview.textPreview ?? "").font(.caption.monospaced())
                        .environment(\.layoutDirection, .leftToRight)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(10)
                }
                .tmPreviewBox(maxHeight: 240)
            default:
                let suffix = (!preview.truncated && preview.hashMatched == true)
                    ? "SHA-256 digest verified against manifest." : "Preview SHA-256 digest computed locally."
                Text(verbatim: "Binary artifact (\(CloakByteFormat.string(preview.sizeBytes))). \(suffix)")
                    .font(.caption).foregroundStyle(.secondary).padding(10)
            }
            if preview.truncated {
                Text(verbatim: "Preview truncated for safety (\(CloakByteFormat.string(preview.sizeBytes)) total).")
                    .font(.caption2).foregroundStyle(.secondary)
            }
        }
        .padding(12).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
        .task(id: preview.imageDataUrl) {
            decodedImageData = preview.renderKind.lowercased() == "image"
                ? TMH.decodeRasterImageData(fromDataURL: preview.imageDataUrl) : nil
        }
    }

    private var csvGridView: some View {
        let visibleRows = Array(preview.csvRows.prefix(100))
        let colCount = max(preview.csvHeaders.count, visibleRows.map(\.count).max() ?? 0)
        return VStack(alignment: .leading, spacing: 4) {
            ScrollView([.horizontal, .vertical]) {
                Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 0) {
                    if !preview.csvHeaders.isEmpty {
                        GridRow {
                            ForEach(0..<colCount, id: \.self) {
                                csvCell($0 < preview.csvHeaders.count ? preview.csvHeaders[$0] : "", header: true)
                            }
                        }
                        .background(Color.primary.opacity(0.07))
                        Divider().gridCellUnsizedAxes(.horizontal)
                    }
                    ForEach(Array(visibleRows.enumerated()), id: \.offset) { rIdx, row in
                        GridRow {
                            ForEach(0..<colCount, id: \.self) {
                                csvCell($0 < row.count ? row[$0] : "", header: false)
                            }
                        }
                        .background(rIdx.isMultiple(of: 2) ? Color.clear : Color.primary.opacity(0.025))
                    }
                }
            }
            .tmPreviewBox(maxHeight: 240)
            if preview.csvRows.count > 100 {
                Text(verbatim: "Showing 100 of \(TMH.formatCount(preview.csvRows.count)) rows.")
                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
            }
        }
    }

    private func csvCell(_ text: String, header: Bool) -> some View {
        Text(verbatim: text).font(header ? .caption.weight(.semibold) : .caption.monospacedDigit())
            .lineLimit(1).truncationMode(.tail)
            .frame(minWidth: 96, maxWidth: 260, alignment: .leading)
            .padding(.horizontal, 8).padding(.vertical, header ? 6 : 5).help(text)
    }

    private var diffPreviewView: some View {
        let lines = (preview.textPreview ?? "").components(separatedBy: .newlines)
        return ScrollView([.horizontal, .vertical]) {
            LazyVStack(alignment: .leading, spacing: 1) {
                ForEach(Array(lines.prefix(300).enumerated()), id: \.offset) { _, line in
                    let isAdd = line.hasPrefix("+") && !line.hasPrefix("+++")
                    let isDel = line.hasPrefix("-") && !line.hasPrefix("---")
                    let isHunk = line.hasPrefix("@@")
                    let fg: Color = isAdd ? .green : (isDel ? .red : (isHunk ? Color.accentColor : .primary))
                    let bg: Color = isAdd ? Color.green.opacity(0.14)
                        : (isDel ? Color.red.opacity(0.14) : (isHunk ? Color.accentColor.opacity(0.12) : .clear))
                    Text(verbatim: line.isEmpty ? " " : line).font(.caption.monospaced()).foregroundStyle(fg)
                        .padding(.horizontal, 6).padding(.vertical, 1).frame(maxWidth: .infinity, alignment: .leading)
                        .background(bg)
                }
            }
            .environment(\.layoutDirection, .leftToRight)
        }
        .tmPreviewBox(maxHeight: 260)
    }

    private var markdownPreviewView: some View {
        VStack(alignment: .leading, spacing: 4) {
            ScrollView {
                Text(TMH.sanitizedUntrustedMarkdown(preview.textPreview ?? ""))
                    .font(.callout).tmWrapText().frame(maxWidth: .infinity, alignment: .leading).padding(10)
            }
            .environment(\.openURL, OpenURLAction { _ in .discarded }).tmPreviewBox(maxHeight: 240)
            Text("Links are disabled in untrusted Markdown previews.").font(.caption2).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private var imagePreviewView: some View {
        if let rawData = decodedImageData {
            TMAnimatedRasterView(data: rawData)
                .frame(maxWidth: .infinity, minHeight: 160, maxHeight: 300).padding(8)
                .background(
                    Color.white.opacity(colorScheme == .dark ? 0.92 : 1.0),
                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                )
                .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(.separator))
        } else {
            Text("Raster image preview unavailable (only PNG, JPEG, WebP, and GIF are rendered; SVG is blocked).")
                .font(.caption).foregroundStyle(.secondary).padding(8)
        }
    }
}

// MARK: - Activity, Audit & Recovery Sheet

struct TaskmarketActivityAuditSheet: View {
    enum AuditTab: String, CaseIterable, Identifiable {
        case ops = "Operations", events = "Events", playbook = "Playbook & LoRA"
        case deadEnds = "Dead-Ends", manual = "Manual Ops"
        var id: String { rawValue }
    }

    @Bindable var store: TaskmarketStore
    @State private var tab: AuditTab = .ops
    @State private var filterQueries: [String: String] = [:]
    @ScaledMetric(relativeTo: .body) private var taskFieldWidth: CGFloat = 170
    @ScaledMetric(relativeTo: .body) private var workerFieldWidth: CGFloat = 170
    @ScaledMetric(relativeTo: .body) private var noteFieldWidth: CGFloat = 160
    @ScaledMetric(relativeTo: .body) private var feeFieldWidth: CGFloat = 74

    init(store: TaskmarketStore) { self.store = store }
    init(store: TaskmarketStore, pageLimits _: Binding<[String: Int]>) { self.store = store }

    private func filterBinding(_ key: String) -> Binding<String> {
        Binding(get: { filterQueries[key] ?? "" }, set: { filterQueries[key] = $0 })
    }

    private var hasUnsavedDraft: Bool {
        TMH.nonEmpty(store.deadEndTitle) != nil
            || TMH.nonEmpty(store.deadEndRule) != nil
            || TMH.nonEmpty(store.actionNote) != nil
    }

    var body: some View {
        ActionSheetChrome(
            title: "Activity, Audit & Recovery",
            subtitle: "Durable operation journal, market events, local model P&L, and dead-end memory",
            symbol: "clock.arrow.trianglehead.counterclockwise.rotate.90",
            width: 780, minWidth: 340, minHeight: 440, height: 600,
            onDismissRequest: { if !store.isBusy && !hasUnsavedDraft { store.activeSheet = nil } }
        ) {
            VStack(spacing: 0) {
                AdaptiveSegmentedPicker(title: "Audit Section", selection: $tab) {
                    ForEach(AuditTab.allCases) { Text($0.rawValue).tag($0) }
                }
                .padding(.horizontal, 18).padding(.vertical, 10)
                Divider()
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        if let err = store.errorText, !err.isEmpty {
                            InlineNoticeBanner(text: err, tone: .blocked, onDismiss: { store.errorText = nil }) {
                                if store.isLegalAcceptanceError {
                                    Button("Review Legal Terms…") { store.openLegalConsent() }.tmPrimaryButton()
                                }
                            }
                        }
                        switch tab {
                        case .ops: opsSection
                        case .events: eventsSection
                        case .playbook: playbookSection
                        case .deadEnds: deadEndsSection
                        case .manual: manualSection
                        }
                    }
                    .padding(18).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        } footer: {
            if store.isBusy { ProgressView().controlSize(.small) }
            Spacer(minLength: 4)
            Button("Done") { store.activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
        }
        .modalEditingGuard(store.isBusy || hasUnsavedDraft)
    }

    @ViewBuilder
    private var opsSection: some View {
        let ops = store.snap?.operations ?? []
        if ops.isEmpty {
            Text("No persisted Taskmarket operations yet.").font(.callout).foregroundStyle(.secondary)
        } else {
            TaskmarketFilterableList(
                ops, noun: "operations", prompt: "Filter operations by summary, phase, task ID, or agent",
                query: filterBinding("auditOps"),
                search: { "\($0.approvalSummary) \($0.exactEffect) \($0.phase) \($0.taskId ?? "") \($0.proposedBy ?? "")" }
            ) { op in
                let isRec = TMH.isRecoverable(op.phase)
                let phaseColor: Color = op.phase == "failed" ? .red : (isRec ? .orange : .secondary)
                let meta = [op.biometricVerified ? "Touch ID" : nil, TMH.nonEmpty(op.proposedBy).map { "Agent: \($0)" }]
                    .compactMap { $0 }.joined(separator: " · ")
                VStack(alignment: .leading, spacing: 6) {
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 2, trailingWrap: .trailing) {
                        Text(verbatim: op.approvalSummary).font(.callout.weight(.semibold))
                    } trailing: {
                        TMFlowLayout(spacing: 5) {
                            Text(verbatim: op.phase.capitalized).font(.caption.weight(.medium)).foregroundStyle(phaseColor)
                            if !meta.isEmpty { Text(verbatim: "· \(meta)").font(.caption).foregroundStyle(.secondary) }
                        }
                    }
                    Text(verbatim: "\(op.exactEffect) · max \(TMH.formatMicro(op.approvedMaxMicroUsd))")
                        .font(.caption).foregroundStyle(.secondary)
                    TMFlowLayout(spacing: 6) {
                        if isRec {
                            Button("Resume / Reconcile") { Task { await store.retryOp(op.opId) } }
                                .tmPrimaryButton().tint(.orange).disabled(store.isBusy)
                        } else if op.phase == "prepared" {
                            Button("Confirm with Touch ID…") { store.activeSheet = .approval(op) }
                                .tmPrimaryButton().disabled(store.isBusy)
                        } else if op.phase == "approved" {
                            Button("Retry Execution") { Task { await store.executeOp(op.opId) } }
                                .tmPrimaryButton().disabled(store.isBusy)
                        }
                        if TMH.isCancelable(op.phase) {
                            Button("Cancel") { Task { await store.cancelOp(op.opId) } }.tmPushButton().disabled(store.isBusy)
                        }
                    }
                    if let err = op.lastError {
                        Text(verbatim: err).font(.caption2).foregroundStyle(.red).tmWrapText()
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).tmItemCard(padding: 10, radius: 8)
            }
        }
    }

    @ViewBuilder
    private var eventsSection: some View {
        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
            Text("Market Events (\(TMH.formatCount(store.snap?.events.count ?? 0)))").font(.headline).monospacedDigit()
        } trailing: {
            TMFlowLayout(spacing: 6) {
                if store.unreadEventCount > 0 {
                    Button("Mark All Seen") { Task { await store.markLatestEventsSeen() } }
                        .tmPushButton().disabled(store.isBusy)
                }
                Button("Poll Now") { Task { await store.pollEvents() } }
                    .tmPrimaryButton().disabled(store.isBusy).accessibilityIdentifier("cloak.taskmarket.pollEvents")
            }
        }
        let events = Array((store.snap?.events ?? []).reversed())
        if events.isEmpty {
            Text("No market events recorded yet.").font(.callout).foregroundStyle(.secondary)
        } else {
            TaskmarketFilterableList(
                events, noun: "market events", prompt: "Filter market events by kind or task ID",
                query: filterBinding("auditEvents"), spacing: 4, search: { "\($0.kind) \($0.taskId ?? "") \($0.id)" }
            ) { ev in
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    TMFlowLayout(spacing: 6) {
                        Text(verbatim: ev.kind).font(.callout.weight(.medium))
                        if let tid = ev.taskId { TMPartyLabel(display: tid, fullTooltip: tid, style: .secondary) }
                    }
                } trailing: {
                    Text(verbatim: TMH.formatIsoShort(ev.createdAt)).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                }
                .padding(.vertical, 3)
            }
        }
    }

    @ViewBuilder
    private var playbookSection: some View {
        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
            Text("Local Model P&L & Specialist LoRA Flywheel").font(.headline)
        } trailing: {
            Button("Export LoRA JSONL…") { Task { await store.exportLoraJSONL() } }
                .tmPushButton().disabled(store.isBusy).accessibilityIdentifier("cloak.taskmarket.playbook.exportLora")
        }
        if let rows = store.snap?.modelLeaderboard, !rows.isEmpty {
            TaskmarketFilterableList(
                rows, noun: "model records", prompt: "Filter models by model ID or category",
                query: filterBinding("auditLeaderboard"), spacing: 6,
                search: { "\($0.modelId) \($0.category) \($0.harnessId ?? "") \($0.adapterId ?? "")" }
            ) { r in
                let acc = "\(TMH.formatPct(r.acceptRatePct)) (\(TMH.formatCount(r.accepted))/\(TMH.formatCount(r.attempts)))"
                let stats = "Accept \(acc) · Avg ★\(TMH.formatRating(r.avgRating))"
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: "\(r.modelId) · \(r.category)").font(.callout.weight(.medium))
                            .lineLimit(1).truncationMode(.middle).help("\(r.modelId) · \(r.category)")
                        Text(verbatim: stats).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                } trailing: {
                    VStack(alignment: .trailing) {
                        Text(verbatim: TMH.formatSignedMicro(r.totalNetProfitMicroUsd))
                            .tmAmountText().foregroundStyle(r.totalNetProfitMicroUsd >= 0 ? .green : .red)
                        Text(verbatim: TMH.formatSignedUsdPerHour(r.netUsdPerHour))
                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    }
                }
                .tmItemCard()
            }
        } else {
            Text("No completed task outcomes recorded yet.").font(.caption).foregroundStyle(.secondary)
        }
        if let candidates = store.snap?.loraCandidates, !candidates.isEmpty {
            Divider()
            Text("Category LoRA Candidates (Blocks Quality Regressions)").font(.callout.weight(.semibold))
            TaskmarketFilterableList(
                candidates, noun: "LoRA candidates", prompt: "Filter LoRA candidates by category or base model",
                query: filterBinding("auditLora"), spacing: 6, search: { "\($0.category) \($0.headline) \($0.topBaseModel)" }
            ) { cand in
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: cand.category).font(.callout.weight(.semibold))
                        Text(verbatim: cand.headline).font(.caption2).foregroundStyle(.secondary).tmWrapText()
                    }
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        if cand.readyToTrain {
                            Button("Prepare Dataset") {
                                Task { await store.prepareLoraFlywheel(category: cand.category, baseModel: cand.topBaseModel) }
                            }
                            .tmPrimaryButton().disabled(store.isBusy)
                        }
                        if cand.promotedAdapter != nil {
                            Button("Roll Back") { Task { await store.rollbackSpecialistAdapter(category: cand.category) } }
                                .tmPushButton().disabled(store.isBusy)
                        }
                    }
                }
                .tmItemCard()
            }
        }
    }

    @ViewBuilder
    private var deadEndsSection: some View {
        let des = store.snap?.deadEnds ?? []
        Text("Cross-Harness Dead-End Memory (\(TMH.formatCount(des.count)))").font(.headline).monospacedDigit()
        if des.isEmpty {
            Text("When any agent records a dead-end, Cloak scrubs secrets and injects the avoidance rule into future workspaces.")
                .font(.caption).foregroundStyle(.secondary)
        } else {
            TaskmarketFilterableList(
                des, noun: "dead-ends", prompt: "Filter dead-ends by title, scope, or rule",
                query: filterBinding("auditDeadEnds"), spacing: 6, search: { "\($0.title) \($0.scope) \($0.avoidanceRule)" }
            ) { de in
                VStack(alignment: .leading, spacing: 3) {
                    TMFlowLayout(spacing: 5) {
                        Text(verbatim: de.title).font(.callout.weight(.semibold))
                        if let scope = TMH.nonEmpty(de.scope) {
                            TMDotSep()
                            Text(verbatim: scope).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        }
                    }
                    Text(verbatim: "Avoid: \(de.avoidanceRule)").font(.caption).foregroundStyle(.secondary).tmWrapText()
                }
                .frame(maxWidth: .infinity, alignment: .leading).tmItemCard()
            }
        }
        Divider()
        VStack(alignment: .leading, spacing: 6) {
            Text("Record Dead-End Rule").font(.caption.weight(.semibold))
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 120, trailingWrap: .leading) {
                TextField("Scope", text: $store.deadEndScope, prompt: Text("rust-audit")).textFieldStyle(.roundedBorder)
            } trailing: {
                TextField("Title", text: $store.deadEndTitle, prompt: Text("Avoid approach X")).textFieldStyle(.roundedBorder)
            }
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 140, trailingWrap: .trailing) {
                TextField("Avoidance rule", text: $store.deadEndRule, prompt: Text("Always do Y instead")).textFieldStyle(.roundedBorder)
            } trailing: {
                Button("Record") { Task { await store.recordDeadEnd() } }.tmPrimaryButton().disabled(store.isBusy)
            }
        }
    }

    @ViewBuilder
    private var manualSection: some View {
        Text("Prepare Manual Protocol Operation").font(.headline)
        TMFlowLayout(spacing: 8) {
            Picker("Action", selection: $store.manualAction) {
                ForEach(TaskmarketManualAction.allCases) { Text($0.label).tag($0) }
            }
            .pickerStyle(.menu).fixedSize()
            TextField("Task ID", text: $store.actionTaskID, prompt: Text("0x… Task ID"))
                .textFieldStyle(.roundedBorder).frame(width: taskFieldWidth).environment(\.layoutDirection, .leftToRight)
            TextField("Worker 0x…", text: $store.actionWorker, prompt: Text("Worker 0x…"))
                .textFieldStyle(.roundedBorder).frame(width: workerFieldWidth).environment(\.layoutDirection, .leftToRight)
            TextField("Note / Amount", text: $store.actionNote, prompt: Text("Optional note"))
                .textFieldStyle(.roundedBorder).frame(width: noteFieldWidth)
            TextField("Fee USD", text: $store.actionFeeUSD, prompt: Text("0.05"))
                .textFieldStyle(.roundedBorder).frame(width: feeFieldWidth)
            Button("Prepare & Confirm…") {
                let body = store.manualAction.requestBodyJSON(worker: store.actionWorker, note: store.actionNote)
                Task {
                    await store.prepareActionWithGate(
                        kind: store.manualAction.rawValue, taskID: TMH.nonEmpty(store.actionTaskID),
                        worker: TMH.nonEmpty(store.actionWorker), artifactID: TMH.nonEmpty(store.actionArtifactID),
                        bodyJSON: body, escrowMicro: TMH.parseMicro(store.actionEscrowUSD),
                        feeMicro: TMH.parseMicro(store.actionFeeUSD)
                    )
                }
            }
            .tmPrimaryButton().disabled(TMH.nonEmpty(store.actionTaskID) == nil || store.isBusy)
        }
    }
}
