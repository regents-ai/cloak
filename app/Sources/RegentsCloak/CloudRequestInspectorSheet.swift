import AppKit
import CloakChat
import SwiftUI
import UniformTypeIdentifiers

/// Pre-send cloud request review sheet ("Review request").
/// Displays the exact prepared outbound request that will be dispatched if approved.
/// If the message, model, route, or included context changes while reviewing, `isStale`
/// triggers a fresh re-preparation before sending.
struct CloudRequestReviewSheet: View {
    let prepared: PreparedCloudRequest
    let staleNotice: String?
    let onRefresh: () -> Void
    let onSend: () -> Void
    let onCancel: () -> Void

    @State private var showAliasMap = false
    @State private var showIncludedMessages = false

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text(CloudRequestInspector.explanation)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)

                    if let staleNotice {
                        banner(
                            symbol: "arrow.triangle.2.circlepath",
                            tint: .orange,
                            title: "Request updated",
                            detail: staleNotice)
                    }

                    if let degraded = prepared.degradedNotice {
                        banner(
                            symbol: "exclamationmark.shield.fill",
                            tint: .orange,
                            title: "Reduced protection",
                            detail: degraded)
                    }

                    destinationCard
                    outgoingTextCard
                    replacementsCard
                    includedContextCard
                    spendingCard
                }
                .padding(18)
            }
            Divider()
            footer
        }
        .frame(width: 560, height: 580)
        .textSelection(.enabled)
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(systemName: "eye.circle.fill")
                .font(.title2)
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Review request")
                    .font(.headline)
                Text("Exact request Cloak will send to \(prepared.destination)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    private var destinationCard: some View {
        InspectorSectionCard(title: "Destination", symbol: "network") {
            VStack(alignment: .leading, spacing: 6) {
                InspectorKVRow(label: "Route", value: prepared.destination)
                InspectorKVRow(label: "Transport", value: prepared.transport)
                InspectorKVRow(
                    label: "Rewriting",
                    value: prepared.rewrittenLocally ? "Rewritten locally before send" : "Original wording")
                InspectorKVRow(
                    label: "Reply handling",
                    value: prepared.restoresInReply
                        ? "Recognized placeholders restored on this Mac"
                        : "No placeholder restoration active")
            }
        }
    }

    private var outgoingTextCard: some View {
        InspectorSectionCard(title: "Outgoing message", symbol: "arrow.up.doc") {
            VStack(alignment: .leading, spacing: 8) {
                Text(prepared.outgoingText)
                    .font(.callout)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
                Text("This is the exact message text Cloak prepares for \(prepared.providerName).")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var replacementsCard: some View {
        InspectorSectionCard(title: "Replacements", symbol: "shield.lefthalf.filled") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Image(systemName: prepared.replacementCount > 0 ? "checkmark.shield.fill" : "shield")
                        .foregroundStyle(prepared.replacementCount > 0 ? .green : .secondary)
                        .accessibilityHidden(true)
                    Text(CloudRequestInspector.replacementSummary(count: prepared.replacementCount))
                        .font(.callout.weight(.medium))
                }
                Text("A completed scan reports what Cloak replaced. It is not proof that every identifying detail was removed.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)

                if !prepared.replacements.isEmpty {
                    DisclosureGroup("Masked details", isExpanded: $showAliasMap) {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(prepared.replacements) { item in
                                HStack(spacing: 8) {
                                    Text(item.alias)
                                        .font(.system(.caption, design: .monospaced).weight(.semibold))
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 2)
                                        .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 5))
                                    Text("→")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                    Text(item.original)
                                        .font(.caption)
                                        .foregroundStyle(.primary)
                                    Spacer(minLength: 0)
                                }
                            }
                            Text("Kept strictly in memory on this Mac — never sent to \(prepared.providerName).")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .padding(.top, 2)
                        }
                        .padding(.top, 6)
                    }
                    .font(.caption.weight(.medium))
                }
            }
        }
    }

    private var includedContextCard: some View {
        InspectorSectionCard(title: "Included context", symbol: "text.alignleft") {
            VStack(alignment: .leading, spacing: 6) {
                Text(prepared.includedContext.summary)
                    .font(.callout)
                if let project = prepared.includedContext.projectName {
                    InspectorKVRow(label: "Project", value: project)
                }
                if prepared.includedContext.privateTermsCount > 0 {
                    let c = prepared.includedContext.privateTermsCount
                    InspectorKVRow(label: "Private words", value: "\(c) active")
                }
                Label(prepared.includedContext.localContextExcludedNote, systemImage: "lock.laptopcomputer")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.top, 2)

                let priorMessages = Array(prepared.wireMessages.dropLast())
                if !priorMessages.isEmpty {
                    DisclosureGroup("\(priorMessages.count) earlier \(priorMessages.count == 1 ? "message" : "messages")", isExpanded: $showIncludedMessages) {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(priorMessages) { msg in
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(msg.role == "user" ? "Earlier message" : "Earlier reply")
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    Text(msg.content)
                                        .font(.caption)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .padding(8)
                                        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                                }
                            }
                        }
                        .padding(.top, 6)
                    }
                    .font(.caption.weight(.medium))
                }
            }
        }
    }

    private var spendingCard: some View {
        InspectorSectionCard(title: "Spending", symbol: "creditcard") {
            VStack(alignment: .leading, spacing: 6) {
                InspectorKVRow(label: "Payment", value: prepared.spending.method)
                if let estimate = prepared.costEstimate {
                    InspectorKVRow(
                        label: "Prompt size",
                        value: "~\(estimate.estimatedInputTokens.formatted(.number)) tokens")
                    if let rate = estimate.formattedRate {
                        InspectorKVRow(label: "Model rate", value: rate)
                    }
                    if let range = estimate.formattedEstimatedRange {
                        InspectorKVRow(label: "Est. cost", value: range)
                    }
                    if let hold = estimate.formattedProtocolMaxHold {
                        InspectorKVRow(label: "Max hold", value: hold)
                    }
                    if let available = estimate.availableCapacityNote {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text("Available")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .frame(width: 86, alignment: .leading)
                            HStack(spacing: 5) {
                                if estimate.isCapacityWarning {
                                    Image(systemName: "exclamationmark.triangle.fill")
                                        .font(.caption)
                                        .foregroundStyle(.orange)
                                        .accessibilityHidden(true)
                                }
                                Text(available)
                                    .font(.callout)
                                    .foregroundStyle(estimate.isCapacityWarning ? .orange : .primary)
                                    .monospacedDigit()
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 0)
                        }
                    }
                }
                InspectorKVRow(label: "Details", value: prepared.spending.detail)
                if prepared.costEstimate?.formattedEstimatedRange != nil {
                    Text("Estimate before send — actual charge depends on reply length and provider billing.")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .padding(.top, 2)
                }
            }
        }
    }

    private var footer: some View {
        HStack(spacing: 10) {
            Button("Cancel", role: .cancel, action: onCancel)
                .keyboardShortcut(.cancelAction)
            Button("Refresh", action: onRefresh)
                .controlSize(.regular)
            Spacer(minLength: 0)
            Button("Send to \(prepared.providerName)", action: onSend)
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
    }

    private func banner(symbol: String, tint: Color, title: String, detail: String) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: symbol)
                .foregroundStyle(tint)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.callout.weight(.semibold))
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(10)
        .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(tint.opacity(0.35), lineWidth: 1))
    }
}

