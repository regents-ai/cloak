import AppKit
import CloakChat
import CloakControl
import CloakDoor
import Observation
import SwiftUI

@MainActor @Observable
final class BoundlessSessionBudgetModel {
    enum Choice: Hashable {
        case once
        case standard
        case preset(UInt64)
        case custom
    }

    let presets: [UInt64]
    let minExclusive: UInt64
    let maxAllowed: UInt64?
    let allowStandard: Bool
    let standardLabel: String
    let allowCustom: Bool
    let unitLabel: String
    let formatAmount: (UInt64) -> String

    var choice: Choice = .once
    var customText = ""

    init(
        presets: [UInt64],
        minExclusive: UInt64,
        maxAllowed: UInt64?,
        allowStandard: Bool = false,
        standardLabel: String = "1 hour · Standard limits",
        allowCustom: Bool = true,
        unitLabel: String,
        formatAmount: @escaping (UInt64) -> String
    ) {
        self.presets = presets.filter { total in
            total > minExclusive && (maxAllowed.map { total <= $0 } ?? true)
        }
        self.minExclusive = minExclusive
        self.maxAllowed = maxAllowed
        self.allowStandard = allowStandard
        self.standardLabel = standardLabel
        self.allowCustom = allowCustom
        self.unitLabel = unitLabel
        self.formatAmount = formatAmount
    }

    var customValidation: (budget: UInt64?, error: String?, hint: String?) {
        let trimmed = customText.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            let floor = minExclusive > 0 ? " greater than \(formatAmount(minExclusive))" : ""
            return (nil, "Enter a 1-hour limit\(floor).", nil)
        }
        guard let parsed = ArcUSDC.parseUSD(trimmed), parsed.microUnits > 0 else {
            return (nil, "Enter a valid USD amount (up to 6 decimals).", nil)
        }
        if parsed.microUnits <= minExclusive {
            return (nil, "Must be greater than this request (\(formatAmount(minExclusive))).", nil)
        }
        if let maxAllowed, parsed.microUnits > maxAllowed {
            return (nil, "Exceeds active Spend Guard limit (\(formatAmount(maxAllowed)) available).", nil)
        }
        return (parsed.microUnits, nil, "Allows up to \(formatAmount(parsed.microUnits)) for 1 hour.")
    }

    var isValid: Bool {
        switch choice {
        case .once, .standard, .preset: true
        case .custom: customValidation.budget != nil
        }
    }

    var resolvedBudget: UInt64? {
        switch choice {
        case .once, .standard: nil
        case .preset(let total): total
        case .custom: customValidation.budget
        }
    }
}

private struct BoundlessSessionBudgetPicker: View {
    @Bindable var model: BoundlessSessionBudgetModel
    let onChange: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Picker("Spending permission", selection: $model.choice) {
                Text("This request only").tag(BoundlessSessionBudgetModel.Choice.once)
                if model.allowStandard {
                    Text(model.standardLabel).tag(BoundlessSessionBudgetModel.Choice.standard)
                }
                ForEach(model.presets, id: \.self) { total in
                    Text("1 hour · \(model.formatAmount(total)) total")
                        .tag(BoundlessSessionBudgetModel.Choice.preset(total))
                }
                if model.allowCustom {
                    Text("1 hour · Custom…").tag(BoundlessSessionBudgetModel.Choice.custom)
                }
            }
            .labelsHidden()
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityLabel("Spending permission")
            if model.choice == .custom {
                HStack(spacing: 6) {
                    Text("$").foregroundStyle(.secondary)
                    TextField("1-hour cap (USD)", text: $model.customText, prompt: Text("e.g. 5.00"))
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.callout.monospacedDigit())
                        .frame(maxWidth: 160)
                    Text(model.unitLabel).font(.callout).foregroundStyle(.secondary)
                }
                let check = model.customValidation
                if let error = check.error {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                } else if let hint = check.hint {
                    Text(hint)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let maxAllowed = model.maxAllowed {
                    Text("Active spending limit allows up to \(model.formatAmount(maxAllowed)).")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .onChange(of: model.choice) { _, _ in onChange() }
        .onChange(of: model.customText) { _, _ in onChange() }
    }
}

extension BoundlessMode {
    static let baseSessionPresetBudgets: [UInt64] = [
        250_000, 1_000_000, 5_000_000, 10_000_000, 25_000_000,
    ]
    static let tempoSessionPresetBudgets: [UInt64] = [
        1_000_000, 5_000_000, 10_000_000, 25_000_000,
    ]

