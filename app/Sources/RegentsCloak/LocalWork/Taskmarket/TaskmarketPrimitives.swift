import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

// MARK: - Unique ForEach Identity & Virtualized Filterable Lists

struct TMUniqueRow<Item>: Identifiable {
    let id: String
    let item: Item
}

func tmUniqueRows<Item: Identifiable>(_ items: [Item]) -> [TMUniqueRow<Item>] {
    var seen: [String: Int] = [:]
    seen.reserveCapacity(items.count)
    return items.map { item in
        let base = String(describing: item.id)
        let count = seen[base, default: 0]
        seen[base] = count + 1
        return TMUniqueRow(id: count == 0 ? base : "\(base)#\(count)", item: item)
    }
}

struct TaskmarketInlineFilterBar: View {
    let prompt: String
    @Binding var query: String
    let shownCount, totalCount: Int

    var body: some View {
        let active = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if totalCount > 5 || active {
            AdaptiveSplitRow(spacing: 8, minSpacer: nil) {
                TextField(prompt, text: $query).textFieldStyle(.roundedBorder).controlSize(.small)
            } trailing: {
                if active {
                    HStack(spacing: 6) {
                        Text("\(shownCount.formatted()) of \(totalCount.formatted())")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        Button("Clear") { query = "" }.controlSize(.small).fixedSize()
                    }
                }
            }
        }
    }
}

struct TaskmarketEmptyFilterRow: View {
    let message: String
    let onClear: () -> Void

    var body: some View {
        AdaptiveSplitRow(spacing: 8, minSpacer: nil) {
            Text(message).font(.caption).foregroundStyle(.secondary)
        } trailing: {
            Button("Clear Filter", action: onClear).controlSize(.small).fixedSize()
        }
    }
}

struct TaskmarketFilterableList<Item: Identifiable, RowContent: View>: View {
    let items: [Item]
    let noun, prompt: String
    @Binding var query: String
    var emptyText: String? = nil
    var spacing: CGFloat = 8
    var boundedHeight: CGFloat? = nil
    let search: (Item) -> String
    @ViewBuilder let row: (Item) -> RowContent

    init(
        _ items: [Item], noun: String, prompt: String, query: Binding<String>, emptyText: String? = nil,
        spacing: CGFloat = 8, boundedHeight: CGFloat? = nil,
        search: @escaping (Item) -> String, @ViewBuilder row: @escaping (Item) -> RowContent
    ) {
        self.items = items
        self.noun = noun
        self.prompt = prompt
        self._query = query
        self.emptyText = emptyText
        self.spacing = spacing
        self.boundedHeight = boundedHeight
        self.search = search
        self.row = row
    }

    var body: some View {
        if items.isEmpty, let emptyText {
            Text(emptyText).font(.caption).foregroundStyle(.secondary)
        } else {
            let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let filtered = q.isEmpty ? items : items.filter { search($0).lowercased().contains(q) }
            let uniqueRows = tmUniqueRows(filtered)
            VStack(alignment: .leading, spacing: spacing) {
                TaskmarketInlineFilterBar(prompt: prompt, query: $query, shownCount: filtered.count, totalCount: items.count)
                if filtered.isEmpty && !items.isEmpty {
                    TaskmarketEmptyFilterRow(message: "No \(noun) match this filter.") { query = "" }
                } else if let height = boundedHeight, uniqueRows.count > 5 {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: spacing) { ForEach(uniqueRows) { row($0.item) } }
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(height: height)
                } else {
                    LazyVStack(alignment: .leading, spacing: spacing) { ForEach(uniqueRows) { row($0.item) } }
                }
            }
        }
    }
}

/// Reusable section card wrapping a headline/refresh header, empty state, and virtualized filterable list.
struct TMSectionListCard<Item: Identifiable, RowContent: View>: View {
    let title, noun, prompt: String
    let items: [Item]
    @Binding var query: String
    var emptyText: String? = nil
    var spacing: CGFloat = 8
    var boundedHeight: CGFloat? = nil
    var onRefresh: (() -> Void)? = nil
    let search: (Item) -> String
    @ViewBuilder let row: (Item) -> RowContent

