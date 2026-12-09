import AppKit
import CloakChat
import SwiftUI
import UniformTypeIdentifiers

/// Pre-send cloud request review sheet ("Review request").
struct CloudRequestReviewSheet: View {
    let prepared: PreparedCloudRequest
    let staleNotice: String?
    var requiresLocalRewrite = false
    let onRefresh: () -> Void
    let onSend: () -> Void
    let onCancel: () -> Void

    @State private var showAliasMap = false
    @State private var showIncludedMessages = false
    @State private var refreshedAt: Date?

    var body: some View {
        ActionSheetChrome(title: "Review request", subtitle: "Exact request Cloak will send to \(prepared.destination)", symbol: "eye.circle.fill", width: 560, height: 580) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text(CloudRequestInspector.explanation).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let staleNotice { InlineNoticeBanner(staleNotice, title: "Request updated", tone: .attention, symbol: "arrow.triangle.2.circlepath") }
                    if requiresLocalRewrite && !prepared.rewrittenLocally { InlineNoticeBanner("Prompt rewriting is required under Anon only. Cloak will rewrite this prompt on this Mac before sending.", title: "Rewrite required", tone: .attention, symbol: "pencil.line") }
                    if let degraded = prepared.degradedNotice { InlineNoticeBanner(degraded, title: "Reduced protection", tone: .attention, symbol: "exclamationmark.shield.fill") }

                    InspectorCard("Destination", symbol: "network") {
                        KeyValueRow("Route", value: prepared.destination, labelWidth: 86)
                        KeyValueRow("Transport", value: prepared.transport, labelWidth: 86)
                        KeyValueRow("Rewriting", value: prepared.rewrittenLocally ? "Rewritten locally before send" : "Original wording", labelWidth: 86)
                        KeyValueRow("Reply handling", value: prepared.restoresInReply ? "Recognized placeholders restored on this Mac" : "No placeholder restoration active", labelWidth: 86)
                    }

                    InspectorCard("Outgoing message", symbol: "arrow.up.doc") {
                        OutgoingMessageBox(text: prepared.outgoingText)
                        Text("This is the exact message text Cloak prepares for \(prepared.providerName).").font(.caption).foregroundStyle(.secondary)
                    }

                    InspectorReplacementsCard(
                        count: prepared.replacementCount,
                        replacements: prepared.replacements,
                        disclaimer: "A completed scan reports what Cloak replaced. It is not proof that every identifying detail was removed.",
                        memoryNote: "Kept in memory on this Mac — never sent to \(prepared.providerName).",
                        isExpanded: $showAliasMap
                    )

                    InspectorContextCard(
                        context: prepared.includedContext,
                        wireMessages: prepared.wireMessages,
                        showPrivateTerms: true,
                        isExpanded: $showIncludedMessages
                    )

                    InspectorCard("Spending", symbol: "creditcard") {
                        KeyValueRow("Payment", value: prepared.spending.method, labelWidth: 86)
                        if let est = prepared.costEstimate {
                            KeyValueRow("Prompt size", value: "~\(est.estimatedInputTokens.formatted(.number)) tokens", labelWidth: 86)
                            if let rate = est.formattedRate { KeyValueRow("Model rate", value: rate, labelWidth: 86) }
                            if let range = est.formattedEstimatedRange { KeyValueRow("Est. cost", value: range, labelWidth: 86) }
                            if let hold = est.formattedProtocolMaxHold { KeyValueRow("Max hold", value: hold, labelWidth: 86) }
                            if let avail = est.availableCapacityNote {
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text("Available").font(.caption).foregroundStyle(.secondary).frame(width: 86, alignment: .leading)
                                    HStack(spacing: 5) {
                                        if est.isCapacityWarning { Image(systemName: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).accessibilityHidden(true) }
                                        Text(avail).font(.callout).foregroundStyle(est.isCapacityWarning ? .orange : .primary).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                                    }
                                    Spacer(minLength: 0)
                                }
                            }
                        }
                        KeyValueRow("Details", value: prepared.spending.detail, labelWidth: 86)
                        if prepared.costEstimate?.formattedEstimatedRange != nil {
                            Text("Estimate before send — actual charge depends on reply length and provider billing.").font(.caption2).foregroundStyle(.secondary).padding(.top, 2)
                        }
                    }
                }.padding(18)
            }
        } footer: {
            Button("Cancel", role: .cancel, action: onCancel).keyboardShortcut(.cancelAction)
            Button("Refresh") { onRefresh(); refreshedAt = .now }
                .tip("Re-run secret check, PII masking, and cost estimate against your current draft.")
            if let refreshedAt {
                Text("Checked \(refreshedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            Button(requiresLocalRewrite && !prepared.rewrittenLocally ? "Rewrite locally…" : "Send to \(prepared.providerName)", action: onSend).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
        }.textSelection(.enabled)
    }
}