    static func saturatingAdd(_ lhs: UInt64, _ rhs: UInt64) -> UInt64 {
        let (sum, overflow) = lhs.addingReportingOverflow(rhs)
        return overflow ? .max : sum
    }

    /// Maximum 1-hour session budget allowed by active SpendPolicy daily/monthly caps (plus any
    /// per-app daily/monthly caps). `currentAmount` is added back when already reserved in `snapshot`.
    static func maxSessionBudgetMicroUSD(
        policy: SpendPolicy,
        snapshot: SpendSnapshot,
        app: Door.BoundlessRequest?,
        currentAmount: UInt64
    ) -> UInt64? {
        var bounds: [UInt64] = []
        if policy.enabled {
            if snapshot.corruption != nil {
                bounds.append(currentAmount)
            } else {
                let committed = saturatingAdd(snapshot.spentTodayMicroUSD, snapshot.reservedMicroUSD)
                let remDaily = policy.dailyLimitMicroUSD > committed ? policy.dailyLimitMicroUSD - committed : 0
                bounds.append(saturatingAdd(remDaily, currentAmount))
                if let monthly = policy.monthlyLimitMicroUSD {
                    bounds.append(saturatingAdd(snapshot.remainingThisMonthMicroUSD(limit: monthly), currentAmount))
                }
            }
        }
        if let app {
            let appSum = snapshot.spendSummary(for: app.appID)
            if let daily = app.appDailyLimitMicroUSD {
                let rem = snapshot.corruption != nil ? 0 : appSum.remainingTodayMicroUSD(limit: daily)
                bounds.append(saturatingAdd(rem, currentAmount))
            }
            if let monthly = app.appMonthlyLimitMicroUSD {
                let rem = snapshot.corruption != nil ? 0 : appSum.remainingThisMonthMicroUSD(limit: monthly)
                bounds.append(saturatingAdd(rem, currentAmount))
            }
        }
        return bounds.min()
    }

    /// Only the owner can start a task, on an exact quote. No session survives relaunch.
    struct TaskSession: Identifiable {
        let id = UUID()
        let scope: Door.BoundlessScope
        let name, payer, payee, asset: String
        let perCall, budget: UInt64
        let deadline = ContinuousClock.now.advanced(by: .seconds(3600))
        let ends = Date.now.addingTimeInterval(3600)
        var used: UInt64 = 0
        var remaining: UInt64 { budget - used }
        var live: Bool { .now < deadline && .now < ends }

        func accepts(_ entry: BoundlessReceipt) -> Bool {
            live && entry.payer == payer && entry.payee == payee && entry.asset == asset
                && entry.amount <= min(perCall, remaining)
        }
    }

    func endTask() {
        taskSession = nil
        if let taskAttempt { AppDelegate.current?.door.stopBoundlessRequest(taskAttempt) }
    }

    func recheckTaskSessionPolicy(door: Door? = nil) {
        guard let session = taskSession else { return }
        let activeDoor = door ?? AppDelegate.current?.door
        let currentPolicy = AppSettings.spendPolicy(in: .standard)
        if !session.live || settings.doorPaused || refusal != nil || currentPolicy != session.scope.spending {
            endTask()
            return
        }
        if let activeDoor {
            if !activeDoor.isBoundlessScopeActive(session.scope.appID) {
                endTask()
                return
            }
            let app = activeDoor.apps.first { $0.id == session.scope.appID }
            let grants = activeDoor.boundlessGrantIDs(session.scope.appID)
            let appInvalid = app.map { $0.policy != session.scope.rules || $0.policy.isPaused || $0.policy.localOnly } ?? false
            if appInvalid || grants != session.scope.grants {
                endTask()
            }
        }
    }