    var body: some View {
        TMSurface {
            VStack(alignment: .leading, spacing: 8) {
                let heading = "\(title) (\(TMH.formatCount(items.count)))"
                if let onRefresh { TMCardHeader(title: heading, action: onRefresh) }
                else { Text(heading).font(.headline).monospacedDigit() }
                TaskmarketFilterableList(
                    items, noun: noun, prompt: prompt, query: $query, emptyText: emptyText,
                    spacing: spacing, boundedHeight: boundedHeight, search: search, row: row
                )
            }
        }
    }
}

struct TMAsyncButton: View {
    let title: String
    var primary = false
    var size: ControlSize = .small
    var tint: Color? = nil
    var disabled = false
    let action: @MainActor () async -> Void

    init(
        _ title: String, primary: Bool = false, size: ControlSize = .small,
        tint: Color? = nil, disabled: Bool = false, action: @escaping @MainActor () async -> Void
    ) {
        self.title = title
        self.primary = primary
        self.size = size
        self.tint = tint
        self.disabled = disabled
        self.action = action
    }

    var body: some View {
        Button(title) { Task { await action() } }
            .buttonStyle(primary ? .cloakProminent : .cloakPush)
            .controlSize(size).tint(tint).fixedSize().disabled(disabled)
    }
}

// MARK: - 10x Taskmarket 5-Step Workflow Rail

struct TaskmarketWorkflowRail: View {
    @Bindable var store: TaskmarketStore
    let bundle: TMTaskDetailBundle
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let snap = store.workflowSnapshot(for: bundle)
        let border = snap.isAttention ? Color.orange.opacity(0.35) : Color.primary.opacity(0.09)
        let bg = snap.isAttention
            ? Color.orange.opacity(colorScheme == .dark ? 0.12 : 0.07)
            : Color.primary.opacity(colorScheme == .dark ? 0.045 : 0.025)
        VStack(alignment: .leading, spacing: 10) {
            TMFlowLayout(spacing: 8, lineSpacing: 6) {
                ForEach(TMWorkflowStepKind.allCases) { step in
                    let done = snap.completedSteps.contains(step)
                    let active = snap.activeStep == step
                    let iconColor: Color = done ? .green : (active ? (snap.isAttention ? .orange : .accentColor) : .secondary)
                    HStack(spacing: 4) {
                        Image(systemName: done ? "checkmark.circle.fill" : (active ? "circle.inset.filled" : "circle"))
                            .font(.caption2).foregroundStyle(iconColor)
                        Text(step.shortTitle)
                            .font(.caption2.weight(active ? .semibold : .regular))
                            .foregroundStyle(done || active ? .primary : .secondary)
                    }
                    if step != TMWorkflowStepKind.allCases.last {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 9, weight: .semibold)).foregroundStyle(.tertiary)
                            .flipsForRightToLeftLayoutDirection(true)
                    }
                }
            }
            AdaptiveSplitRow(alignment: .center, spacing: 10, verticalSpacing: 6, trailingWrap: .trailing) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: snap.headline).font(.callout.weight(.semibold))
                        .foregroundStyle(snap.isAttention ? Color.orange : .primary).tmWrapText()
                    Text(verbatim: snap.detail).font(.caption).foregroundStyle(.secondary).tmWrapText()
                }
            } trailing: {
                if let cta = snap.ctaLabel, snap.ctaKind != .none {
                    Button(cta) { store.executeWorkflowCTA(snap.ctaKind, bundle: bundle) }
                        .tmPrimaryButton().tint(snap.isAttention ? .orange : nil).disabled(store.isBusy)
                }
            }
        }
        .padding(12).frame(maxWidth: .infinity, alignment: .leading)
        .background(bg, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(border, lineWidth: 1))
        .accessibilityIdentifier("cloak.taskmarket.workflowRail")
    }
}

// MARK: - 10x Payout Reconciliation & Private Funds Deposit Card

struct TaskmarketPayoutReconcileCard: View {
    @Bindable var store: TaskmarketStore

