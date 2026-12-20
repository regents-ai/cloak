import AppKit
import CloakChat
import CloakFFI
import SwiftUI
import UniformTypeIdentifiers

/// Pre-send cloud request review sheet ("Review request").
struct CloudRequestReviewSheet: View {
    let prepared: PreparedCloudRequest
    let staleNotice: String?
    var requiresLocalRewrite = false
    var privateTerms: [String] = []
    var spendPolicy: SpendPolicy = .disabled
    var spendSnapshot: SpendSnapshot = .empty
    let onRefresh: () -> Void
    var onEdit: ((String?) -> Void)? = nil
    var onApplyEditedQuestion: ((String) -> Void)? = nil
    let onSend: () -> Void
    let onCancel: () -> Void

    @State private var showAliasMap = false
    @State private var showIncludedMessages = false
    @State private var details = false
    @State private var paranoidReview: CloakFFI.ParanoidReviewDTO?

    var body: some View {
        let isQuote = prepared.requiresQuote
        let primaryTitle = requiresLocalRewrite && !prepared.rewrittenLocally ? "Rewrite locally…"
            : isQuote ? "Send for Quote" : "Send to \(prepared.providerName)"
        let title = isQuote ? prepared.spending.method.replacingOccurrences(of: " x402", with: "") : "Review request"
        let small = isQuote && !details && prepared.wireMessages.count == 1 && prepared.replacementCount == 0
            && staleNotice == nil && prepared.degradedNotice == nil && paranoidReview?.stillReveals.isEmpty != false
            && paranoidReview?.blockedReason == nil && !requiresLocalRewrite
            && !exceedsMessageClamp(prepared.outgoingText, charLimit: 220, lineLimit: 3)
        ActionSheetChrome(title: title, subtitle: isQuote ? nil : prepared.destination,
                          symbol: isQuote ? nil : "eye.circle.fill", width: 520, height: small ? 180 : 530,
                          onDismissRequest: onCancel, headerTrailing: {
            if isQuote, let onEdit {
                BoundlessModelMenu(model: prepared.modelName) { onEdit($0) }.frame(maxWidth: 265)
            }
        }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let staleNotice { InlineNoticeBanner(staleNotice, title: "Request updated", tone: .attention, symbol: "arrow.triangle.2.circlepath") }
                    if requiresLocalRewrite && !prepared.rewrittenLocally { InlineNoticeBanner("Prompt rewriting is required under Anon only. Cloak will rewrite this prompt on this Mac before sending.", title: "Rewrite required", tone: .attention, symbol: "pencil.line") }
                    if let degraded = prepared.degradedNotice { InlineNoticeBanner(degraded, title: "Reduced protection", tone: .attention, symbol: "exclamationmark.shield.fill") }

                    OutgoingMessageBox(text: paranoidReview?.questionSent ?? prepared.outgoingText)
                    if let pr = paranoidReview, !pr.stillReveals.isEmpty || pr.blockedReason != nil {
                        InspectorCard("Privacy", symbol: "eye.trianglebadge.exclamationmark") {
                            ForEach(pr.stillReveals) { fact in
                                HStack(alignment: .top, spacing: 8) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text("\(fact.isCombination ? "Combination risk" : fact.category): \(fact.excerpt)")
                                            .font(.caption.weight(.semibold)).foregroundStyle(.orange)
                                        Text(fact.reason).font(.caption2).foregroundStyle(.secondary)
                                    }
                                    Spacer(minLength: 4)
                                    if !fact.isCombination {
                                        Button("Remove") {
                                            let priorUserTurns = prepared.wireMessages.dropLast()
                                                .filter { $0.role == "user" }.map(\.content)
                                            if let next = try? CloakFFI.paranoidRemoveFact(
                                                review: pr,
                                                factID: fact.id,
                                                privateTerms: privateTerms,
                                                priorUserTurns: priorUserTurns
                                            ) {
                                                paranoidReview = next
                                                onApplyEditedQuestion?(next.questionSent)
                                            }
                                        }.controlSize(.mini)
                                    }
                                }
                            }
                            if let blocked = pr.blockedReason {
                                InlineNoticeBanner(blocked, title: "Send paused", tone: .attention, symbol: "pause.circle")
                            }
                        }
                    }
                    if prepared.replacementCount > 0 {
                        InspectorReplacementsCard(count: prepared.replacementCount, replacements: prepared.replacements,
                            disclaimer: nil, memoryNote: "Only on this Mac", isExpanded: $showAliasMap)
                    }
                    if prepared.wireMessages.count > 1 {
                        InspectorContextCard(context: prepared.includedContext, wireMessages: prepared.wireMessages,
                                             showPrivateTerms: true, isExpanded: $showIncludedMessages)
                    }
                    if !isQuote || details {
                        VStack(alignment: .leading, spacing: 8) {
                            KeyValueRow("Model", value: prepared.modelName, labelWidth: 86)
                            KeyValueRow("Connection", value: prepared.transport, labelWidth: 86)
                            if prepared.rewrittenLocally { Label("Rewritten on this Mac", systemImage: "pencil") }
                            if prepared.restoresInReply { Text("Cloak restores recognized placeholders on this Mac.") }
                            if prepared.wireMessages.count <= 1 { Text(prepared.includedContext.localContextExcludedNote) }
                            if let pr = paranoidReview { Text(pr.quote.privacyBoundaryNote) }
                            KeyValueRow("Payment", value: prepared.spending.method, labelWidth: 86)
                            if let est = prepared.costEstimate {
                                KeyValueRow("Input", value: "~\(est.estimatedInputTokens.formatted()) tokens", labelWidth: 86)
                                if let rate = est.formattedRate { KeyValueRow("Rate", value: rate, labelWidth: 86) }
                                if let range = est.formattedEstimatedRange { KeyValueRow("Estimate", value: range, labelWidth: 86) }
                                if !isQuote, let hold = est.formattedProtocolMaxHold { KeyValueRow("Max hold", value: hold) }
                                if !est.isCapacityWarning, let note = est.availableCapacityNote { Text(note) }
                            }
                            Text(prepared.spending.detail)
                        }.font(.callout).foregroundStyle(.secondary).padding(.top, 6)
                    }
                    if let estimate = prepared.costEstimate, estimate.isCapacityWarning, let note = estimate.availableCapacityNote {
                        Label(note, systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(.orange)
                    }
                }.padding(18)
            }
        } footer: {
            Button(isQuote ? "Edit" : "Cancel", role: .cancel) {
                if isQuote, let onEdit { onEdit(nil) } else { onCancel() }
            }.keyboardShortcut(.cancelAction)
            if isQuote {
                Button("Request details", systemImage: details ? "info.circle.fill" : "info.circle") { details.toggle() }
                    .labelStyle(.iconOnly).help("Request details")
            }
            Button("Refresh", systemImage: "arrow.clockwise", action: onRefresh).labelStyle(.iconOnly)
                .help("Refresh privacy checks and pricing")
            Spacer(minLength: 2)
            Button(primaryTitle, action: onSend).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
                .disabled(paranoidReview?.blockedReason != nil)
                .help(isQuote ? "Share these messages with Boundless for a quote. Pay separately." : primaryTitle)
        }.textSelection(.enabled).onAppear { loadParanoidReview() }.onChange(of: prepared.id) { _, _ in loadParanoidReview() }
    }

    private func loadParanoidReview() {
        let lowerProvider = prepared.providerName.lowercased()
        let boundaryNote: String
        if lowerProvider.contains("anon") || lowerProvider.contains("zkapi") {
            boundaryNote = "zkAPI separates payment credentials from inference. The provider can still read the submitted question; Cloak does not claim confidential execution or zero retention without independent evidence."
        } else if lowerProvider.contains("near") {
            boundaryNote = "NEAR TEE encrypts requests to attested enclave hardware; Cloak reports only locally observed signatures and cannot independently audit host retention."
        } else if lowerProvider.contains("phala") || lowerProvider.contains("orbio") || lowerProvider.contains("opengradient") {
            boundaryNote = "Routed to a TEE or gateway provider; Cloak reports only locally observed checks and cannot certify provider hardware or non-logging behavior."
        } else {
            boundaryNote = "\(prepared.providerName) can read the submitted question; Cloak does not claim confidential execution or zero retention without independent evidence."
        }
        let protocolHold = prepared.costEstimate?.protocolMaxHoldMicroUSD
        let maxCharge = protocolHold
            ?? prepared.costEstimate?.estimatedReplyHighMicroUSD
            ?? (spendPolicy.enabled ? spendPolicy.perCallLimitMicroUSD : nil)
        let ceilingEnforceable = (protocolHold != nil) || spendPolicy.enabled
        let remainingBudget = spendPolicy.enabled
            ? spendSnapshot.remainingTodayMicroUSD(limit: spendPolicy.dailyLimitMicroUSD)
            : nil
        let priorUserTurns = prepared.wireMessages.dropLast().filter { $0.role == "user" }.map(\.content)
        let quote = CloakFFI.ParanoidQuoteDTO(
            model: prepared.modelName, provider: prepared.providerName, destination: prepared.destination,
            privacyBoundaryNote: boundaryNote,
            maxChargeMicroUsd: maxCharge, remainingBudgetMicroUsd: remainingBudget,
            ceilingEnforceable: ceilingEnforceable, stoppableNow: true)
        paranoidReview = try? CloakFFI.paranoidPrepareReview(
            question: prepared.outgoingText,
            staysHere: [prepared.includedContext.localContextExcludedNote],
            quote: quote,
            viaTor: prepared.transport.localizedCaseInsensitiveContains("Tor"),
            privateTerms: privateTerms,
            priorUserTurns: priorUserTurns
        )
    }
}