    func approveApp(
        _ app: Door.BoundlessRequest,
        entry: BoundlessReceipt,
        preview: String,
        estimate: String,
        limit: UInt64,
        maxSessionBudget: UInt64?
    ) async throws -> UInt64? {
        let network = entry.rail
        let canExtend = maxSessionBudget.map { $0 > entry.amount } ?? true
        let eligible = app.scope != nil && taskSession == nil && network == .base && canExtend
        let budgetModel: BoundlessSessionBudgetModel? = eligible
            ? BoundlessSessionBudgetModel(
                presets: Self.baseSessionPresetBudgets,
                minExclusive: entry.amount,
                maxAllowed: maxSessionBudget,
                unitLabel: network.token,
                formatAmount: { network.money($0) }
            )
            : nil

        let review = NSStackView()
        review.orientation = .vertical
        review.alignment = .leading
        review.spacing = 10
        let cardHost = NSHostingView(
            rootView: BoundlessAppApprovalSummary(
                appName: app.appName,
                model: entry.model,
                rail: network,
                amount: network.money(entry.amount),
                estimate: estimate,
                preview: preview,
                budgetModel: budgetModel,
                onLayoutChange: {}
            )
        )
        let syncAlert: @MainActor () -> Void = { [weak self, weak review, weak cardHost, weak budgetModel] in
            guard let review, let cardHost else { return }
            cardHost.setFrameSize(NSSize(width: 348, height: cardHost.fittingSize.height))
            review.setFrameSize(review.fittingSize)
            if let budgetModel {
                self?.reviewWindow?.buttons.first?.isEnabled = budgetModel.isValid
            }
            self?.reviewWindow?.layout()
        }
        let scheduleSync: @MainActor () -> Void = {
            RunLoop.main.perform(inModes: [.modalPanel, .default]) {
                MainActor.assumeIsolated { syncAlert() }
            }
        }
        cardHost.rootView = BoundlessAppApprovalSummary(
            appName: app.appName,
            model: entry.model,
            rail: network,
            amount: network.money(entry.amount),
            estimate: estimate,
            preview: preview,
            budgetModel: budgetModel,
            onLayoutChange: scheduleSync
        )
        cardHost.setFrameSize(NSSize(width: 348, height: cardHost.fittingSize.height))
        review.addArrangedSubview(cardHost)
        review.setFrameSize(review.fittingSize)
        var details = ""
        if eligible, let scope = app.scope {
            details = "Task \(scope.job.uuidString.prefix(8)) · \(network.money(limit)) max per request\n"
                + "Timed access sends this task’s text and pays automatically. The total includes this payment, before refunds."
        }
        let ok = await confirm(title: "Approve Boundless payment?",
                               text: details, action: "Pay \(network.money(entry.amount))", accessory: review)
        if !ok { throw PaymentCancelled() }
        guard let budgetModel else { return nil }
        switch budgetModel.choice {
        case .once, .standard:
            return nil
        case .preset(let total):
            guard total > entry.amount, maxSessionBudget.map({ total <= $0 }) ?? true else {
                throw Failure("The selected 1-hour limit is no longer within active spending limits.")
            }
            return total
        case .custom:
            guard let total = budgetModel.customValidation.budget,
                  total > entry.amount,
                  maxSessionBudget.map({ total <= $0 }) ?? true else {
                throw Failure("Enter a valid 1-hour spending limit.")
            }
            return total
        }
    }