    var body: some View {
        let rec = store.payoutReconciliation
        let liquidVal: String = if rec.balanceRpcError != nil { "Unavailable" }
            else if let micro = rec.liquidMicroUsd { "\(TMH.formatMicro(micro)) \(rec.stableSymbol)" }
            else { "—" }
        let pendingVal = "\(TMH.formatCount(rec.reconcilingOps.count)) pending"
        TMSurface {
            VStack(alignment: .leading, spacing: 10) {
                AdaptiveSplitRow(alignment: .top, spacing: 10, verticalSpacing: 6, trailingWrap: .trailing) {
                    VStack(alignment: .leading, spacing: 2) {
                        Label("Payout Reconciliation", systemImage: "arrow.left.arrow.right.circle").font(.headline)
                        Text(verbatim: "Active Rail: \(rec.railLabel)").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                    }
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        if rec.canDepositToPrivateFunds {
                            Button { store.openSendToPrivate() } label: {
                                Label("Deposit to Private Funds", systemImage: "lock.shield")
                            }
                            .tmPrimaryButton()
                            .tip("Move Base USDC to your Private Funds staging address and shield over Tor.")
                        } else if rec.network != .base {
                            TMAsyncButton("Switch to Base USDC", disabled: store.isBusy) { await store.switchNetwork(to: .base) }
                        }
                        if rec.balanceRpcError != nil {
                            TMAsyncButton("Retry Balance", disabled: store.isBusy) { await store.refreshWalletBalance() }
                        }
                    }
                }
                TMFlowLayout(spacing: 16, lineSpacing: 8) {
                    TMStatMini("Liquid Wallet", liquidVal)
                    TMStatMini("Settled (\(TMH.formatCount(rec.completedCount)))", TMH.formatMicro(rec.settledMicroUsd))
                    TMStatMini("Bonus Rewards (\(TMH.formatCount(rec.sponsoredRewardCount)))",
                               TMH.formatMicro(rec.sponsoredRewardsMicroUsd))
                    TMStatMini("Intents & Refunds", "\(pendingVal) · \(TMH.formatCount(rec.refundedCount)) refunded")
                }
                if let firstPending = rec.reconcilingOps.first {
                    let escrowNote = rec.pendingEscrowMicroUsd > 0 ? " (\(TMH.formatMicro(rec.pendingEscrowMicroUsd)) escrow)" : ""
                    let countText = TMH.plural(rec.reconcilingOps.count, "intent")
                    InlineNoticeBanner(
                        text: "\(countText) awaiting reconciliation\(escrowNote) — verify server status before retrying.",
                        tone: .attention, symbol: "arrow.trianglehead.2.clockwise.rotate.90"
                    ) {
                        TMFlowLayout(spacing: 6) {
                            TMAsyncButton("Reconcile Intent", primary: true, tint: .orange, disabled: store.isBusy) {
                                await store.retryOp(firstPending.opId)
                            }
                            Button("Activity…") { store.activeSheet = .activityAudit }.tmPushButton()
                        }
                    }
                }
                Text(verbatim: rec.privateFundsGuidance).font(.caption).foregroundStyle(.secondary).tmWrapText()
            }
        }
        .accessibilityIdentifier("cloak.taskmarket.payoutReconcileCard")
    }
}

// MARK: - Shared Layout, Typography & Input Primitives

struct TMSurface<Content: View>: View {
    @ViewBuilder let content: () -> Content
    var body: some View {
        content()
            .padding(14).frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
    }
}

struct TMCenteredScrollPage<Content: View>: View {
    @ViewBuilder let content: () -> Content
    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) { content() }
                .padding(20).frame(maxWidth: 1020, alignment: .leading).frame(maxWidth: .infinity)
        }
    }
}

struct TMDotSep: View {
    var body: some View { Text("·").font(.caption).foregroundStyle(.tertiary) }
}

struct TMPartyLabel: View {
    let display: String
    let fullTooltip: String
    var font: Font = .caption.monospaced()
    var style: Color = .primary
    @Environment(\.layoutDirection) private var layoutDirection

    var body: some View {
        Text(verbatim: display)
            .font(font).foregroundStyle(style).lineLimit(1).truncationMode(.middle)
            .environment(\.layoutDirection, display.hasPrefix("0x") ? .leftToRight : layoutDirection)
            .help(fullTooltip)
    }
}

struct TMCardHeader: View {
    let title: String
    var font: Font = .headline
    var buttonTitle: String = "Refresh"
    let action: () -> Void

    var body: some View {
        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
            Text(title).font(font).monospacedDigit()
        } trailing: {
            Button(buttonTitle, action: action).tmPushButton(size: .mini)
        }
    }
}