/// Post-send immutable receipt inspector ("Receipt").
struct SentCloudReceiptSheet: View {
    let receipt: SentCloudReceipt
    let onClose: () -> Void

    @State private var showAliasMap = false
    @State private var showIncludedMessages = false
    @State private var refreshedAt: Date?
    @State private var exportedStatus: String?
    @State private var copiedMismatchReport = false

    var body: some View {
        ActionSheetChrome(title: "Receipt", subtitle: "Recorded outgoing request to \(receipt.destination)", symbol: "doc.text.magnifyingglass", width: 560, height: 560) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text(CloudRequestInspector.explanation).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let degraded = receipt.degradedNotice { InlineNoticeBanner(degraded, title: "Reduced protection", tone: .attention, symbol: "exclamationmark.shield.fill") }

                    InspectorCard("Destination", symbol: "network") {
                        KeyValueRow("Route", value: receipt.destination, labelWidth: 86)
                        KeyValueRow("Transport", value: receipt.transport, labelWidth: 86)
                        KeyValueRow("Sent", value: receipt.sentAt.formatted(date: .abbreviated, time: .shortened), labelWidth: 86)
                        KeyValueRow("Rewriting", value: receipt.rewrittenLocally ? "Rewritten locally before send" : "Original wording", labelWidth: 86)
                        if receipt.restoredPlaceholderCount > 0 {
                            KeyValueRow("Reply handling", value: "\(receipt.restoredPlaceholderCount) \(receipt.restoredPlaceholderCount == 1 ? "name" : "names") restored on this Mac", labelWidth: 86)
                        }
                    }

                    if let sr = receipt.surplusReceipt {
                        InspectorCard("Surplus Route & Integrity", symbol: "chart.line.downtrend.xyaxis") {
                            if let family = sr.providerFamily { KeyValueRow("Provider family", value: family, labelWidth: 86) }
                            if let servedBy = sr.servedBy { KeyValueRow("Served by", value: servedBy, labelWidth: 86) }
                            if let level = sr.privacyLevel { KeyValueRow("Privacy level", value: level, labelWidth: 86) }
                            if let buyer = sr.buyerCostMicro {
                                let suffix = sr.listCostMicro.map { " vs \(Money.dollars(microUSD: $0)) list\(sr.savingsPercent.map { " (-\($0)%)" } ?? "")" } ?? ""
                                KeyValueRow("Cost", value: "\(Money.dollars(microUSD: buyer))\(suffix)", labelWidth: 86)
                            }
                            if let ms = sr.routingDecisionMs { KeyValueRow("Route decision", value: "\(ms) ms", labelWidth: 86) }
                            if let attempts = sr.attempts { KeyValueRow("Upstream attempts", value: "\(attempts)", labelWidth: 86) }
                            if let reqID = sr.requestID { KeyValueRow("Request ID", value: reqID, labelWidth: 86) }
                            if let tx = sr.paymentTxHash { KeyValueRow("Base x402 tx", value: tx, labelWidth: 86) }
                            Text("Surplus runs listing gates, spot checks, and tokenizer/divergence checks on sellers, but Cloak cannot cryptographically verify remote weights or enclaves.")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            HStack(spacing: 8) {
                                Button(copiedMismatchReport ? "Copied mismatch report" : "Copy mismatch report") {
                                    Clipboard.copy(sr.mismatchReportText())
                                    copiedMismatchReport = true
                                    Task { try? await Task.sleep(for: .seconds(1.5)); copiedMismatchReport = false }
                                }.controlSize(.small)
                                Text("Omits prompt text, API keys, and wallet secrets.").font(.caption2).foregroundStyle(.secondary)
                            }.padding(.top, 2)
                        }
                    }

                    InspectorCard("Outgoing message", symbol: "arrow.up.doc") { OutgoingMessageBox(text: receipt.outgoingText) }
                    InspectorReplacementsCard(count: receipt.replacementCount, replacements: receipt.replacements, disclaimer: nil, memoryNote: nil, isExpanded: $showAliasMap)
                    InspectorContextCard(context: receipt.includedContext, wireMessages: receipt.wireMessages, showPrivateTerms: false, isExpanded: $showIncludedMessages)

                    InspectorCard("Spending", symbol: "creditcard") {
                        KeyValueRow("Payment", value: receipt.spending.method, labelWidth: 86)
                        if let usage = receipt.usage {
                            KeyValueRow("Funding", value: usage.fundingLabel, labelWidth: 86)
                            KeyValueRow("Accounting", value: usage.statusLabel, labelWidth: 86)
                            KeyValueRow("Compute value", value: usage.computeValueMicroUSD.map { ArcUSDC(microUnits: $0).formattedUSD } ?? "Unknown", labelWidth: 86)
                            if let diem = usage.diemCreditsMicroUSD { KeyValueRow("DIEM credits", value: "\(SpendReceipt.formatDIEM(microUnits: diem)) DIEM", labelWidth: 86) }
                            if let usd = usage.usdCreditsMicroUSD { KeyValueRow("USD credits", value: ArcUSDC(microUnits: usd).formattedUSD, labelWidth: 86) }
                            if let ethGwei = usage.ethSpentGwei { KeyValueRow("ETH deducted", value: UnifiedBalanceSummary.formatETH(gwei: ethGwei), labelWidth: 86) }
                            if usage.promptTokens != nil || usage.completionTokens != nil {
                                let parts = [usage.promptTokens.map { "\($0.formatted()) in" }, usage.completionTokens.map { "\($0.formatted()) out" }].compactMap { $0 }
                                KeyValueRow("Tokens", value: parts.joined(separator: " · "), labelWidth: 86)
                            }
                            if let cacheText = usage.cacheSummaryText { KeyValueRow("Prompt cache", value: cacheText, labelWidth: 86) }
                            if let cw = usage.cacheWriteTokens, cw > 0 { KeyValueRow("Cache write", value: "\(cw.formatted()) tok", labelWidth: 86) }
                        }
                        KeyValueRow("Details", value: receipt.spending.detail, labelWidth: 86)
                    }

                    if let sig = receipt.nearSignature {
                        InspectorCard("Signature", symbol: sig.isVerified ? "checkmark.seal.fill" : "exclamationmark.circle") {
                            switch (sig.isVerified, sig.kind) {
                            case (true, .providerTee?): StatusPill("Model signed", .ready)
                            case (true, .gateway?): StatusPill("Gateway signed", .ready)
                            default: StatusPill("Not verified", .off)
                            }
                            Text(sig.tooltipDetail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            if let algo = sig.signingAlgo { KeyValueRow("Algorithm", value: algo.uppercased(), labelWidth: 86) }
                            if let signer = sig.signingAddress { KeyValueRow("Signer key", value: signer, labelWidth: 86) }
                            if let reqHash = sig.requestHash { KeyValueRow("Request hash", value: reqHash, labelWidth: 86) }
                            if let respHash = sig.responseHash { KeyValueRow("Reply hash", value: respHash, labelWidth: 86) }
                            if let chatId = sig.chatId { KeyValueRow("Completion", value: chatId, labelWidth: 86) }
                        }
                    }
                }.padding(18)
            }
        } footer: {
            Button(action: exportSingleReceipt) { Label("Export Receipt…", systemImage: "square.and.arrow.up") }
            if let exportedStatus { Text(exportedStatus).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
            Spacer(minLength: 0)
            Button("Done", action: onClose).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
        }.textSelection(.enabled)
    }

    private func exportSingleReceipt() {
        Task {
            let panel = NSSavePanel()
            panel.title = "Export Receipt"; panel.allowedContentTypes = [.json]
            panel.nameFieldStringValue = "cloak-receipt-\(receipt.turnID.uuidString.prefix(8).lowercased()).json"
            guard await panel.presentAsync() == .OK, let url = panel.url else { return }
            let bundle = CloudReceiptBundleExporter.makeBundle(
                receipts: [receipt],
                build: CloudReceiptBundle.BuildPosture(
                    release: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "dev",
                    securityProfile: AppSettings.standard.securityProfile.title))
            do {
                try CloudReceiptBundleExporter.saveOwnerOnly(bundle, to: url)
                exportedStatus = "Saved. Fingerprint \(bundle.bundleSHA256.prefix(10))…"
            } catch { exportedStatus = "Export failed: \(error.localizedDescription)" }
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
        let initial: Destination = if profile.allowsNear { .near }
        else if profile.allowsTokenInference {
            switch chat.settings.payProvider { case .venice: .venice; case .surplus: .surplus; case .boundless: .boundless }
        } else { .zkapi }
        _destination = State(initialValue: initial)
        _questionText = State(initialValue: pending.sourceTurn.original)
    }

    private var allowedDestinations: [Destination] {
        let p = chat.settings.securityProfile
        return (p.allowsNear ? [.near] : []) + (p.allowsTokenInference ? [.venice, .surplus, .boundless] : []) + (p.allowsZkAPI ? [.zkapi] : [])
    }

    private func info(for dest: Destination) -> (title: String, detail: String) {
        switch dest {
        case .near: ("\(Chat.Kind.near.name) · \(chat.nearMode.selectedModel.name)", "Verified secure hardware · end-to-end encrypted · NEAR API key")
        case .venice: ("Venice · \(chat.veniceMode.effectiveChoice?.name ?? "Private Model")", "Zero-retention · \(chat.settings.venicePays == .key ? "Venice account (DIEM / credits)" : "Base USDC wallet")")
        case .surplus: ("Surplus · \(chat.surplusMode.effectiveChoice?.name ?? "Claude Sonnet 4.5")", "Order-book · \(chat.settings.surplusPays == .key ? "Surplus API key" : "Base USDC x402 wallet")")
        case .boundless: ("Boundless · \(Chat.shortModelName(chat.wallet.model))", "Rewritten on this Mac · Tempo USDC.e wallet")
        case .zkapi: ("\(Chat.Kind.v.name) · \(chat.activeModelName(for: .v, conversation: nil))", "Unlinkable payments · Tor · rewritten on this Mac · ETH deposit")
        }
    }

    var body: some View {
        ActionSheetChrome(title: "Cloud model", subtitle: "Opens a linked cloud chat and reviews the exact request before anything leaves this Mac.", symbol: "arrow.triangle.branch", width: 540, height: 520) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    InspectorCard("Destination", symbol: "cloud") {
                        ForEach(allowedDestinations) { dest in
                            let item = info(for: dest), selected = destination == dest
                            Button { destination = dest } label: {
                                HStack(alignment: .top, spacing: 8) {
                                    Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                                        .foregroundStyle(selected ? Color.accentColor : .secondary).padding(.top, 1).accessibilityHidden(true)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(item.title).font(.callout.weight(selected ? .semibold : .medium)).foregroundStyle(.primary)
                                        Text(item.detail).font(.caption).foregroundStyle(.secondary)
                                    }
                                    Spacer(minLength: 0)
                                }.padding(8).background(selected ? Color.accentColor.opacity(0.10) : Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            }.buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.985, hoverOpacity: 0.07, suppressHover: selected)).accessibilityAddTraits(selected ? .isSelected : [])
                        }
                        if destination == .near && chat.nearMode.hasKey == false {
                            HStack(spacing: 8) {
                                Image(systemName: "key.fill").foregroundStyle(.orange).accessibilityHidden(true)
                                Text("Add your NEAR API key in Settings before sending.").font(.caption).foregroundStyle(.secondary)
                                Spacer(minLength: 0)
                                Button("Add NEAR Key…") { onCancel(); showNearSettings() }.controlSize(.small)
                            }.padding(.top, 4)
                        }
                    }

                    InspectorCard("Message", symbol: "text.alignleft") {
                        TextEditor(text: $questionText).font(.callout).frame(minHeight: 88, maxHeight: 140).padding(6)
                            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                        if let answer = pending.sourceTurn.answer, !answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            Toggle("Include answer excerpt", isOn: $includeLocalAnswer).font(.caption)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Label("Your original local chat stays on this Mac.", systemImage: "lock.laptopcomputer")
                            Label("Not copied: USER.md, MEMORY.md, approved folders\(pending.hadEarlierTurns ? ", earlier local turns" : "")\(pending.hadAttachments ? ", local attachments" : "").", systemImage: "checkmark.shield")
                        }.font(.caption).foregroundStyle(.secondary).padding(.top, 2)
                    }
                }.padding(18)
            }
        } footer: {
            Button("Cancel", role: .cancel, action: onCancel).keyboardShortcut(.cancelAction)
            Spacer(minLength: 0)
            Button("Review…") {
                let (mode, provider): (Chat.Kind, PayProvider?) = switch destination {
                case .near: (.near, nil)
                case .venice: (.token, .venice)
                case .surplus: (.token, .surplus)
                case .boundless: (.token, .boundless)
                case .zkapi: (.v, nil)
                }
                chat.confirmCloudContinuation(pending, targetMode: mode, payProvider: provider, question: questionText, includeLocalAnswer: includeLocalAnswer)
            }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
                .disabled(questionText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
    }
}