    /// Turn-1 disclosure & optional 1-hour session approval for built-in agents (Nanocode / Cloud Agent)
    /// running on Tempo or Boundless API key.
    func reviewAgentRun(
        name: String,
        model: String,
        rail: BoundlessRail,
        body: Data,
        estimatedMaxMicroUSD: UInt64
    ) async -> Door.BoundlessAgentDecision {
        let preview = String(decoding: body, as: UTF8.self)
        let isTempo = rail == .tempo
        let policy = AppSettings.spendPolicy(in: .standard)
        let maxSessionBudget: UInt64? = if isTempo {
            Self.maxSessionBudgetMicroUSD(
                policy: policy,
                snapshot: await ledger.snapshot(),
                app: nil,
                currentAmount: 0
            )
        } else {
            nil
        }
        let canCustom = isTempo && (maxSessionBudget.map { $0 > estimatedMaxMicroUSD } ?? true)
        let budgetModel = BoundlessSessionBudgetModel(
            presets: canCustom ? Self.tempoSessionPresetBudgets : [],
            minExclusive: estimatedMaxMicroUSD,
            maxAllowed: maxSessionBudget,
            allowStandard: true,
            standardLabel: isTempo ? "1 hour · Standard limits" : "Allow this run (1 hour)",
            allowCustom: canCustom,
            unitLabel: "USD",
            formatAmount: { ArcUSDC(microUnits: $0).formattedUSD }
        )

        let review = NSStackView()
        review.orientation = .vertical
        review.alignment = .leading
        review.spacing = 10
        let cardHost = NSHostingView(
            rootView: BoundlessAgentRunSummary(
                appName: name,
                model: model,
                railLabel: rail.label,
                estimateLine: isTempo ? "Up to \(ArcUSDC(microUnits: estimatedMaxMicroUSD).formattedUSD) this turn" : nil,
                preview: preview,
                budgetModel: budgetModel,
                onLayoutChange: {}
            )
        )
        let syncAlert: @MainActor () -> Void = { [weak self, weak review, weak cardHost, weak budgetModel] in
            guard let review, let cardHost else { return }
            cardHost.setFrameSize(NSSize(width: 348, height: cardHost.fittingSize.height))
            review.setFrameSize(review.fittingSize)
            if let budgetModel {
                self?.reviewWindow?.buttons.first?.isEnabled = budgetModel.isValid
            }
            self?.reviewWindow?.layout()
        }
        let scheduleSync: @MainActor () -> Void = {
            RunLoop.main.perform(inModes: [.modalPanel, .default]) {
                MainActor.assumeIsolated { syncAlert() }
            }
        }
        cardHost.rootView = BoundlessAgentRunSummary(
            appName: name,
            model: model,
            railLabel: rail.label,
            estimateLine: isTempo ? "Up to \(ArcUSDC(microUnits: estimatedMaxMicroUSD).formattedUSD) this turn" : nil,
            preview: preview,
            budgetModel: budgetModel,
            onLayoutChange: scheduleSync
        )
        cardHost.setFrameSize(NSSize(width: 348, height: cardHost.fittingSize.height))
        review.addArrangedSubview(cardHost)
        review.setFrameSize(review.fittingSize)

        let details = "Timed access covers this \(name) run only and ends automatically on stop, pause, policy change, or relaunch."
        let ok = await confirm(title: "Send to Boundless?", text: details, action: "Send", accessory: review)
        guard ok else { return .reject }

        let session = verificationID
        switch budgetModel.choice {
        case .once:
            return .once
        case .standard:
            if isTempo {
                let reason = "allow \(name) to spend on Tempo for Boundless · \(model) for one hour under your spending limits"
                do { try await OwnerAuth.authenticateForSigning(reason: reason) }
                catch { return .reject }
                guard !Task.isCancelled, session == verificationID else { return .reject }
            }
            return .session(tempoBudgetMicroUSD: nil)
        case .preset(let total):
            guard isTempo, total > estimatedMaxMicroUSD, maxSessionBudget.map({ total <= $0 }) ?? true else {
                return .reject
            }
            let capText = ArcUSDC(microUnits: total).formattedUSD
            let reason = "allow \(name) to spend up to \(capText) on Tempo for Boundless · \(model) for one hour"
            do { try await OwnerAuth.authenticateForSigning(reason: reason) }
            catch { return .reject }
            guard !Task.isCancelled, session == verificationID else { return .reject }
            return .session(tempoBudgetMicroUSD: total)
        case .custom:
            guard isTempo,
                  let total = budgetModel.customValidation.budget,
                  total > estimatedMaxMicroUSD,
                  maxSessionBudget.map({ total <= $0 }) ?? true else {
                return .reject
            }
            let capText = ArcUSDC(microUnits: total).formattedUSD
            let reason = "allow \(name) to spend up to \(capText) on Tempo for Boundless · \(model) for one hour"
            do { try await OwnerAuth.authenticateForSigning(reason: reason) }
            catch { return .reject }
            guard !Task.isCancelled, session == verificationID else { return .reject }
            return .session(tempoBudgetMicroUSD: total)
        }
    }
}

private struct BoundlessAgentRunSummary: View {
    let appName: String
    let model: String
    let railLabel: String
    let estimateLine: String?
    let preview: String
    let budgetModel: BoundlessSessionBudgetModel
    let onLayoutChange: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            BoundlessPaymentHeader(preview: preview, inlinePreview: true, onToggleInline: onLayoutChange)
            Divider()
            VStack(alignment: .leading, spacing: 4) {
                row("Agent", value: appName)
                row("Model", value: BoundlessMode.modelTitle(model), help: model)
                row("Rail", value: railLabel)
                if let estimateLine {
                    row("Turn cap", value: estimateLine)
                }
            }
            .font(.callout)
            Divider()
            BoundlessSessionBudgetPicker(model: budgetModel, onChange: onLayoutChange)
        }
        .frame(width: 348, alignment: .leading)
    }

    private func row(_ label: String, value: String, help: String? = nil) -> some View {
        HStack(spacing: 6) {
            Text(label).foregroundStyle(.secondary).frame(width: 64, alignment: .leading)
            Text(verbatim: value).lineLimit(1).truncationMode(.middle).help(help ?? value)
        }
    }
}