struct TMStatMini: View {
    let label, value: String
    init(_ label: String, _ value: String) {
        self.label = label
        self.value = value
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(label).font(.caption2).foregroundStyle(.secondary)
            Text(verbatim: value).font(.callout.weight(.semibold).monospacedDigit())
                .lineLimit(1).minimumScaleFactor(0.85).help(value)
        }
    }
}

struct TMLabeledInput: View {
    let title: String
    @Binding var text: String
    var placeholder: String? = nil
    var width: CGFloat
    var maxWidth: CGFloat? = nil
    @ScaledMetric(relativeTo: .body) private var fieldScale: CGFloat = 100

    init(_ title: String, text: Binding<String>, placeholder: String? = nil, width: CGFloat, maxWidth: CGFloat? = nil) {
        self.title = title
        self._text = text
        self.placeholder = placeholder
        self.width = width
        self.maxWidth = maxWidth
    }

    var body: some View {
        let scale = max(1.0, fieldScale / 100.0)
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption2).foregroundStyle(.secondary)
            TextField(title, text: $text, prompt: Text(placeholder ?? title))
                .labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit()
                .frame(minWidth: min(width * scale, 72 * scale), idealWidth: width * scale, maxWidth: (maxWidth ?? width) * scale)
        }
    }
}

struct TMLabeledPicker<Selection: Hashable, Content: View>: View {
    let title: String
    @Binding var selection: Selection
    @ViewBuilder let content: () -> Content

    init(_ title: String, selection: Binding<Selection>, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self._selection = selection
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption2).foregroundStyle(.secondary)
            Picker(title, selection: $selection, content: content).pickerStyle(.menu).labelsHidden().fixedSize()
        }
    }
}

struct TMSettingPickerRow<Selection: Hashable, Content: View>: View {
    let title, pickerTitle: String
    @Binding var selection: Selection
    @ViewBuilder let content: () -> Content

    var body: some View {
        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
            Text(title).font(.callout)
        } trailing: {
            Picker(pickerTitle, selection: $selection, content: content).pickerStyle(.menu).labelsHidden().fixedSize()
        }
    }
}

struct TMEditorBox: View {
    @Binding var text: String
    var minHeight: CGFloat
    var font: Font = .callout
    var monospacedLTR: Bool = false
    var invalid: Bool = false

    var body: some View {
        let stroke = invalid ? Color.red.opacity(0.6) : Color.primary.opacity(0.14)
        let base = TextEditor(text: $text).font(font).frame(minHeight: minHeight).padding(5)
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(stroke, lineWidth: 1))
        if monospacedLTR { base.environment(\.layoutDirection, .leftToRight) } else { base }
    }
}

struct TMConfigSwitchRow: View {
    let title, subtitle: String
    let value: Bool
    let set: @MainActor (Bool) async -> Void

    var body: some View {
        SubtitledSwitchRow(title: title, subtitle: subtitle, isOn: Binding(get: { value }, set: { v in Task { await set(v) } }))
    }
}

struct TMGateActionButton: View {
    @Bindable var store: TaskmarketStore
    let title, kind: String
    let taskID: String?
    var controlSize: ControlSize = .small
    var disabled: Bool = false

    var body: some View {
        Button(title) { Task { await store.prepareActionWithGate(kind: kind, taskID: taskID) } }
            .tmPushButton(size: controlSize).disabled(disabled)
    }
}

struct TMWorkInAgentMenu: View {
    @Bindable var store: TaskmarketStore
    let taskID: String
    let rawJSON: String?

    var body: some View {
        let mcpCapableIDs = Set(store.mcpTools.map(\.id))
        Menu("Open in Agent…") {
            Button("Cloak Isolated Chat (Built-in)") { Task { await store.startWork(taskID: taskID, rawJSON: rawJSON, tool: nil) } }
            if !store.allDetectedTools.isEmpty {
                Divider()
                ForEach(store.allDetectedTools) { tool in
                    let needsWire = mcpCapableIDs.contains(tool.id) && !store.wiredMcpToolIDs.contains(tool.id)
                    Button(needsWire ? "\(tool.name) · Connect MCP first" : tool.name) {
                        Task { await store.startWork(taskID: taskID, rawJSON: rawJSON, tool: tool) }
                    }
                }
            }
            Divider()
            if store.allDetectedTools.isEmpty || store.wiredMcpToolIDs.isEmpty {
                Button("Connect Coding Agents…") { store.selectedSubTab = .setup }
            }
            Button("Manage Connected Apps…") { AppDelegate.current?.showSettings(on: .connectedApps) }
        }
        .controlSize(.small).fixedSize()
    }
}