// MARK: - Shared Inspector Building Blocks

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
    var body: some View {
        Text(text).font(.callout).frame(maxWidth: .infinity, alignment: .leading).padding(10)
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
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
                Text(CloudRequestInspector.replacementSummary(count: count)).font(.callout.weight(.medium))
            }
            if let disclaimer { Text(disclaimer).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            if !replacements.isEmpty {
                DisclosureGroup("Masked details", isExpanded: $isExpanded) {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(replacements) { item in
                            HStack(spacing: 8) {
                                Text(item.alias).font(.system(.caption, design: .monospaced).weight(.semibold))
                                    .padding(.horizontal, 6).padding(.vertical, 2)
                                    .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 5))
                                Text("→").font(.caption).foregroundStyle(.secondary)
                                Text(item.original).font(.caption)
                                Spacer(minLength: 0)
                            }
                        }
                        if let memoryNote { Text(memoryNote).font(.caption2).foregroundStyle(.secondary).padding(.top, 2) }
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
            Text(context.summary).font(.callout)
            if let project = context.projectName { KeyValueRow("Project", value: project, labelWidth: 86) }
            if showPrivateTerms && context.privateTermsCount > 0 {
                KeyValueRow("Private words", value: "\(context.privateTermsCount) active", labelWidth: 86)
            }
            Label(context.localContextExcludedNote, systemImage: "lock.laptopcomputer").font(.caption).foregroundStyle(.secondary).padding(.top, 2)
            let prior = Array(wireMessages.dropLast())
            if !prior.isEmpty {
                DisclosureGroup("\(prior.count) earlier \(prior.count == 1 ? "message" : "messages")", isExpanded: $isExpanded) {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(prior) { msg in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(msg.role == "user" ? "Earlier message" : "Earlier reply").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                                Text(msg.content).font(.caption).frame(maxWidth: .infinity, alignment: .leading).padding(8)
                                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                            }
                        }
                    }.padding(.top, 6)
                }.font(.caption.weight(.medium))
            }
        }
    }
}