/// Show only the messages from this quote, even if another chat is now active.
struct BoundlessPaymentHeader: View {
    let preview: String
    var inlinePreview = false
    var onToggleInline: (() -> Void)? = nil
    @State private var viewingChat = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                RegentsMarkGlyph(width: 18)
                Text("Cloak").fontWeight(.medium)
                Image(systemName: "chevron.right").font(.caption2).foregroundStyle(.tertiary).accessibilityHidden(true)
                BrandLogoView(asset: .boundless, size: 17).accessibilityHidden(true)
                Text("Boundless").fontWeight(.semibold)
                Spacer(minLength: 8)
                if inlinePreview {
                    Button(viewingChat ? "Hide chat" : "View chat") {
                        viewingChat.toggle()
                        onToggleInline?()
                    }
                    .buttonStyle(.link).fixedSize()
                    .help("Show the messages sent for this quote while this prompt stays open")
                } else {
                    Button("View chat") { viewingChat.toggle() }
                        .buttonStyle(.link).fixedSize()
                        .help("Show the messages sent for this quote")
                        .popover(isPresented: $viewingChat) {
                            let content = Text(verbatim: preview).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading).padding(16)
                            ViewThatFits(in: .vertical) {
                                content.fixedSize(horizontal: false, vertical: true)
                                ScrollView { content }
                            }.frame(width: 392).frame(maxHeight: 320)
                        }
                }
            }.font(.callout)
            if inlinePreview && viewingChat {
                ScrollView {
                    Text(verbatim: preview)
                        .font(.caption)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                }
                .frame(maxWidth: .infinity, minHeight: 72, maxHeight: 168)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            }
        }
    }
}