struct TMInstallModelHintRow: View {
    let message: String
    var body: some View {
        HStack(spacing: 6) {
            Text(verbatim: message).font(.caption).foregroundStyle(.secondary)
            Button("Install Model…") { AppDelegate.current?.openLocalModels() }.buttonStyle(.link).font(.caption)
        }
    }
}

struct TMLeakStatusText: View {
    let scan: TMLeakScan
    var body: some View {
        let pair: (String, Color) = if scan.isBlocked { ("Blocked: \(scan.blockSummary)", .red) }
            else if scan.isBinaryUnscanned { ("Binary (Unscanned)", .orange) }
            else if scan.piiCount > 0 { ("PII warning (\(TMH.formatCount(scan.piiCount)))", .orange) }
            else { ("Leak scan clean", .secondary) }
        Text(verbatim: pair.0).font(.caption.weight(.medium).monospacedDigit()).foregroundStyle(pair.1)
    }
}

struct TMBalanceGuidanceBanner: View {
    @Bindable var store: TaskmarketStore
    let requiredMicro: UInt64

    var body: some View {
        switch store.checkBalanceSufficiency(requiredMicro: requiredMicro) {
        case .ok: EmptyView()
        case .unavailable(let rpcErr):
            box(symbol: "exclamationmark.triangle", text: "Balance unavailable — verify funds before confirming.", helpText: rpcErr) {
                TMAsyncButton("Retry Balance", size: .mini, disabled: store.isBusy) { await store.refreshWalletBalance() }
            }
        case .insufficient(let req, let avail, let sym, let net):
            let msg = "Needs \(TMH.formatMicro(req)) \(sym) on \(net) (balance: \(TMH.formatMicro(avail)))."
            box(symbol: "exclamationmark.circle", text: msg, monospaced: true) {
                TMFlowLayout(spacing: 6) {
                    if let addr = TMH.nonEmpty(store.walletAddr) {
                        Button("Copy Deposit Address") {
                            store.copyToPasteboard(addr, label: "Copied deposit address (\(TMH.shortMiddle(addr))).")
                        }
                        .tmPushButton(size: .mini)
                    }
                    Button("Fund Wallet…") { AppDelegate.current?.showCloudAndFunds() }.tmPushButton(size: .mini)
                }
            }
        }
    }

    private func box<Trailing: View>(
        symbol: String, text: String, monospaced: Bool = false, helpText: String? = nil, @ViewBuilder trailing: () -> Trailing
    ) -> some View {
        let trailingView = trailing()
        return AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .trailing) {
            HStack(spacing: 6) {
                Image(systemName: symbol).font(.caption).foregroundStyle(.orange)
                Text(verbatim: text).font(monospaced ? .caption.monospacedDigit() : .caption)
                    .foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            .help(helpText ?? "")
        } trailing: { trailingView }
        .padding(8).background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }
}

struct TMCloudMarginMeterRow: View {
    @Bindable var store: TaskmarketStore
    let budget: TMTaskMarginBudget
    let taskID: String
    let rawJSON: String?

    var body: some View {
        let cap = budget.maxCloudSpendMicroUsd
        let spent = budget.spentCloudMicroUsd
        let ratio = cap > 0 ? min(1.0, Double(spent) / Double(cap)) : 0.0
        let overCap = cap > 0 && spent >= cap
        let nearCap = cap > 0 && ratio >= 0.80 && !overCap
        VStack(alignment: .leading, spacing: 5) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .trailing) {
                let text = cap > 0
                    ? "Cloud margin: \(TMH.formatMicro(spent)) / \(TMH.formatMicro(cap))"
                    : "Cloud spend: \(TMH.formatMicro(spent)) (uncapped)"
                Text(verbatim: text).font(.caption.monospacedDigit())
                    .foregroundStyle(overCap ? Color.red : (nearCap ? Color.orange : Color.secondary))
            } trailing: {
                if overCap {
                    TMFlowLayout(spacing: 6) {
                        if !store.installedModelIDs.isEmpty {
                            TMAsyncButton("Use Local AI ($0)", size: .mini) {
                                await store.startWork(taskID: taskID, rawJSON: rawJSON, tool: nil)
                            }
                        }
                        Button("Raise Margin Cap…") { store.selectedSubTab = .setup }.tmPushButton(size: .mini)
                    }
                }
            }
            if cap > 0 { ProgressView(value: ratio).tint(overCap ? .red : (nearCap ? .orange : Color.accentColor)) }
        }
    }
}