/// Post-send immutable receipt inspector ("Receipt").
struct SentCloudReceiptSheet: View {
    let receipt: SentCloudReceipt
    let onClose: () -> Void

    @State private var showAliasMap = false
    @State private var showIncludedMessages = false
    @State private var exportedStatus: String?
    @State private var exportFailed = false
    @State private var isExporting = false
    @State private var details = false

    var body: some View {
        let boundless = receipt.providerName == "Boundless"
        let payment = boundless ? AppDelegate.current?.boundless.journal?.entries.first { $0.turnID == receipt.turnID } : nil
        let model = boundless ? BoundlessMode.modelTitle(receipt.modelName) : receipt.modelName
        ActionSheetChrome(title: "Receipt", subtitle: boundless ? nil : receipt.destination, symbol: "doc.text.magnifyingglass", width: 520,
                          height: boundless && !details && receipt.degradedNotice == nil ? 214 : 540,
                          onDismissRequest: { if !isExporting { onClose() } }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if boundless {
                        AdaptiveSplitRow {
                            HStack {
                                BrandLogoView(asset: .boundless, size: 19).accessibilityLabel("Boundless")
                                Text(verbatim: model).fontWeight(.medium).help(receipt.modelName)
                            }
                        } trailing: {
                            Text(payment?.summary ?? receipt.usage?.note ?? receipt.spending.method).monospacedDigit()
                        }
                        OutgoingMessageBox(text: receipt.outgoingText)
                    }
                    if let degraded = receipt.degradedNotice {
                        InlineNoticeBanner(degraded, title: "Reduced protection", tone: .attention, symbol: "exclamationmark.shield.fill")
                    }
                    if !boundless || details { receiptDetails }
                }.padding(18)
            }
        } footer: {
            if boundless {
                Button("Receipt details", systemImage: details ? "info.circle.fill" : "info.circle") { details.toggle() }
                    .labelStyle(.iconOnly).help("Receipt details")
            }
            Button("Export Receipt…", systemImage: "square.and.arrow.up", action: exportSingleReceipt)
                .labelStyle(.iconOnly).disabled(isExporting).help("Export Receipt…")
            if let exportedStatus {
                Text(exportedStatus).font(.caption).foregroundStyle(exportFailed ? Color.red : .secondary)
                    .lineLimit(1).truncationMode(.tail).help(exportedStatus)
            }
            Spacer(minLength: 4)
            Button("Done", action: onClose).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(isExporting).fixedSize()
        }.textSelection(.enabled).modalEditingGuard(isExporting).onExitCommand { if !isExporting { onClose() } }
        .task(id: receipt.turnID) {
            if let payment, payment.needsCheck, let mode = AppDelegate.current?.boundless, mode.rail == payment.rail {
                await mode.refresh()
            }
        }
    }

    private var receiptDetails: some View {
        VStack(alignment: .leading, spacing: 12) {
            InspectorCard("Destination", symbol: "network") {
                KeyValueRow("Route", value: receipt.destination, labelWidth: 86)
                KeyValueRow("Transport", value: receipt.transport, labelWidth: 86)
                KeyValueRow("Sent", value: CloakDateFormat.timestamp(receipt.sentAt), labelWidth: 86)
                KeyValueRow("Rewriting", value: receipt.rewrittenLocally ? "Rewritten on this Mac" : "Original wording", labelWidth: 86)
                if receipt.restoredPlaceholderCount > 0 {
                    let count = receipt.restoredPlaceholderCount
                    KeyValueRow("Restored on Mac", value: "\(count.formatted()) \(count == 1 ? "name" : "names")", labelWidth: 86)
                }
            }

            if let sr = receipt.surplusReceipt {
                InspectorCard("Surplus Route & Integrity", symbol: "chart.line.downtrend.xyaxis") {
                    if let family = sr.providerFamily { KeyValueRow("Provider family", value: family, labelWidth: 86) }
                    if let servedBy = sr.servedBy { KeyValueRow("Served by", value: servedBy, labelWidth: 86) }
                    if let level = sr.privacyLevel {
                        let label = SurplusPrivacyLevel(rawValue: level)?.shortName
                            ?? level.replacingOccurrences(of: "_", with: " ").capitalized
                        KeyValueRow("Privacy level", value: label, labelWidth: 86)
                    }
                    if let buyer = sr.buyerCostMicro {
                        let savings = sr.savingsPercent.map { " (-\($0)%)" } ?? ""
                        let suffix = sr.listCostMicro.map { " vs \(Money.dollars(microUSD: $0)) list\(savings)" } ?? ""
                        KeyValueRow("Cost", value: "\(Money.dollars(microUSD: buyer))\(suffix)", labelWidth: 86).monospacedDigit()
                    }
                    if let ms = sr.routingDecisionMs {
                        KeyValueRow("Route decision", value: "\(ms.formatted()) ms", labelWidth: 86).monospacedDigit()
                    }
                    if let attempts = sr.attempts {
                        KeyValueRow("Upstream attempts", value: "\(attempts.formatted())", labelWidth: 86).monospacedDigit()
                    }
                    if let reqID = sr.requestID, !reqID.isEmpty { CopyableAddressRow("Request ID", value: reqID, labelWidth: 86) }
                    if let tx = sr.paymentTxHash, !tx.isEmpty { CopyableAddressRow("Base x402 tx", value: tx, labelWidth: 86) }
                    Text("Surplus runs listing gates, spot checks, and tokenizer/divergence checks on sellers, "
                        + "but Cloak cannot cryptographically verify remote weights or enclaves.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, minSpacer: nil) {
                        CopyActionButton("Copy mismatch report", copiedTitle: "Copied mismatch report") {
                            Clipboard.copy(sr.mismatchReportText())
                        }.controlSize(.small).fixedSize()
                    } trailing: {
                        Text("Omits prompt text, API keys, and wallet secrets.")
                            .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.top, 2)
                }
            }

            if let nearProof = receipt.nearProof {
                InspectorCard("Hardware (NEAR TEE)", symbol: "memorychip") {
                    CalmStatusLabel("Verified", .ready).fixedSize()
                    KeyValueRow("Enclave", value: nearProof.hardwareSummary, labelWidth: 86)
                    KeyValueRow("Checked", value: CloakDateFormat.timestamp(nearProof.passedAt), labelWidth: 86)
                    if let tls = nearProof.tlsSummary { KeyValueRow("Connection", value: tls, monospaced: true, labelWidth: 86) }
                    if let mk = nearProof.modelKey, !mk.isEmpty {
                        CopyableAddressRow("Model key", value: mk, labelWidth: 86)
                    }
                    if let gw = nearProof.gatewayTlsKeySha256, !gw.isEmpty {
                        CopyableAddressRow("Gateway TLS", value: gw, labelWidth: 86)
                    }
                    Text(
                        "Hardware attestation proves the enclave server and its Ed25519 key, "
                            + "not model weights or host non-retention."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
            }

            if let phala = receipt.phala {
                InspectorCard("Hardware", symbol: "memorychip") {
                    CalmStatusLabel("Verified", .ready).fixedSize()
                    KeyValueRow("Checked", value: CloakDateFormat.timestamp(phala.proof.passedAt), labelWidth: 86)
                    KeyValueRow("Code", value: phala.proof.commit, monospaced: true, labelWidth: 86)
                    KeyValueRow("Fingerprint", value: phala.proof.tlsKeyPrint, monospaced: true, labelWidth: 86)
                    Text("Phala's hardware check proves the gateway and its public code, not the model.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                InspectorCard("Receipt", symbol: "checkmark.seal") {
                    CopyableAddressRow("ID", value: phala.receipt.id, labelWidth: 86)
                    KeyValueRow("Served", value: CloakDateFormat.timestamp(phala.receipt.servedAt), labelWidth: 86)
                    ForEach(phala.receipt.upstream, id: \.sessionId) {
                        KeyValueRow("Host", value: "\($0.host) · \($0.teeSource)", labelWidth: 86)
                    }
                }
            }

            if let evidenceNote = receipt.providerEvidenceNote, !evidenceNote.isEmpty {
                let missing = evidenceNote.localizedCaseInsensitiveContains("none was returned")
                InspectorCard("Provider Proof", symbol: "doc.badge.ellipsis") {
                    CalmStatusLabel(missing ? "Not returned" : "Received · Not verified", .attention).fixedSize()
                    Text(verbatim: evidenceNote).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }

            if receipt.providerName != "Boundless" { OutgoingMessageBox(text: receipt.outgoingText) }
            if receipt.replacementCount > 0 {
                InspectorReplacementsCard(count: receipt.replacementCount, replacements: receipt.replacements,
                    disclaimer: nil, memoryNote: nil, isExpanded: $showAliasMap)
            }
            if receipt.wireMessages.count > 1 || receipt.includedContext.projectName != nil {
                InspectorContextCard(context: receipt.includedContext, wireMessages: receipt.wireMessages,
                                     showPrivateTerms: false, isExpanded: $showIncludedMessages)
            }
            InspectorCard("Spending", symbol: "creditcard") {
                KeyValueRow("Payment", value: receipt.spending.method, labelWidth: 86)
                if let usage = receipt.usage {
                    if usage.fundingLabel != receipt.spending.method {
                        KeyValueRow("Funding", value: usage.fundingLabel, labelWidth: 86)
                    }
                    if receipt.providerName != "Boundless" {
                        KeyValueRow("Accounting", value: usage.statusLabel, labelWidth: 86)
                        if let value = usage.computeValueMicroUSD {
                            KeyValueRow("Compute", value: ArcUSDC(microUnits: value).formattedUSD, labelWidth: 86)
                        }
                    }
                    if let diem = usage.diemCreditsMicroUSD {
                        KeyValueRow("DIEM credits", value: "\(SpendReceipt.formatDIEM(microUnits: diem)) DIEM", labelWidth: 86)
                            .monospacedDigit()
                    }
                    if let usd = usage.usdCreditsMicroUSD {
                        KeyValueRow("USD credits", value: ArcUSDC(microUnits: usd).formattedUSD, labelWidth: 86)
                            .monospacedDigit()
                    }
                    if let ethGwei = usage.ethSpentGwei {
                        KeyValueRow("ETH deducted", value: UnifiedBalanceSummary.formatETH(gwei: ethGwei), labelWidth: 86)
                            .monospacedDigit()
                    }
                    if usage.promptTokens != nil || usage.completionTokens != nil {
                        let parts = [usage.promptTokens.map { "\($0.formatted()) in" },
                                     usage.completionTokens.map { "\($0.formatted()) out" }].compactMap { $0 }
                        KeyValueRow("Tokens", value: parts.joined(separator: " · "), labelWidth: 86).monospacedDigit()
                    }
                    if let cacheText = usage.cacheSummaryText {
                        KeyValueRow("Prompt cache", value: cacheText, labelWidth: 86).monospacedDigit()
                    }
                    if let cw = usage.cacheWriteTokens, cw > 0 {
                        KeyValueRow("Cache write", value: "\(cw.formatted()) tok", labelWidth: 86).monospacedDigit()
                    }
                }
                KeyValueRow("Details", value: receipt.spending.detail, labelWidth: 86)
            }

            if let sig = receipt.nearSignature {
                InspectorCard("Signature", symbol: sig.isVerified ? "checkmark.seal.fill" : "exclamationmark.circle") {
                    switch (sig.isVerified, sig.kind) {
                    case (true, .providerTee?): CalmStatusLabel("Model signed", .ready).fixedSize()
                    case (true, .gateway?): CalmStatusLabel("Gateway signed", .ready).fixedSize()
                    default: CalmStatusLabel("Not verified", .off).fixedSize()
                    }
                    Text(sig.tooltipDetail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let algo = sig.signingAlgo, !algo.isEmpty { KeyValueRow("Algorithm", value: algo.uppercased(), labelWidth: 86) }
                    if let signer = sig.signingAddress, !signer.isEmpty { CopyableAddressRow("Signer key", value: signer, labelWidth: 86) }
                    if let reqHash = sig.requestHash, !reqHash.isEmpty {
                        CopyableAddressRow("Request hash", value: reqHash, labelWidth: 86)
                    }
                    if let respHash = sig.responseHash, !respHash.isEmpty {
                        CopyableAddressRow("Reply hash", value: respHash, labelWidth: 86)
                    }
                    if let chatId = sig.chatId, !chatId.isEmpty { CopyableAddressRow("Completion", value: chatId, labelWidth: 86) }
                }
            }
        }
    }

    private func exportSingleReceipt() {
        guard !isExporting else { return }
        isExporting = true
        Task {
            defer { isExporting = false }
            guard let url = await CloakFilePanel.pickAsync(CloakFilePanel.save(
                title: "Export Receipt",
                name: "cloak-receipt-\(receipt.turnID.uuidString.prefix(8).lowercased()).json",
                types: [.json]
            )) else { return }
            let tee = receipt.nearProof.map {
                CloudReceiptBundle.AttestationSummary(
                    modelID: receipt.modelName, checkedAt: $0.passedAt, tlsProtocol: $0.tlsProtocol,
                    tlsKeyExchange: $0.tlsKeyExchange, isHybridPostQuantumTLS: $0.isHybridPostQuantumTLS
                )
            }
            let bundle = CloudReceiptBundleExporter.makeBundle(
                receipts: [receipt],
                build: CloudReceiptBundle.BuildPosture(
                    release: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "dev",
                    securityProfile: AppSettings.standard.securityProfile.title),
                teeAttestation: tee)
            do {
                try CloudReceiptBundleExporter.saveOwnerOnly(bundle, to: url)
                exportFailed = false; exportedStatus = "Saved. Fingerprint \(bundle.bundleSHA256.prefix(10))…"
            } catch { exportFailed = true; exportedStatus = "Export failed: \(error.localizedDescription)" }
        }
    }
}

/// Explicit "Try a cloud model…" continuation sheet opened from a local answer.
struct CloudContinuationSheet: View {
    enum Destination: String, CaseIterable, Identifiable { case near, venice, surplus, boundless, zkapi; var id: Self { self } }

    let chat: Chat
    let pending: Chat.PendingCloudContinuation
    let showNearSettings: () -> Void
    let onCancel: () -> Void

    @State private var destination: Destination
    @State private var questionText: String
    @State private var includeLocalAnswer = false

    init(chat: Chat, pending: Chat.PendingCloudContinuation, showNearSettings: @escaping () -> Void, onCancel: @escaping () -> Void) {
        self.chat = chat; self.pending = pending; self.showNearSettings = showNearSettings; self.onCancel = onCancel
        let profile = chat.settings.securityProfile
        let initial: Destination = if profile.allowsTokenInference && chat.basePayments?.rail == .base { .boundless }
        else if profile.allowsNear { .near }
        else if profile.allowsTokenInference {
            switch chat.settings.payProvider { case .venice: .venice; case .surplus: .surplus; default: .boundless }
        } else { .zkapi }
        _destination = State(initialValue: initial)
        _questionText = State(initialValue: pending.sourceTurn.original)
    }

    private var allowedDestinations: [Destination] {
        let p = chat.settings.securityProfile
        return (p.allowsNear ? [.near] : []) + (p.allowsTokenInference ? [.venice, .surplus, .boundless] : []) + (p.allowsZkAPI ? [.zkapi] : [])
    }

    @State private var picked: String?

    private var baseSelected: Bool { destination == .boundless && chat.basePayments?.rail == .base }

    private var baseModel: BoundlessMode.Model? {
        guard baseSelected, let payments = chat.basePayments else { return nil }
        let catalog = payments.draftModels
        if let picked { return catalog.first { $0.id == picked } }
        return catalog.first { $0.id == payments.model } ?? catalog.first { $0.pricing != nil } ?? catalog.first
    }

    @ViewBuilder private var boundlessDetails: some View {
        if baseSelected, let payments = chat.basePayments, !payments.draftModels.isEmpty {
            BoundlessModelMenu(model: baseModel?.id ?? "", catalog: payments.draftModels) { picked = $0 }
            if let model = baseModel, let source = chat.conversations.first(where: { $0.id == pending.sourceConversationID }) {
                let text = CloudRequestInspector.buildLinkedContinuation(
                    question: questionText, localAnswerExcerpt: includeLocalAnswer ? pending.sourceTurn.answer : nil,
                    sourceConversation: source, sourceTurn: pending.sourceTurn).draft
                if let cost = model.draftEstimate(for: text), !text.isEmpty {
                    let low = ArcUSDC(microUnits: cost.low).formattedUSD
                    let high = ArcUSDC(microUnits: cost.high).formattedUSD
                    Text("Estimated cost  \(low == high ? low : "\(low) – \(high)")").fontWeight(.medium).monospacedDigit()
                    Text("For a 250–1,000 token reply. The final price can vary.").foregroundStyle(.secondary)
                } else if !text.isEmpty {
                    Text("No price estimate available. Check the quote before paying.").foregroundStyle(.secondary)
                }
                Text("Getting a quote sends the reviewed text to Boundless. You approve payment separately.")
                    .foregroundStyle(.secondary)
            } else {
                Text("That model is unavailable. Choose another model.").foregroundStyle(.secondary)
            }
        } else {
            Text(baseSelected ? "Refresh models in Cloud for a price estimate." : "For per-request quotes, choose Base in Cloud.")
                .foregroundStyle(.secondary)
            Button("Open Boundless in Cloud") {
                onCancel()
                AppDelegate.current?.showPrivateCloudSettings(.boundless, returnTo: .init(sphere: .chat, label: "Chat"))
            }.controlSize(.small)
        }
    }

    private func info(for dest: Destination) -> (title: String, detail: String) {
        switch dest {
        case .near: ("\(Chat.Kind.near.name) · \(chat.nearMode.selectedModel.name)", "Verified secure hardware · end-to-end encrypted · NEAR API key")
        case .venice: ("Venice · \(chat.veniceMode.effectiveChoice?.name ?? "Private Model")", "Zero-retention · \(chat.settings.venicePays == .key ? "Venice account (DIEM / credits)" : "Base USDC wallet")")
        case .surplus: ("Surplus · \(chat.surplusMode.effectiveChoice?.name ?? "Claude Sonnet 4.5")", "Order-book · \(chat.settings.surplusPays == .key ? "Surplus API key" : "Base USDC x402 wallet")")
        case .boundless:
            if let payments = chat.basePayments, payments.rail != .tempo {
                ("Boundless · \(payments.rail.label)", "\(payments.rail.token) per request · x402")
            } else { ("Boundless · Tempo", "\(Chat.shortModelName(chat.wallet.model)) · USDC.e") }
        case .zkapi: ("\(Chat.Kind.v.name) · \(chat.activeModelName(for: .v, conversation: nil))", "Unlinkable payments · Tor · rewritten on this Mac · ETH deposit")
        }
    }

    var body: some View {
        let destinations = allowedDestinations
        ActionSheetChrome(title: "Ask a stronger model", subtitle: "Review your message, then compare the answers in a linked chat.",
                          symbol: "arrow.triangle.branch", width: 540, height: 550, onDismissRequest: onCancel) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    InspectorCard("Destination", symbol: "cloud") {
                        if destinations.isEmpty {
                            InlineNoticeBanner("Cloud modes are disabled by your current security profile. Change Security Profile in Settings to send to a cloud model.", tone: .off, symbol: "lock.shield")
                        } else {
                            Picker("Provider", selection: $destination) {
                                ForEach(destinations) { dest in Text(info(for: dest).title).tag(dest) }
                            }
                            Text(info(for: destination).detail).font(.caption).foregroundStyle(.secondary)
                            if destination == .boundless {
                                boundlessDetails.font(.callout).fixedSize(horizontal: false, vertical: true)
                            }
                            if destinations.contains(.near) && destination == .near && chat.nearMode.hasKey == false {
                                AdaptiveSplitRow(alignment: .top, spacing: 8, verticalSpacing: 6, minSpacer: 4) {
                                    HStack(alignment: .top, spacing: 6) {
                                        Image(systemName: "key.fill").foregroundStyle(.orange).padding(.top, 1).accessibilityHidden(true)
                                        Text("Add your NEAR API key in Settings before sending.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                    }
                                } trailing: {
                                    Button("Add NEAR Key…") { onCancel(); showNearSettings() }.controlSize(.small).fixedSize()
                                }
                                .padding(.top, 4)
                            }
                        }
                    }

                    InspectorCard("Message", symbol: "text.alignleft") {
                        TextEditor(text: $questionText).font(.callout).frame(minHeight: 88, maxHeight: 140).padding(6)
                            .cloakTextWell()
                        if let answer = pending.sourceTurn.answer, !answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            Toggle("Include the local answer", isOn: $includeLocalAnswer).font(.caption)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Label("Your original local chat stays on this Mac.", systemImage: "lock.laptopcomputer").fixedSize(horizontal: false, vertical: true)
                            Label("Not copied: USER.md, MEMORY.md, approved folders\(pending.hadEarlierTurns ? ", earlier local turns" : "")\(pending.hadAttachments ? ", local attachments" : "").", systemImage: "checkmark.shield").fixedSize(horizontal: false, vertical: true)
                        }.font(.caption).foregroundStyle(.secondary).padding(.top, 2)
                    }
                }.padding(18)
            }
        } footer: {
            Button("Cancel", role: .cancel, action: onCancel).keyboardShortcut(.cancelAction).fixedSize()
            Spacer(minLength: 0)
            Button(chat.attachingLocalFiles ? "Finishing attachment…" : "Review…") {
                let (mode, provider): (Chat.Kind, PayProvider?) = switch destination {
                case .near: (.near, nil)
                case .venice: (.token, .venice)
                case .surplus: (.token, .surplus)
                case .boundless: (.token, .boundless)
                case .zkapi: (.v, nil)
                }
                chat.confirmCloudContinuation(pending, targetMode: mode, payProvider: provider,
                                              question: questionText, includeLocalAnswer: includeLocalAnswer, baseModel: baseModel?.id)
            }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).fixedSize()
                .disabled(chat.attachingLocalFiles || !destinations.contains(destination) || (baseSelected && baseModel == nil)
                          || questionText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
    }
}

// MARK: - Shared Inspector Building Blocks

private func exceedsMessageClamp(_ text: String, charLimit: Int = 600, lineLimit: Int = 8) -> Bool {
    if text.count > charLimit { return true }
    var lines = 1
    for ch in text where ch == "\n" { lines += 1; if lines > lineLimit { return true } }
    return false
}

private struct InspectorCard<Content: View>: View {
    let title, symbol: String; @ViewBuilder let content: Content
    init(_ title: String, symbol: String, @ViewBuilder content: () -> Content) { self.title = title; self.symbol = symbol; self.content = content() }
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: symbol).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            content
        }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
    }
}