/// Structured payment summary for Connected App approval modals (keeps View chat inline inside NSAlert).
private struct BoundlessAppApprovalSummary: View {
    let appName: String
    let model: String
    let rail: BoundlessRail
    let amount: String
    let estimate: String
    let preview: String
    let budgetModel: BoundlessSessionBudgetModel?
    let onLayoutChange: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            BoundlessPaymentHeader(preview: preview, inlinePreview: true, onToggleInline: onLayoutChange)
            Divider()
            VStack(alignment: .leading, spacing: 4) {
                row("App", value: appName)
                row("Model", value: BoundlessMode.modelTitle(model), help: model)
                HStack(spacing: 6) {
                    Text("Chain").foregroundStyle(.secondary).frame(width: 56, alignment: .leading)
                    BrandLogoView(asset: .base, size: 12)
                    Text(rail.label)
                }
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("Amount").foregroundStyle(.secondary).frame(width: 56, alignment: .leading)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(amount) upfront").fontWeight(.semibold).monospacedDigit()
                        Text(estimate).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            .font(.callout)
            if let budgetModel {
                Divider()
                BoundlessSessionBudgetPicker(model: budgetModel, onChange: onLayoutChange)
            }
        }
        .frame(width: 348, alignment: .leading)
    }

    private func row(_ label: String, value: String, help: String? = nil) -> some View {
        HStack(spacing: 6) {
            Text(label).foregroundStyle(.secondary).frame(width: 56, alignment: .leading)
            Text(verbatim: value).lineLimit(1).truncationMode(.middle).help(help ?? value)
        }
    }
}

struct BoundlessTaskRow: View {
    let payments: BoundlessMode
    var body: some View {
        if let session = payments.taskSession {
            TimelineView(.periodic(from: .now, by: 1)) { _ in
                if session.live {
                    AdaptiveSplitRow(leadingMinWidth: 120) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(verbatim: session.name).lineLimit(1).truncationMode(.middle).fontWeight(.medium)
                            Text(verbatim: BoundlessMode.modelTitle(session.scope.model))
                                .font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                            ProgressView(value: Double(session.used), total: Double(session.budget))
                                .accessibilityLabel("Upfront payments")
                        }
                    } trailing: {
                        HStack(spacing: 10) {
                            VStack(alignment: .trailing, spacing: 2) {
                                Text("\(BoundlessRail.base.money(session.remaining)) left").monospacedDigit()
                                Text(session.ends, style: .timer).font(.caption).monospacedDigit().foregroundStyle(.secondary)
                            }.help("Upfront limit for task \(session.scope.job.uuidString). Refunds don’t increase it.")
                            Button("Stop", systemImage: "stop.fill") { payments.endTask() }
                                .help("End spending permission and stop the current request")
                        }
                    }
                }
            }
        }
    }
}

struct BoundlessAppAccess: View {
    let payments: BoundlessMode
    let model: String
    var onOpenBoundless: (() -> Void)? = nil

    var body: some View {
        AdaptiveSplitRow {
            HStack(spacing: 5) {
                Text(!payments.rail.isBase ? "Base required" : "Ask before paying")
                InfoButton("Spending permission", note:
                    "• Approve one request or one task\n• One app and model for up to an hour"
                        + "\n• Upfront payments count toward the limit\n• Stop anytime in Apps")
            }
        } trailing: {
            if !payments.rail.isBase {
                Button("Open Boundless") {
                    if let onOpenBoundless { onOpenBoundless() }
                    else { AppDelegate.current?.showPrivateCloudSettings(.boundless) }
                }
            } else if payments.rail == .sepolia {
                Text("Test USDC · X-Cloak-Boundless-Network: eip155:84532").font(.caption).textSelection(.enabled)
            } else {
                Button("Copy Agent Setup", systemImage: "doc.on.doc") {
                    let model = model.trimmingCharacters(in: .whitespacesAndNewlines)
                    Clipboard.copy("""
                    Use your existing Cloak connection. POST text to /v1/chat/completions.
                    Model: \(model.isEmpty ? "one exact ID from /v1/models" : model). Include max_tokens. No tools or attachments.
                    X-Cloak-Route: boundless_x402
                    X-Cloak-Session-ID: a new UUID for this task, reused only within the task
                    Idempotency-Key: a new UUID per request, unchanged on retries
                    Wait for owner approval. On cancellation, a limit or uncertain payment, stop. Never retry under a new key.
                    """)
                }
                .help("Copy instructions without a key or spending permission")
            }
        }
        .task(id: payments.rail) {
            if payments.rail.isBase, payments.models.isEmpty { await payments.refreshModels() }
        }
    }
}