// MARK: - Shared Sandbox Timeline & Workspace Deliverables Cards

struct TMSandboxTimelineCard: View {
    @Bindable var store: TaskmarketStore
    let run: TMSandboxRunState
    let taskID: String
    let rawJSON: String?
    @State private var logExpanded = false

    var body: some View {
        let milestones: [(TMSandboxRunState.Stage, String)] = [
            (.preparingWorkspace, "Workspace Ready"), (.runningInSandbox, "Running in Sandbox"),
            (.scanningOutput, "Scanning Output"), (.readyForSubmit, "Ready for Touch ID Submit"),
        ]
        let logLabel = run.logLines.count > 80
            ? "Sandbox Output (last 80 of \(TMH.formatCount(run.logLines.count)) lines)"
            : "Sandbox Output (\(TMH.plural(run.logLines.count, "line")))"
        let stageIcon = run.stage == .readyForSubmit
            ? "checkmark.circle.fill"
            : (run.stage == .failed ? "exclamationmark.triangle.fill" : "cpu")
        TMSurface {
            VStack(alignment: .leading, spacing: 10) {
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    HStack(spacing: 8) {
                        Image(systemName: stageIcon)
                            .foregroundStyle(run.stage == .readyForSubmit ? .green : (run.stage == .failed ? .orange : Color.accentColor))
                        VStack(alignment: .leading, spacing: 1) {
                            Text("Pi MicroVM Sandbox Solver").font(.callout.weight(.semibold))
                            Text(verbatim: "\(run.stage.label) · \(run.model)")
                                .font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(run.model)
                        }
                    }
                } trailing: {
                    HStack(spacing: 6) {
                        if run.stage.isActive {
                            ProgressView().controlSize(.small)
                            Button("Stop") { store.cancelSandboxRun(taskID: taskID) }.tmPushButton(size: .mini)
                        } else {
                            TMAsyncButton("Re-run", size: .mini) { await store.solveInPiSandbox(taskID: taskID, rawJSON: rawJSON) }
                        }
                    }
                }
                TMFlowLayout(spacing: 10) {
                    ForEach(milestones, id: \.0.rawValue) { stage, label in
                        let done = run.stage.rawValue >= stage.rawValue && run.stage != .failed && run.stage != .cancelled
                        let cur = run.stage == stage
                        HStack(spacing: 4) {
                            Image(systemName: done ? "checkmark.circle.fill" : (cur ? "circle.inset.filled" : "circle"))
                                .font(.caption2).foregroundStyle(done ? .green : (cur ? Color.accentColor : .secondary))
                            Text(label).font(.caption2.weight(cur ? .semibold : .regular))
                                .foregroundStyle(done || cur ? .primary : .secondary)
                        }
                    }
                }
                if let err = run.errorText {
                    InlineNoticeBanner(text: err, tone: .attention) {
                        TMFlowLayout(spacing: 6) {
                            if run.needsMicroVMStart {
                                Button("Start MicroVM") { store.startSealedMicroVM() }.tmPrimaryButton()
                            }
                            if run.needsDoorStart {
                                Button("Open Cloak Incognito") { store.openCloakIncognitoForSandbox() }.tmPrimaryButton()
                            }
                            if run.needsComputeSetup {
                                Button("Install Model…") { AppDelegate.current?.openLocalModels() }.tmPrimaryButton()
                                Button("Cloud Wallets…") { AppDelegate.current?.showCloudAndFunds() }.tmPushButton()
                            }
                        }
                    }
                }
                if !run.logLines.isEmpty {
                    DisclosureGroup(isExpanded: $logExpanded) {
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 2) {
                                ForEach(Array(run.logLines.suffix(80).enumerated()), id: \.offset) { _, line in
                                    Text(verbatim: line).font(.caption2.monospaced()).foregroundStyle(.secondary)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                            .environment(\.layoutDirection, .leftToRight).padding(8)
                        }
                        .tmPreviewBox(maxHeight: 160)
                    } label: {
                        Text(verbatim: logLabel).font(.caption.weight(.medium)).monospacedDigit()
                    }
                }
            }
        }
    }
}