/// Post-send immutable receipt inspector ("Receipt").
/// Always renders the recorded receipt from actual dispatch rather than reconstructing from current chat state.
struct SentCloudReceiptSheet: View {
    let receipt: SentCloudReceipt
    let onClose: () -> Void

    @State private var showAliasMap = false
    @State private var showIncludedMessages = false
    @State private var exportedStatus: String?
    @State private var copiedMismatchReport = false

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text(CloudRequestInspector.explanation)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)

                    if let degraded = receipt.degradedNotice {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.shield.fill")
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Reduced protection")
                                    .font(.callout.weight(.semibold))
                                Text(degraded)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 0)
                        }
                        .padding(10)
                        .background(Color.orange.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
                    }

                    InspectorSectionCard(title: "Destination", symbol: "network") {
                        VStack(alignment: .leading, spacing: 6) {
                            InspectorKVRow(label: "Route", value: receipt.destination)
                            InspectorKVRow(label: "Transport", value: receipt.transport)
                            InspectorKVRow(
                                label: "Sent",
                                value: receipt.sentAt.formatted(date: .abbreviated, time: .shortened))
                            InspectorKVRow(
                                label: "Rewriting",
                                value: receipt.rewrittenLocally ? "Rewritten locally before send" : "Original wording")
                            if receipt.restoredPlaceholderCount > 0 {
                                InspectorKVRow(
                                    label: "Reply handling",
                                    value: "\(receipt.restoredPlaceholderCount) \(receipt.restoredPlaceholderCount == 1 ? "name" : "names") restored on this Mac")
                            }
                        }
                    }

                    if let sr = receipt.surplusReceipt {
                        InspectorSectionCard(title: "Surplus Route & Integrity", symbol: "chart.line.downtrend.xyaxis") {
                            VStack(alignment: .leading, spacing: 6) {
                                if let family = sr.providerFamily {
                                    InspectorKVRow(label: "Provider family", value: family)
                                }
                                if let servedBy = sr.servedBy {
                                    InspectorKVRow(label: "Served by", value: servedBy)
                                }
                                if let level = sr.privacyLevel {
                                    InspectorKVRow(label: "Privacy level", value: level)
                                }
                                if let buyer = sr.buyerCostMicro {
                                    let listSuffix = sr.listCostMicro.map { list -> String in
                                        let pct = sr.savingsPercent.map { " (-\($0)%)" } ?? ""
                                        return " vs \(Money.dollars(microUSD: list)) list\(pct)"
                                    } ?? ""
                                    InspectorKVRow(label: "Cost", value: "\(Money.dollars(microUSD: buyer))\(listSuffix)")
                                }
                                if let ms = sr.routingDecisionMs {
                                    InspectorKVRow(label: "Route decision", value: "\(ms) ms")
                                }
                                if let attempts = sr.attempts {
                                    InspectorKVRow(label: "Upstream attempts", value: "\(attempts)")
                                }
                                if let reqID = sr.requestID {
                                    InspectorKVRow(label: "Request ID", value: reqID)
                                }
                                if let tx = sr.paymentTxHash {
                                    InspectorKVRow(label: "Base x402 tx", value: tx)
                                }
                                Text("Surplus runs listing gates, spot checks, and tokenizer/divergence checks on sellers, but Cloak cannot cryptographically verify remote weights or enclaves.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                HStack(spacing: 8) {
                                    Button(copiedMismatchReport ? "Copied mismatch report" : "Copy mismatch report") {
                                        NSPasteboard.general.clearContents()
                                        NSPasteboard.general.setString(sr.mismatchReportText(), forType: .string)
                                        copiedMismatchReport = true
                                    }
                                    .controlSize(.small)
                                    Text("Omits prompt text, API keys, and wallet secrets.")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                                .padding(.top, 2)
                            }
                        }
                    }

                    InspectorSectionCard(title: "Outgoing message", symbol: "arrow.up.doc") {
                        Text(receipt.outgoingText)
                            .font(.callout)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(10)
                            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
                    }

                    InspectorSectionCard(title: "Replacements", symbol: "shield.lefthalf.filled") {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 6) {
                                Image(systemName: receipt.replacementCount > 0 ? "checkmark.shield.fill" : "shield")
                                    .foregroundStyle(receipt.replacementCount > 0 ? .green : .secondary)
                                    .accessibilityHidden(true)
                                Text(CloudRequestInspector.replacementSummary(count: receipt.replacementCount))
                                    .font(.callout.weight(.medium))
                            }
                            if !receipt.replacements.isEmpty {
                                DisclosureGroup("Masked details", isExpanded: $showAliasMap) {
                                    VStack(alignment: .leading, spacing: 6) {
                                        ForEach(receipt.replacements) { item in
                                            HStack(spacing: 8) {
                                                Text(item.alias)
                                                    .font(.system(.caption, design: .monospaced).weight(.semibold))
                                                    .padding(.horizontal, 6)
                                                    .padding(.vertical, 2)
                                                    .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 5))
                                                Text("→")
                                                    .font(.caption)
                                                    .foregroundStyle(.secondary)
                                                Text(item.original)
                                                    .font(.caption)
                                                Spacer(minLength: 0)
                                            }
                                        }
                                    }
                                    .padding(.top, 6)
                                }
                                .font(.caption.weight(.medium))
                            }
                        }
                    }

                    InspectorSectionCard(title: "Included context", symbol: "text.alignleft") {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(receipt.includedContext.summary)
                                .font(.callout)
                            if let project = receipt.includedContext.projectName {
                                InspectorKVRow(label: "Project", value: project)
                            }
                            Label(receipt.includedContext.localContextExcludedNote, systemImage: "lock.laptopcomputer")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            let priorMessages = Array(receipt.wireMessages.dropLast())
                            if !priorMessages.isEmpty {
                                DisclosureGroup("\(priorMessages.count) earlier \(priorMessages.count == 1 ? "message" : "messages")", isExpanded: $showIncludedMessages) {
                                    VStack(alignment: .leading, spacing: 8) {
                                        ForEach(priorMessages) { msg in
                                            VStack(alignment: .leading, spacing: 2) {
                                                Text(msg.role == "user" ? "Earlier message" : "Earlier reply")
                                                    .font(.caption2.weight(.semibold))
                                                    .foregroundStyle(.secondary)
                                                Text(msg.content)
                                                    .font(.caption)
                                                    .frame(maxWidth: .infinity, alignment: .leading)
                                                    .padding(8)
                                                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                                            }
                                        }
                                    }
                                    .padding(.top, 6)
                                }
                                .font(.caption.weight(.medium))
                            }
                        }
                    }

                    InspectorSectionCard(title: "Spending", symbol: "creditcard") {
                        VStack(alignment: .leading, spacing: 6) {
                            InspectorKVRow(label: "Payment", value: receipt.spending.method)
                            if let usage = receipt.usage {
                                InspectorKVRow(label: "Funding", value: usage.fundingLabel)
                                InspectorKVRow(label: "Accounting", value: usage.statusLabel)
                                InspectorKVRow(
                                    label: "Compute value",
                                    value: usage.computeValueMicroUSD.map { ArcUSDC(microUnits: $0).formattedUSD } ?? "Unknown")
                                if let diem = usage.diemCreditsMicroUSD {
                                    InspectorKVRow(
                                        label: "DIEM credits",
                                        value: "\(SpendReceipt.formatDIEM(microUnits: diem)) DIEM")
                                }
                                if let usd = usage.usdCreditsMicroUSD {
                                    InspectorKVRow(
                                        label: "USD credits",
                                        value: ArcUSDC(microUnits: usd).formattedUSD)
                                }
                                if let ethGwei = usage.ethSpentGwei {
                                    InspectorKVRow(
                                        label: "ETH deducted",
                                        value: UnifiedBalanceSummary.formatETH(gwei: ethGwei))
                                }
                            }
                            InspectorKVRow(label: "Details", value: receipt.spending.detail)
                        }
                    }

                    if let sig = receipt.nearSignature {
                        InspectorSectionCard(
                            title: "Signature",
                            symbol: sig.isVerified ? "checkmark.seal.fill" : "exclamationmark.circle"
                        ) {
                            VStack(alignment: .leading, spacing: 6) {
                                switch (sig.isVerified, sig.kind) {
                                case (true, .providerTee?): StatusPill("Model signed", .ready)
                                case (true, .gateway?): StatusPill("Gateway signed", .ready)
                                default: StatusPill("Not verified", .off)
                                }
                                Text(sig.tooltipDetail)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                if let algo = sig.signingAlgo {
                                    InspectorKVRow(label: "Algorithm", value: algo.uppercased())
                                }
                                if let signer = sig.signingAddress {
                                    InspectorKVRow(label: "Signer key", value: signer)
                                }
                                if let reqHash = sig.requestHash {
                                    InspectorKVRow(label: "Request hash", value: reqHash)
                                }
                                if let respHash = sig.responseHash {
                                    InspectorKVRow(label: "Reply hash", value: respHash)
                                }
                                if let chatId = sig.chatId {
                                    InspectorKVRow(label: "Completion", value: chatId)
                                }
                            }
                        }
                    }
                }
                .padding(18)
            }
            Divider()
            HStack(spacing: 10) {
                Button {
                    exportSingleReceipt()
                } label: {
                    Label("Export Receipt…", systemImage: "square.and.arrow.up")
                }
                .controlSize(.regular)
                if let exportedStatus {
                    Text(exportedStatus)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
                Button("Done", action: onClose)
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(width: 560, height: 560)
        .textSelection(.enabled)
    }

    private func exportSingleReceipt() {
        Task {
            let panel = NSSavePanel()
            panel.title = "Export Receipt"
            panel.allowedContentTypes = [.json]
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
            } catch {
                exportedStatus = "Export failed"
            }
        }
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(systemName: "doc.text.magnifyingglass")
                .font(.title2)
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Receipt")
                    .font(.headline)
                Text("Recorded outgoing request to \(receipt.destination)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }
}

/// Explicit "Try a cloud model…" continuation sheet opened from a local answer.
/// Defaults to NEAR AI when the security profile allows it, keeps the original
/// local conversation strictly local-locked, and routes directly into
/// **Review request** so nothing leaves this Mac unreviewed.
struct CloudContinuationSheet: View {
    enum Destination: String, CaseIterable, Identifiable {
        case near
        case venice
        case surplus
        case boundless
        case zkapi

        var id: Self { self }
    }

    let chat: Chat
    let pending: Chat.PendingCloudContinuation
    let showNearSettings: () -> Void
    let onCancel: () -> Void

    @State private var destination: Destination
    @State private var questionText: String
    @State private var includeLocalAnswer = false

    init(
        chat: Chat,
        pending: Chat.PendingCloudContinuation,
        showNearSettings: @escaping () -> Void,
        onCancel: @escaping () -> Void
    ) {
        self.chat = chat
        self.pending = pending
        self.showNearSettings = showNearSettings
        self.onCancel = onCancel
        let profile = chat.settings.securityProfile
        let initial: Destination = if profile.allowsNear {
            .near
        } else if profile.allowsTokenInference {
            switch chat.settings.payProvider {
            case .venice: .venice
            case .surplus: .surplus
            case .boundless: .boundless
            }
        } else {
            .zkapi
        }
        _destination = State(initialValue: initial)
        _questionText = State(initialValue: pending.sourceTurn.original)
    }

    private var allowedDestinations: [Destination] {
        let profile = chat.settings.securityProfile
        var list: [Destination] = []
        if profile.allowsNear { list.append(.near) }
        if profile.allowsTokenInference {
            list.append(.venice)
            list.append(.surplus)
            list.append(.boundless)
        }
        if profile.allowsZkAPI { list.append(.zkapi) }
        return list
    }

    private func label(for dest: Destination) -> (title: String, detail: String, symbol: String) {
        switch dest {
        case .near:
            return (
                "\(Chat.Kind.near.name) · \(chat.nearMode.selectedModel.name)",
                "Verified secure hardware · end-to-end encrypted · NEAR API key",
                "cpu"
            )
        case .venice:
            return (
                "Venice · \(chat.veniceMode.effectiveChoice?.name ?? "Private Model")",
                "Zero-retention · \(chat.settings.venicePays == .key ? "Venice account (DIEM / credits)" : "Base USDC wallet")",
                "bolt.shield"
            )
        case .surplus:
            return (
                "Surplus · \(chat.surplusMode.effectiveChoice?.name ?? "Claude Sonnet 4.5")",
                "Order-book · \(chat.settings.surplusPays == .key ? "Surplus API key" : "Base USDC x402 wallet")",
                "chart.line.downtrend.xyaxis"
            )
        case .boundless:
            return (
                "Boundless · \(Chat.shortModelName(chat.wallet.model))",
                "Rewritten on this Mac · Tempo USDC.e wallet",
                "arrow.triangle.branch"
            )
        case .zkapi:
            return (
                "\(Chat.Kind.v.name) · \(chat.activeModelName(for: .v, conversation: nil))",
                "Unlinkable payments · Tor · rewritten on this Mac · ETH deposit",
                "theatermasks"
            )
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "arrow.triangle.branch")
                    .font(.title2)
                    .foregroundStyle(Color.accentColor)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Cloud model")
                        .font(.headline)
                    Text("Opens a linked cloud chat and reviews the exact request before anything leaves this Mac.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 14)

            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    InspectorSectionCard(title: "Destination", symbol: "cloud") {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(allowedDestinations) { dest in
                                let info = label(for: dest)
                                let selected = destination == dest
                                Button {
                                    destination = dest
                                } label: {
                                    HStack(alignment: .top, spacing: 8) {
                                        Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                                            .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                                            .padding(.top, 1)
                                            .accessibilityHidden(true)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(info.title)
                                                .font(.callout.weight(selected ? .semibold : .medium))
                                                .foregroundStyle(.primary)
                                            Text(info.detail)
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                        }
                                        Spacer(minLength: 0)
                                    }
                                    .padding(8)
                                    .background(
                                        selected ? Color.accentColor.opacity(0.10) : Color.primary.opacity(0.03),
                                        in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                }
                                .buttonStyle(.plain)
                                .accessibilityAddTraits(selected ? .isSelected : [])
                            }
                            if destination == .near && chat.nearMode.hasKey == false {
                                HStack(spacing: 8) {
                                    Image(systemName: "key.fill")
                                        .foregroundStyle(.orange)
                                        .accessibilityHidden(true)
                                    Text("Add your NEAR API key in Settings before sending.")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                    Spacer(minLength: 0)
                                    Button("Add NEAR Key…") {
                                        onCancel()
                                        showNearSettings()
                                    }
                                    .controlSize(.small)
                                }
                                .padding(.top, 4)
                            }
                        }
                    }

                    InspectorSectionCard(title: "Message", symbol: "text.alignleft") {
                        VStack(alignment: .leading, spacing: 8) {
                            TextEditor(text: $questionText)
                                .font(.callout)
                                .frame(minHeight: 88, maxHeight: 140)
                                .padding(6)
                                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))

                            if let answer = pending.sourceTurn.answer, !answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                Toggle("Include answer excerpt", isOn: $includeLocalAnswer)
                                    .font(.caption)
                            }

                            VStack(alignment: .leading, spacing: 4) {
                                Label(
                                    "Your original local chat stays strictly on this Mac.",
                                    systemImage: "lock.laptopcomputer"
                                )
                                Label(
                                    "Not copied: USER.md, MEMORY.md, approved folders\(pending.hadEarlierTurns ? ", earlier local turns" : "")\(pending.hadAttachments ? ", local attachments" : "").",
                                    systemImage: "checkmark.shield"
                                )
                            }
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .padding(.top, 2)
                        }
                    }
                }
                .padding(18)
            }

            Divider()

            HStack {
                Button("Cancel", role: .cancel, action: onCancel)
                    .keyboardShortcut(.cancelAction)
                Spacer(minLength: 0)
                Button("Review…") {
                    let (mode, provider): (Chat.Kind, PayProvider?) = switch destination {
                    case .near: (.near, nil)
                    case .venice: (.token, .venice)
                    case .surplus: (.token, .surplus)
                    case .boundless: (.token, .boundless)
                    case .zkapi: (.v, nil)
                    }
                    chat.confirmCloudContinuation(
                        pending,
                        targetMode: mode,
                        payProvider: provider,
                        question: questionText,
                        includeLocalAnswer: includeLocalAnswer)
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(questionText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(width: 540, height: 520)
    }
}

private struct InspectorSectionCard<Content: View>: View {
    let title: String
    let symbol: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(title, systemImage: symbol)
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            content
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
    }
}

private struct InspectorKVRow: View {
    let label: String
    let value: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(width: 86, alignment: .leading)
            Text(value)
                .font(.callout)
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
    }
}