private struct OutgoingMessageBox: View {
    let text: String
    var compact = false
    @State private var expanded = false

    var body: some View {
        let isEmpty = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let isLong = !isEmpty && exceedsMessageClamp(text)
        let box = VStack(alignment: .leading, spacing: compact ? 4 : 6) {
            if isEmpty {
                Text("(Empty message)").font(compact ? .caption : .callout).italic().foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
            } else {
                Text(text).font(compact ? .caption : .callout).lineLimit(isLong && !expanded ? 8 : nil)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
            }
            if isLong {
                Button(expanded ? "Show less" : "Show full message") { expanded.toggle() }
                    .buttonStyle(.link).font(compact ? .caption2 : .caption).fixedSize()
            }
        }
        .padding(compact ? 8 : 10)
        if compact {
            box.background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
        } else {
            box.cloakTextWell()
        }
    }
}

private struct InspectorReplacementsCard: View {
    let count: Int
    let replacements: [CloudRequestReplacement]
    let disclaimer: String?
    let memoryNote: String?
    @Binding var isExpanded: Bool

    var body: some View {
        InspectorCard("Replacements", symbol: "shield.lefthalf.filled") {
            HStack(spacing: 6) {
                Image(systemName: count > 0 ? "checkmark.shield.fill" : "shield").foregroundStyle(count > 0 ? .green : .secondary).accessibilityHidden(true)
                Text(CloudRequestInspector.replacementSummary(count: count)).font(.callout.weight(.medium)).monospacedDigit().fixedSize(horizontal: false, vertical: true)
            }
            if let disclaimer { Text(disclaimer).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            if !replacements.isEmpty {
                DisclosureGroup("Masked details", isExpanded: $isExpanded) {
                    LazyVStack(alignment: .leading, spacing: 6) {
                        ForEach(replacements) { item in
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Text(item.alias).font(.system(.caption, design: .monospaced).weight(.semibold)).lineLimit(1).fixedSize()
                                    .padding(.horizontal, 6).padding(.vertical, 2)
                                    .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 5))
                                Text("→").font(.caption).foregroundStyle(.secondary).flipsForRightToLeftLayoutDirection(true).fixedSize().accessibilityHidden(true)
                                Text(item.original).font(.caption).fixedSize(horizontal: false, vertical: true)
                                Spacer(minLength: 0)
                            }
                        }
                        if let memoryNote { Text(memoryNote).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).padding(.top, 2) }
                    }.padding(.top, 6)
                }.font(.caption.weight(.medium))
            }
        }
    }
}