struct TMWorkspaceDeliverablesCard: View {
    @Bindable var store: TaskmarketStore
    let taskID: String
    let files: [TMWorkspaceDeliverable]
    @State private var query = ""

    var body: some View {
        TMSurface {
            VStack(alignment: .leading, spacing: 8) {
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    Label("Workspace Deliverables (\(TMH.formatCount(files.count)))", systemImage: "doc.badge.gearshape")
                        .font(.callout.weight(.semibold))
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        TMAsyncButton("Rescan", size: .mini) { await store.scanWorkspaceDeliverables(taskID: taskID) }
                        TMAsyncButton("Pick Other…", size: .mini) { await store.stageForCommittedTask(taskID) }
                    }
                }
                TaskmarketFilterableList(
                    files, noun: "deliverables", prompt: "Filter deliverables by file path or type",
                    query: $query, spacing: 6, boundedHeight: 220, search: { "\($0.relativePath) \($0.mimeType)" }
                ) { file in
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .trailing) {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(verbatim: file.relativePath).tmLTRMono(.callout.weight(.medium)).help(file.fullPath)
                            let stagedSuffix = file.alreadyStaged ? " · Staged" : ""
                            Text(verbatim: "\(CloakByteFormat.string(file.sizeBytes)) · \(file.mimeType)\(stagedSuffix)")
                                .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    } trailing: {
                        TMFlowLayout(spacing: 6) {
                            TMAsyncButton("Stage Only", disabled: store.isBusy) {
                                await store.stageWorkspaceFile(taskID: taskID, file: file, submitImmediately: false)
                            }
                            TMAsyncButton("Stage & Submit", primary: true, disabled: store.isBusy) {
                                await store.stageWorkspaceFile(taskID: taskID, file: file, submitImmediately: true)
                            }
                        }
                    }
                    .tmItemCard(opacity: 0.025)
                }
            }
        }
    }
}

// MARK: - Shared View Modifiers

extension View {
    func tmPrimaryButton(size: ControlSize = .small) -> some View {
        self.buttonStyle(.cloakProminent).controlSize(size).fixedSize()
    }

    func tmPushButton(size: ControlSize = .small) -> some View {
        self.buttonStyle(.cloakPush).controlSize(size).fixedSize()
    }

    func tmItemCard(padding: CGFloat = 8, radius: CGFloat = 7, opacity: Double = 0.03) -> some View {
        self.padding(padding)
            .background(Color.primary.opacity(opacity), in: RoundedRectangle(cornerRadius: radius, style: .continuous))
    }

    func tmTintedCard(
        _ tint: Color = .primary, padding: CGFloat = 10, radius: CGFloat = 8,
        fillOpacity: Double = 0.035, strokeOpacity: Double = 0.08
    ) -> some View {
        self.padding(padding)
            .background(tint.opacity(fillOpacity), in: RoundedRectangle(cornerRadius: radius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: radius, style: .continuous).strokeBorder(tint.opacity(strokeOpacity), lineWidth: 1))
    }

    func tmPreviewBox(maxHeight: CGFloat = 240) -> some View {
        self.frame(maxHeight: maxHeight)
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(.separator))
    }

    func tmWrapText() -> some View {
        self.fixedSize(horizontal: false, vertical: true)
    }

    func tmAmountText(_ font: Font = .callout.weight(.semibold)) -> some View {
        self.font(font.monospacedDigit()).lineLimit(1).minimumScaleFactor(0.8).layoutPriority(1)
    }

    func tmLTRMono(_ font: Font = .caption.monospaced()) -> some View {
        self.font(font).lineLimit(1).truncationMode(.middle).environment(\.layoutDirection, .leftToRight)
    }
}