private struct InspectorContextCard: View {
    let context: CloudIncludedContext
    let wireMessages: [CloudWireMessage]
    let showPrivateTerms: Bool
    @Binding var isExpanded: Bool

    var body: some View {
        InspectorCard("Included context", symbol: "text.alignleft") {
            Text(context.summary).font(.callout).monospacedDigit().fixedSize(horizontal: false, vertical: true)
            if let project = context.projectName { KeyValueRow("Project", value: project, labelWidth: 86) }
            if showPrivateTerms && context.privateTermsCount > 0 {
                KeyValueRow("Private words", value: "\(context.privateTermsCount.formatted()) active", labelWidth: 86).monospacedDigit()
            }
            Label(context.localContextExcludedNote, systemImage: "lock.laptopcomputer").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).padding(.top, 2)
            let prior = Array(wireMessages.dropLast())
            if !prior.isEmpty {
                DisclosureGroup("\(prior.count.formatted()) earlier \(prior.count == 1 ? "message" : "messages")", isExpanded: $isExpanded) {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(prior) { msg in
                            VStack(alignment: .leading, spacing: 3) {
                                Text(msg.role == "user" ? "Earlier message" : "Earlier reply")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                OutgoingMessageBox(text: msg.content, compact: true)
                            }
                        }
                    }.padding(.top, 6)
                }.font(.caption.weight(.medium))
            }
        }
    }
}

/// Pillar 2 live local-first abstract remote consultation sheet for Paranoid Mode.
struct ParanoidAbstractConsultationSheet: View {
    let consultation: Chat.PendingParanoidConsultation
    let onEditDraft: (String) -> Void
    let onRemoveFact: (String) -> Void
    let onSend: () -> Void
    let onCancel: () -> Void

    @State private var draftEditorText: String = ""

    var body: some View {
        let preview = consultation.preview
        let review = preview.review
        ActionSheetChrome(
            title: "Abstract Remote Consultation",
            subtitle: "Keep your files local and send only one scrubbed question over Tor",
            symbol: "lock.shield.fill",
            width: 620,
            height: 600,
            onDismissRequest: onCancel
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    InspectorCard("Token reduction vs full local context", symbol: "chart.bar.doc.horizontal") {
                        HStack(alignment: .firstTextBaseline, spacing: 12) {
                            Text("~\(preview.outboundTokens.formatted()) outbound \(preview.outboundTokens == 1 ? "token" : "tokens")")
                                .font(.headline).monospacedDigit()
                            Text("vs ~\(preview.fullContextTokens.formatted()) local context tokens")
                                .font(.callout).foregroundStyle(.secondary).monospacedDigit()
                            Spacer(minLength: 4)
                            StatusPill("\(preview.tokenReductionPct)% smaller", preview.tokenReductionPct >= 50 ? .ready : .working)
                        }
                        Text("Digest: \(preview.questionSha256)")
                            .font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary).textSelection(.enabled)
                    }

                    HStack(alignment: .top, spacing: 12) {
                        InspectorCard("What stays on this Mac", symbol: "lock.laptopcomputer") {
                            ForEach(preview.whatStaysLocal, id: \.self) { item in
                                Label(item, systemImage: "checkmark.shield.fill")
                                    .font(.caption).foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .topLeading)

                        InspectorCard("Exact scrubbed prompt leaving over Tor", symbol: "arrow.up.forward.circle") {
                            OutgoingMessageBox(text: review.questionSent)
                            Text("Edit below if you want to strip more context before sending over zkAPI + Tor + Cover Traffic.")
                                .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            TextEditor(text: $draftEditorText)
                                .font(.system(.callout, design: .monospaced))
                                .frame(minHeight: 72, maxHeight: 110)
                                .padding(4)
                                .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                                .onChange(of: draftEditorText) { _, next in
                                    if next != consultation.draftText { onEditDraft(next) }
                                }
                        }
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                    }

                    InspectorCard("Remaining identifying risk", symbol: "eye.trianglebadge.exclamationmark") {
                        if review.stillReveals.isEmpty {
                            Label("No additional quasi-identifiers detected in this abstract question.", systemImage: "checkmark.shield")
                                .font(.caption).foregroundStyle(.green)
                        } else {
                            ForEach(review.stillReveals) { fact in
                                HStack(alignment: .top, spacing: 8) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text("\(fact.isCombination ? "Combination risk" : fact.category): \(fact.excerpt)")
                                            .font(.caption.weight(.semibold)).foregroundStyle(.orange)
                                        Text(fact.reason).font(.caption2).foregroundStyle(.secondary)
                                    }
                                    Spacer(minLength: 4)
                                    if !fact.isCombination {
                                        Button("Remove") { onRemoveFact(fact.id) }.controlSize(.mini)
                                    }
                                }
                            }
                        }
                        if let blocked = review.blockedReason {
                            InlineNoticeBanner(blocked, title: "Send paused", tone: .attention, symbol: "pause.circle")
                        }
                        Text(review.quote.privacyBoundaryNote)
                            .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(18)
            }
        } footer: {
            HStack(spacing: 10) {
                Button("Cancel", role: .cancel, action: onCancel).keyboardShortcut(.cancelAction)
                Spacer(minLength: 4)
                Button("Continue to zkAPI Review…", action: onSend)
                    .buttonStyle(.cloakProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(review.blockedReason != nil || review.questionSent.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .onAppear { draftEditorText = consultation.draftText }
        .onChange(of: consultation.draftText) { _, next in
            if draftEditorText != next { draftEditorText = next }
        }
    }
}
